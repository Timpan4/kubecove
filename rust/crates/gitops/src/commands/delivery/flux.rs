//! Flux adapter of the delivery trace: one Kustomization or `HelmRelease`, its sources and the
//! dependencies that hold it, from the objects themselves.
mod automation;
mod dependency;
mod list_facts;
pub(in crate::commands) mod object;
pub(in crate::commands) mod revisions;
pub(super) mod source;

#[cfg(test)]
mod tests;

pub use automation::get_flux_automation_trace;

use super::live::is_workload;
use super::{ControllerQuery, ControllerRead, evidence, identity, read_gap};
use crate::commands::flux::{MAX_FLUX_INVENTORY_ENTRIES, inventory};
use crate::models::{
    AppError, DeliveryBasis, DeliveryBlocker, DeliveryBlockerKind, DeliveryClaim,
    DeliveryClaimConfirmation, DeliveryController, DeliveryDestination, DeliveryDestinationState,
    DeliveryGap, DeliveryGapReason, DeliveryIdentity, DeliveryListFacts, DeliveryObjectRef,
    DeliveryProvider, DeliveryRevisionRole, DeliveryState, DeliveryStatusFact,
};
use dependency::Dependencies;
use kube::api::DynamicObject;
use kubecove_kube::commands::helpers::{GitOpsClaim, git_ops_claims, parse_inventory_id};
use object::{Condition, FluxObject, Reader};
use serde_json::Value;
use source::Sources;

/// Conditions shown as reported, when present.
const CONDITIONS: &[&str] = &[
    "Ready",
    "Reconciling",
    "Stalled",
    "Healthy",
    "Released",
    "TestSuccess",
    "Remediated",
];

/// What a Kustomization or `HelmRelease` in a list says about its delivery. Gives `reference` back.
pub(super) fn list_facts(
    reference: DeliveryObjectRef,
    object: &DynamicObject,
) -> (DeliveryListFacts, DeliveryObjectRef) {
    list_facts::facts(reference, object)
}

pub(super) async fn read(
    query: &ControllerQuery<'_>,
) -> Result<Result<ControllerRead, DeliveryGap>, AppError> {
    let mut reference = DeliveryObjectRef {
        cluster: query.cluster.to_string(),
        api_version: None,
        kind: query.kind.to_string(),
        namespace: query.namespace.map(str::to_string),
        name: query.name.to_string(),
        uid: None,
    };
    let Some(namespace) = query.namespace else {
        return Ok(Err(DeliveryGap {
            reason: DeliveryGapReason::NotReported,
            message: format!(
                "The claim names {} {} without a namespace, so it was not looked up.",
                query.kind, query.name
            ),
            object: Some(reference),
        }));
    };
    let reader = match Reader::discover(query.client, query.cluster, query.kind).await {
        Ok(reader) => reader,
        Err(error) => return Ok(Err(read_gap(error, reference)?)),
    };
    reference = reader.reference(query.kind, namespace, query.name);
    let object = match reader.get(&reference).await? {
        Ok(object) => object,
        Err(gap) => return Ok(Err(gap)),
    };

    let destination = destination(&object);
    let mut gaps = Vec::new();
    let inventory = Inventory::read(&object, &destination, &mut gaps);
    let mut controller = DeliveryController {
        provider: DeliveryProvider::Flux,
        object: object.reference.clone(),
        state: DeliveryState::Unverified,
        statuses: statuses(&object),
        destination,
        sources: Vec::new(),
        revisions: Vec::new(),
        blockers: Vec::new(),
        managed_by: managed_by(&object),
        managed_workloads: Vec::new(),
        gaps,
        lineage: None,
    };
    // The caller reports the replacement. Nothing about the new object answers the question.
    if identity(query.uid, object.reference.uid.as_deref()) == DeliveryIdentity::Replaced {
        return Ok(Ok(ControllerRead {
            controller,
            confirmation: DeliveryClaimConfirmation::Unknown,
        }));
    }
    let confirmation = query
        .managed
        .map_or(DeliveryClaimConfirmation::Unknown, |managed| {
            inventory.confirm(managed)
        });
    controller.managed_workloads = inventory.workloads;
    deliver(&reader, &object, &mut controller).await?;
    // The gap that `Inventory::read` left says what is missing. Names in another cluster are
    // never read, so there the report stands as it is.
    if controller.state == DeliveryState::Delivered
        && controller.destination.state == DeliveryDestinationState::SameCluster
        && !inventory.complete
    {
        controller.state = DeliveryState::Unverified;
    }
    Ok(Ok(ControllerRead {
        controller,
        confirmation,
    }))
}

/// What the controller's Ready condition says about the current spec.
enum Report<'a> {
    Ready,
    /// It waits for a dependency.
    Dependency,
    /// It has no usable artifact.
    Source(Condition<'a>),
    /// It tried and failed.
    Failed(Condition<'a>),
    /// A suspended object's last report, about another revision or an unchecked source.
    Earlier,
    /// It is working, or has not looked at this spec yet.
    Working,
    None,
}

fn report(ready: Option<Condition<'_>>) -> Report<'_> {
    let Some(ready) = ready else {
        return Report::None;
    };
    if !ready.current {
        return Report::Working;
    }
    match (&*ready.status, &*ready.reason) {
        ("True", _) => Report::Ready,
        ("False", "DependencyNotReady") => Report::Dependency,
        ("False", "ArtifactFailed" | "SourceNotReady" | "AccessDenied") => Report::Source(ready),
        // A newer reconcile replaced the one this reports on.
        ("False", "HealthCheckCanceled" | "Progressing") => Report::Working,
        ("False", _) => Report::Failed(ready),
        _ => Report::Working,
    }
}

/// Fills the sources, revisions, blockers and state.
async fn deliver(
    reader: &Reader<'_>,
    object: &FluxObject<'_>,
    controller: &mut DeliveryController,
) -> Result<(), AppError> {
    let mut report = report(object.ready());
    let refused = match &report {
        Report::Source(ready) if ready.reason == "AccessDenied" => Some(ready.message.to_string()),
        _ => None,
    };
    let sources = source::resolve(reader, object, refused).await?;
    controller.sources = sources.describe(object);
    controller.revisions.extend(sources.configured(object));
    let available = sources.available();
    let reported = revisions::reported(
        object,
        available.as_ref().map(|revision| revision.value.as_str()),
        sources.consumes_any().then_some(0),
    );
    let applied = reported
        .iter()
        .find(|revision| revision.role == DeliveryRevisionRole::Applied);
    let pending = pending(
        object,
        available.as_ref().map(|revision| revision.value.as_str()),
        applied.map(|revision| revision.value.as_str()),
    );

    if object.suspended() {
        controller.blockers.push(DeliveryBlocker {
            kind: DeliveryBlockerKind::Suspended,
            intentional: true,
            message: format!("{} is suspended", object.title()),
            evidence: vec![object.declared("spec.suspend")],
            inspect: object.reference.clone(),
            next_eligible_at: None,
        });
    }
    let mut source_blockers = sources.blockers();
    let attempted = reported
        .iter()
        .find(|revision| revision.role == DeliveryRevisionRole::Attempted);
    if let Some(message) = earlier(
        object,
        &report,
        &sources,
        source_blockers.is_empty(),
        available.as_ref().map(|revision| revision.value.as_str()),
        attempted.map(|revision| revision.value.as_str()),
    ) {
        report = Report::Earlier;
        controller.gaps.push(DeliveryGap {
            reason: DeliveryGapReason::NotReported,
            message,
            object: Some(object.reference.clone()),
        });
    }
    if let Report::Source(ready) = &report
        && source_blockers.is_empty()
    {
        // The source looks usable from here, so the controller's own reason is the only evidence.
        source_blockers.push(DeliveryBlocker {
            kind: DeliveryBlockerKind::Source,
            intentional: false,
            message: format!("{} cannot use its source: {}", object.title(), ready.text()),
            evidence: vec![ready.evidence()],
            inspect: sources
                .chain
                .first()
                .map_or(&object.reference, |source| &source.reference)
                .clone(),
            next_eligible_at: None,
        });
    }
    controller.blockers.extend(source_blockers);

    let mut dependencies = Dependencies::default();
    // A periodic reconcile also waits for its dependencies, with nothing new to apply.
    if pending != Some(false) || matches!(report, Report::Dependency) {
        let artifact = available.as_ref().map(|revision| revision.value.clone());
        dependencies = dependency::check(reader, object, artifact).await?;
    }
    let unread_dependencies = !dependencies.gaps.is_empty();
    controller.blockers.extend(dependencies.blockers);
    if let Report::Failed(ready) = &report {
        controller.blockers.push(failure(object, ready.clone()));
    }

    controller.state = state(&Facts {
        object,
        report: &report,
        blockers: &controller.blockers,
        pending,
        has_artifact: available.is_some(),
        sources: &sources,
        unread_dependencies,
    });
    controller.revisions.extend(available);
    controller.revisions.extend(reported);
    controller.gaps.extend(sources.gaps);
    controller.gaps.extend(dependencies.gaps);
    if matches!(report, Report::None) {
        controller.gaps.push(DeliveryGap {
            reason: DeliveryGapReason::NotReported,
            message: format!("{} has not reported a Ready condition.", object.title()),
            object: Some(object.reference.clone()),
        });
    }
    Ok(())
}

/// Why the last report of a suspended object does not describe what it would deliver now.
fn earlier(
    object: &FluxObject,
    report: &Report<'_>,
    sources: &Sources,
    source_usable: bool,
    available: Option<&str>,
    attempted: Option<&str>,
) -> Option<String> {
    if !object.suspended() {
        return None;
    }
    let title = object.title();
    let unchecked = |ready: &Condition| {
        format!(
            "{title} is suspended, and Flux has not checked its last report against the current source: {}",
            ready.text()
        )
    };
    match report {
        Report::Failed(ready) => match (available, attempted) {
            (Some(available), Some(attempted)) if available != attempted => Some(format!(
                "{title} is suspended, and its last report is about {attempted}, not the available {available}: {}",
                ready.text()
            )),
            // The chart it is about was made from another template.
            _ if !sources.consumes_any() => Some(unchecked(ready)),
            _ => None,
        },
        Report::Source(ready) if source_usable && !sources.refused => Some(unchecked(ready)),
        _ => None,
    }
}

/// Whether something is known to wait for delivery. `None` when the evidence does not say.
fn pending(object: &FluxObject, available: Option<&str>, applied: Option<&str>) -> Option<bool> {
    // Flux marks the generation of a suspended object observed without reconciling it, so only
    // the revisions and the generation of its last Ready condition count.
    if !object.suspended() && !object.generation_observed() {
        return Some(true);
    }
    if Some(available?) != applied {
        return Some(true);
    }
    let reconciled = object
        .data
        .pointer("/status/conditions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|condition| condition["type"] == "Ready")
        .and_then(|condition| condition["observedGeneration"].as_i64())
        .is_none_or(|observed| observed >= object.generation());
    (reconciled || !object.suspended()).then_some(false)
}

struct Facts<'a> {
    object: &'a FluxObject<'a>,
    report: &'a Report<'a>,
    blockers: &'a [DeliveryBlocker],
    pending: Option<bool>,
    has_artifact: bool,
    sources: &'a Sources,
    unread_dependencies: bool,
}

fn state(facts: &Facts<'_>) -> DeliveryState {
    let blocked_by = |kind| facts.blockers.iter().any(|blocker| blocker.kind == kind);
    if facts.object.metadata.deletion_timestamp.is_some() {
        return DeliveryState::Unverified;
    }
    if facts.object.suspended() && facts.pending == Some(true) {
        return DeliveryState::Held;
    }
    if matches!(facts.report, Report::Failed(_)) {
        return DeliveryState::Failed;
    }
    // A suspended source keeps its last artifact, so it holds only what was never fetched.
    let suspended_source = facts.blockers.iter().any(|blocker| {
        blocker.kind == DeliveryBlockerKind::Suspended && blocker.inspect != facts.object.reference
    });
    if !facts.has_artifact && suspended_source {
        return DeliveryState::Held;
    }
    if blocked_by(DeliveryBlockerKind::Source) || blocked_by(DeliveryBlockerKind::Dependency) {
        // With nothing known to wait, a failing source hides whether a newer revision exists.
        return if facts.pending == Some(false) {
            DeliveryState::Unverified
        } else {
            DeliveryState::Blocked
        };
    }
    if facts.pending == Some(false)
        && (!facts.sources.complete() || facts.sources.pinned_elsewhere())
    {
        return DeliveryState::Unverified;
    }
    match (facts.pending, facts.report) {
        (Some(false), Report::Ready) if facts.sources.current() => DeliveryState::Delivered,
        (Some(false), Report::Ready | Report::Working) => DeliveryState::Progressing,
        // A dependency that could not be checked may be what it waits for.
        (Some(true), Report::Working) => DeliveryState::Progressing,
        // Without any report, not even a running controller is established.
        (Some(true), Report::None) => DeliveryState::Unverified,
        (Some(true), _) if !facts.unread_dependencies => DeliveryState::Progressing,
        _ => DeliveryState::Unverified,
    }
}

/// A failed build, apply, health check, or Helm action. For Helm, Ready repeats the remediation,
/// so the action that failed is the reason and the rest is evidence.
fn failure(object: &FluxObject, ready: Condition<'_>) -> DeliveryBlocker {
    let (message, reports) = failed(object, ready);
    DeliveryBlocker {
        kind: DeliveryBlockerKind::Reconcile,
        intentional: false,
        message,
        evidence: reports.iter().map(Condition::evidence).collect(),
        inspect: object.reference.clone(),
        next_eligible_at: None,
    }
}

/// What failed, and the conditions that say so.
pub(in crate::commands) fn failed<'a>(
    object: &'a FluxObject,
    ready: Condition<'a>,
) -> (String, Vec<Condition<'a>>) {
    let mut failed = ["TestSuccess", "Released"]
        .into_iter()
        .filter_map(|kind| object.condition(kind))
        .filter(|condition| condition.is("False") && condition.current);
    let mut reports = Vec::from_iter(failed.next());
    let released = !reports.is_empty();
    reports.push(ready);
    let mut message = reports[0].after(&(object.title() + " failed"));
    if let Some(remediated) = object
        .condition("Remediated")
        .filter(|condition| condition.is("True") && condition.current && released)
    {
        message = format!(
            "{}. Remediation: {}",
            message.trim_end_matches('.'),
            remediated.text()
        );
        reports.push(remediated);
    }
    if let Some(stalled) = object
        .condition("Stalled")
        .filter(|condition| condition.is("True") && condition.current)
    {
        message = format!(
            "{}. Flux stopped retrying: {}",
            message.trim_end_matches('.'),
            stalled.text()
        );
        reports.push(stalled);
    }
    (message, reports)
}

fn statuses(object: &FluxObject) -> Vec<DeliveryStatusFact> {
    let mut statuses: Vec<_> = CONDITIONS
        .iter()
        .filter_map(|kind| object.condition(kind))
        .map(|condition| DeliveryStatusFact {
            label: condition.kind.to_string(),
            message: Some(condition.text()).filter(|text| !text.is_empty()),
            value: condition.status.to_string(),
            evidence: condition.evidence(),
        })
        .collect();
    statuses.push(DeliveryStatusFact {
        label: "Suspended".into(),
        value: if object.suspended() { "True" } else { "False" }.into(),
        message: None,
        evidence: object.declared("spec.suspend"),
    });
    if let Some(deleted) = &object.metadata.deletion_timestamp {
        statuses.push(DeliveryStatusFact {
            label: "Deleting".into(),
            value: "True".into(),
            message: None,
            evidence: crate::models::DeliveryEvidence {
                recorded_at: Some(deleted.0.to_string()),
                ..evidence(
                    DeliveryBasis::LiveObservation,
                    &object.reference,
                    "metadata.deletionTimestamp",
                )
            },
        });
    }
    statuses
}

pub(in crate::commands) fn destination(object: &FluxObject) -> DeliveryDestination {
    let target = object.text("/spec/targetNamespace").map(str::to_string);
    let namespace = if object.reference.kind == "HelmRelease" {
        target.or_else(|| object.reference.namespace.clone())
    } else {
        target
    };
    let remote = object
        .data
        .pointer("/spec/kubeConfig")
        .is_some_and(|config| !config.is_null());
    DeliveryDestination {
        state: if remote {
            DeliveryDestinationState::Unverified
        } else {
            DeliveryDestinationState::SameCluster
        },
        // The Secret or ConfigMap it names is neither read nor shown.
        label: if remote {
            "Another cluster, set by spec.kubeConfig"
        } else {
            "The cluster Flux runs in"
        }
        .into(),
        namespace,
        evidence: object.declared("spec.kubeConfig"),
    }
}

/// Claims on the Flux object itself. Nested ownership is valid, such as an Argo CD Application
/// that manages a `HelmRelease`.
pub(super) fn managed_by(object: &FluxObject) -> Vec<DeliveryClaim> {
    claims(object)
        .into_iter()
        .map(|claim| DeliveryClaim {
            provider: if claim.provider == "argo" {
                DeliveryProvider::Argo
            } else {
                DeliveryProvider::Flux
            },
            kind: claim.kind.to_string(),
            evidence: object.declared(&claim.field()),
            name: claim.name,
            namespace: claim.namespace,
            confirmation: DeliveryClaimConfirmation::Unknown,
        })
        .collect()
}

fn claims(object: &FluxObject) -> Vec<GitOpsClaim> {
    let group = object
        .reference
        .api_version
        .as_deref()
        .and_then(|version| version.split_once('/'))
        .map_or("", |(group, _)| group);
    git_ops_claims(&object.metadata, group, &object.reference.kind).claims
}

/// The workloads Flux reports it applied, within the bound the Flux views use.
pub(in crate::commands) struct Inventory {
    pub(in crate::commands) workloads: Vec<DeliveryObjectRef>,
    pub(in crate::commands) complete: bool,
}

impl Inventory {
    pub(in crate::commands) fn read(
        object: &FluxObject,
        destination: &DeliveryDestination,
        gaps: &mut Vec<DeliveryGap>,
    ) -> Self {
        let mut gap = |reason, message| {
            gaps.push(DeliveryGap {
                reason,
                message,
                object: Some(object.reference.clone()),
            });
        };
        let reported = object
            .data
            .pointer("/status/inventory/entries")
            .and_then(Value::as_array)
            .map(Vec::len);
        let entries = inventory(&object.data);
        let mut complete = reported == Some(entries.len());
        match reported {
            None => gap(
                DeliveryGapReason::NotReported,
                format!(
                    "{} reports no inventory of what it applied.",
                    object.title()
                ),
            ),
            Some(total) if total > MAX_FLUX_INVENTORY_ENTRIES => gap(
                DeliveryGapReason::Truncated,
                format!(
                    "Read {MAX_FLUX_INVENTORY_ENTRIES} of {total} inventory entries. The rest are unverified."
                ),
            ),
            Some(_) => {}
        }
        let mut workloads = Vec::new();
        let mut unreadable = reported.map_or(0, |total| {
            total
                .min(MAX_FLUX_INVENTORY_ENTRIES)
                .saturating_sub(entries.len())
        });
        for entry in entries {
            let Some((namespace, name, group, kind)) = parse_inventory_id(&entry.id) else {
                unreadable += 1;
                continue;
            };
            let expected = if kind == "Pod" { "" } else { "apps" };
            if group != expected || !is_workload(&kind) || namespace.is_none() {
                continue;
            }
            workloads.push(DeliveryObjectRef {
                cluster: object.reference.cluster.clone(),
                api_version: Some(if group.is_empty() { "v1" } else { "apps/v1" }.into()),
                kind,
                namespace,
                name,
                uid: None,
            });
        }
        if unreadable > 0 {
            complete = false;
            gap(
                DeliveryGapReason::Unavailable,
                format!(
                    "{unreadable} inventory entries could not be read. What they name is unverified."
                ),
            );
        }
        if destination.state != DeliveryDestinationState::SameCluster {
            // These names belong to another cluster. As references here they would point at
            // unrelated objects.
            gap(
                DeliveryGapReason::Unavailable,
                format!(
                    "{} applies to another cluster, and no verified context maps to it. Its {} reported workloads were not read.",
                    object.title(),
                    workloads.len()
                ),
            );
            return Self {
                workloads: Vec::new(),
                complete: false,
            };
        }
        Self {
            workloads,
            complete,
        }
    }

    fn confirm(&self, managed: &DeliveryObjectRef) -> DeliveryClaimConfirmation {
        let listed = self.workloads.iter().any(|workload| {
            workload.kind == managed.kind
                && workload.namespace == managed.namespace
                && workload.name == managed.name
        });
        match (listed, self.complete) {
            (true, _) => DeliveryClaimConfirmation::Confirmed,
            (false, true) => DeliveryClaimConfirmation::NotReported,
            (false, false) => DeliveryClaimConfirmation::Unknown,
        }
    }
}
