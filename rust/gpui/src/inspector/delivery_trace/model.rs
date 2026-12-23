//! What the Delivery section says, as `delivery-trace.ts` says it: which objects have one, each
//! fact with its exact object and field, and which referenced objects can be opened.

use crate::preferences::TimestampTimezone;
use kubecove_lib::models::{
    DeliveryBasis, DeliveryBlocker, DeliveryBlockerKind, DeliveryClaim, DeliveryClaimConfirmation,
    DeliveryContainer, DeliveryController, DeliveryDestinationState, DeliveryEvidence,
    DeliveryGapReason, DeliveryObjectRef, DeliveryProvider, DeliveryRevisionRole, DeliveryRollout,
    DeliveryState, DeliveryTargetRole, DeliveryTrace, DeliveryTraceTarget, DeliveryWorkload,
    ResourceFields, ResourceSummary,
};

const MANAGED_WORKLOAD_LIMIT: usize = 10;
const EVIDENCE_POD_LIMIT: usize = 3;

fn workload_version(kind: &str) -> Option<&'static str> {
    match kind {
        "Pod" => Some("v1"),
        "ReplicaSet" | "Deployment" | "StatefulSet" | "DaemonSet" => Some("apps/v1"),
        _ => None,
    }
}

/// The plural of a GitOps kind a trace can point to. All are namespaced.
fn gitops_plural(group: &str, kind: &str) -> Option<&'static str> {
    Some(match (group, kind) {
        ("argoproj.io", "Application") => "applications",
        ("argoproj.io", "ApplicationSet") => "applicationsets",
        ("argoproj.io", "AppProject") => "appprojects",
        ("kustomize.toolkit.fluxcd.io", "Kustomization") => "kustomizations",
        ("helm.toolkit.fluxcd.io", "HelmRelease") => "helmreleases",
        ("source.toolkit.fluxcd.io", "GitRepository") => "gitrepositories",
        ("source.toolkit.fluxcd.io", "OCIRepository") => "ocirepositories",
        ("source.toolkit.fluxcd.io", "HelmRepository") => "helmrepositories",
        ("source.toolkit.fluxcd.io", "HelmChart") => "helmcharts",
        ("source.toolkit.fluxcd.io", "Bucket") => "buckets",
        ("source.toolkit.fluxcd.io", "ExternalArtifact") => "externalartifacts",
        _ => return None,
    })
}

fn is_controller(api_version: &str, kind: &str) -> bool {
    matches!(
        (api_version.split('/').next().unwrap_or_default(), kind),
        ("argoproj.io", "Application")
            | ("kustomize.toolkit.fluxcd.io", "Kustomization")
            | ("helm.toolkit.fluxcd.io", "HelmRelease")
    )
}

/// What to trace for an open resource, or `None` when it has no Delivery section.
pub(in crate::inspector) fn target(
    resource: &ResourceSummary,
    uid: Option<String>,
) -> Option<DeliveryTraceTarget> {
    let namespace = resource.namespace.clone()?;
    let api_version = resource.api_version.as_deref();
    let (role, api_version) = if resource.dynamic == Some(true) {
        let version = api_version.filter(|version| is_controller(version, &resource.kind))?;
        (DeliveryTargetRole::Controller, version)
    } else {
        let version = workload_version(&resource.kind)?;
        if api_version.is_some_and(|listed| listed != version) {
            return None;
        }
        (DeliveryTargetRole::Workload, version)
    };
    Some(DeliveryTraceTarget {
        role,
        api_version: Some(api_version.to_owned()),
        kind: resource.kind.clone(),
        namespace: Some(namespace),
        name: resource.name.clone(),
        uid,
    })
}

/// The detail to open for a reference, or `None` when KubeCove has no page for its kind.
pub(super) fn object_resource(object: &DeliveryObjectRef) -> Option<ResourceSummary> {
    object.namespace.as_ref()?;
    let version = object.api_version.as_deref();
    let (api_version, gitops) = match workload_version(&object.kind) {
        Some(expected) if version.is_none_or(|version| version == expected) => (expected, None),
        _ => {
            let api_version = version?;
            let (group, version) = api_version.split_once('/')?;
            let plural = gitops_plural(group, &object.kind)?;
            (api_version, Some((group, version, plural)))
        }
    };
    Some(ResourceSummary::from(ResourceFields {
        kind: object.kind.clone(),
        cluster: object.cluster.clone(),
        name: object.name.clone(),
        namespace: object.namespace.clone(),
        age: String::new(),
        api_version: Some(api_version.to_owned()),
        group: gitops.map(|(group, ..)| group.to_owned()),
        version: gitops.map(|(_, version, _)| version.to_owned()),
        plural: gitops.map(|(.., plural)| plural.to_owned()),
        namespaced: gitops.map(|_| true),
        dynamic: gitops.map(|_| true),
        health: Default::default(),
        health_assessment: Default::default(),
        created_at: None,
        status: None,
        ready: None,
        restarts: None,
        owner_ref: None,
        uid: object.uid.clone(),
        controller_owner: None,
        argo_app: None,
        helm_release: None,
        git_ops_ownership_partial: false,
        git_ops_owner: None,
        printer: None,
    }))
}

fn same_object(a: &DeliveryObjectRef, b: &DeliveryObjectRef) -> bool {
    let group = |object: &DeliveryObjectRef, other: &DeliveryObjectRef| {
        let version = object.api_version.as_ref().or(other.api_version.as_ref());
        version.and_then(|version| version.split('/').next().map(str::to_owned))
    };
    a.cluster == b.cluster
        && a.kind == b.kind
        && a.namespace == b.namespace
        && a.name == b.name
        && group(a, b) == group(b, a)
}

fn label(kind: &str, namespace: Option<&str>, name: &str) -> String {
    match namespace {
        Some(namespace) => format!("{kind} {namespace}/{name}"),
        None => format!("{kind} {name}"),
    }
}

fn object_label(object: &DeliveryObjectRef) -> String {
    label(&object.kind, object.namespace.as_deref(), &object.name)
}

/// A timestamp that always names its zone, because a hold's end is read by people in several.
pub(super) fn zoned_timestamp(value: &str, timezone: TimestampTimezone) -> String {
    let Ok(parsed) = chrono::DateTime::parse_from_rfc3339(value) else {
        return value.to_owned();
    };
    match timezone {
        TimestampTimezone::Local => parsed
            .with_timezone(&chrono::Local)
            .format("%Y-%m-%d %H:%M UTC%:z")
            .to_string(),
        TimestampTimezone::Utc => parsed
            .with_timezone(&chrono::Utc)
            .format("%Y-%m-%d %H:%M UTC")
            .to_string(),
    }
}

pub(super) fn state_label(state: DeliveryState) -> &'static str {
    match state {
        DeliveryState::Delivered => "Delivered",
        DeliveryState::Held => "Held",
        DeliveryState::Blocked => "Blocked",
        DeliveryState::Failed => "Failed",
        DeliveryState::Progressing => "Progressing",
        DeliveryState::Unverified => "Unverified",
    }
}

fn basis_label(basis: DeliveryBasis) -> &'static str {
    match basis {
        DeliveryBasis::ControllerReport => "Controller report",
        DeliveryBasis::LiveObservation => "Live observation",
        DeliveryBasis::Declared => "Declared",
        DeliveryBasis::Inferred => "Inferred by KubeCove",
    }
}

fn evidence_line(evidence: &DeliveryEvidence, timezone: TimestampTimezone) -> String {
    let mut line = format!(
        "{} · {} · {}",
        basis_label(evidence.basis),
        object_label(&evidence.object),
        evidence.field
    );
    if let Some(recorded) = &evidence.recorded_at {
        line.push_str(&format!(
            " · recorded {}",
            zoned_timestamp(recorded, timezone)
        ));
    }
    line
}

fn blocker_title(blocker: &DeliveryBlocker) -> &'static str {
    match (blocker.kind, blocker.intentional) {
        (DeliveryBlockerKind::SyncWindow, true) => "Held on purpose · sync window",
        (DeliveryBlockerKind::ManualSync, true) => "Held on purpose · manual sync",
        (DeliveryBlockerKind::Suspended, true) => "Held on purpose · suspended",
        (DeliveryBlockerKind::Dependency, true) => "Held on purpose · blocked by a dependency",
        (DeliveryBlockerKind::Source, true) => "Held on purpose · blocked by a source",
        (DeliveryBlockerKind::Reconcile, true) => "Held on purpose · controller failed",
        (DeliveryBlockerKind::Rollout, true) => "Held on purpose · rollout failed",
        (DeliveryBlockerKind::SyncWindow, false) => "Sync window",
        (DeliveryBlockerKind::ManualSync, false) => "Manual sync",
        (DeliveryBlockerKind::Suspended, false) => "Suspended",
        (DeliveryBlockerKind::Dependency, false) => "Blocked by a dependency",
        (DeliveryBlockerKind::Source, false) => "Blocked by a source",
        (DeliveryBlockerKind::Reconcile, false) => "Controller failed",
        (DeliveryBlockerKind::Rollout, false) => "Rollout failed",
    }
}

pub(super) struct BlockerView {
    pub title: &'static str,
    pub intentional: bool,
    pub message: String,
    pub next_eligible: Option<String>,
    pub evidence: Vec<String>,
    /// `None` when the object is already open, has no page, or lives in an unverified cluster.
    pub inspect: Option<Open>,
}

/// A button that opens the object it names.
#[derive(Clone)]
pub(super) struct Open {
    pub label: String,
    pub resource: ResourceSummary,
}

#[derive(Default)]
pub(super) struct Fact {
    pub label: String,
    pub value: String,
    pub note: Option<String>,
    pub evidence: Vec<String>,
    pub open: Option<Open>,
}

#[derive(Default)]
pub(super) struct Section {
    pub title: String,
    pub badge: Option<Badge>,
    pub open: Option<Open>,
    pub note: Option<&'static str>,
    pub facts: Vec<Fact>,
}

/// A controller that finished says so in its own words while the trace as a whole did not deliver.
#[derive(Clone, Copy)]
pub(super) enum Badge {
    State(DeliveryState),
    ReportsDelivered,
}

/// The trace's sentence, without the cause at its end, which the blocker's own card states.
pub(super) fn summary(trace: &DeliveryTrace) -> String {
    trace
        .controllers
        .iter()
        .flat_map(|controller| &controller.blockers)
        .find_map(|blocker| {
            let cause = blocker.message.trim_end_matches('.');
            trace.summary.strip_suffix(&format!(" {cause}."))
        })
        .unwrap_or(&trace.summary)
        .to_owned()
}

/// Everything the section shows below the summary.
pub(super) struct View {
    pub blockers: Vec<BlockerView>,
    /// Competing claims come first, because a conflict explains the state.
    pub sections: Vec<Section>,
    pub gaps: Vec<(&'static str, String)>,
    pub read_at: String,
}

fn provider(provider: DeliveryProvider) -> &'static str {
    match provider {
        DeliveryProvider::Argo => "Argo CD",
        DeliveryProvider::Flux => "Flux",
    }
}

struct Builder<'a> {
    trace: &'a DeliveryTrace,
    timezone: TimestampTimezone,
}

impl Builder<'_> {
    /// An unverified destination's workloads live in a cluster KubeCove cannot name, so a
    /// same-named object in this context would be the wrong one.
    fn resource(
        &self,
        object: &DeliveryObjectRef,
        controller: Option<&DeliveryController>,
    ) -> Option<ResourceSummary> {
        let elsewhere = controller.is_some_and(|controller| {
            controller.destination.state == DeliveryDestinationState::Unverified
        });
        if same_object(object, &self.trace.target)
            || (elsewhere && workload_version(&object.kind).is_some())
        {
            return None;
        }
        object_resource(object)
    }

    fn open(
        &self,
        object: &DeliveryObjectRef,
        controller: Option<&DeliveryController>,
    ) -> Option<Open> {
        self.resource(object, controller).map(|resource| Open {
            label: format!("Open {}", object_label(object)),
            resource,
        })
    }

    fn claim(&self, label_text: &str, claim: &DeliveryClaim) -> Fact {
        Fact {
            label: label_text.to_owned(),
            value: label(&claim.kind, claim.namespace.as_deref(), &claim.name),
            note: Some(
                match claim.confirmation {
                    DeliveryClaimConfirmation::Confirmed => "The controller lists this object.",
                    DeliveryClaimConfirmation::NotReported => {
                        "The controller does not list this object."
                    }
                    DeliveryClaimConfirmation::Unknown => {
                        "The controller's report could not be checked."
                    }
                }
                .to_owned(),
            ),
            evidence: vec![evidence_line(&claim.evidence, self.timezone)],
            open: None,
        }
    }

    /// The controller behind one of several claims. A single claim's controller opens from its own section.
    fn claimant(&self, claim: &DeliveryClaim) -> Option<&DeliveryController> {
        let mut controllers = self.trace.controllers.iter();
        controllers.find(|controller| {
            let object = &controller.object;
            self.trace.claims_conflict
                && object.kind == claim.kind
                && object.name == claim.name
                && object.namespace == claim.namespace
        })
    }

    fn controller(&self, controller: &DeliveryController) -> Section {
        let several = controller.sources.len() > 1;
        let line = |evidence| vec![evidence_line(evidence, self.timezone)];
        let mut facts: Vec<Fact> = controller
            .revisions
            .iter()
            .map(|revision| {
                let role = match revision.role {
                    DeliveryRevisionRole::Configured => "Configured",
                    DeliveryRevisionRole::Available => "Available",
                    DeliveryRevisionRole::Attempted => "Attempted",
                    DeliveryRevisionRole::Applied => "Applied",
                };
                Fact {
                    label: match revision.source_index {
                        Some(index) if several => format!("{role}, source {}", index + 1),
                        _ => role.to_owned(),
                    },
                    value: revision.value.clone(),
                    evidence: line(&revision.evidence),
                    ..Default::default()
                }
            })
            .collect();
        let destination = &controller.destination;
        facts.push(Fact {
            label: "Destination".into(),
            value: match &destination.namespace {
                Some(namespace) => format!("{}, namespace {namespace}", destination.label),
                None => destination.label.clone(),
            },
            note: Some(
                match destination.state {
                    DeliveryDestinationState::SameCluster => "The cluster this controller runs in.",
                    DeliveryDestinationState::Unverified => {
                        "Unverified. No context is known to be this cluster, so its live objects are not read or opened."
                    }
                }
                .to_owned(),
            ),
            evidence: line(&destination.evidence),
            open: None,
        });
        facts.extend(
            controller
                .sources
                .iter()
                .enumerate()
                .map(|(index, source)| {
                    let object = source.object.as_ref();
                    Fact {
                        label: if several {
                            format!("Source {}", index + 1)
                        } else {
                            "Source".into()
                        },
                        value: match &source.path {
                            Some(path) => format!("{}, path {path}", source.label),
                            None => source.label.clone(),
                        },
                        note: None,
                        evidence: vec![format!(
                            "{} · {}",
                            basis_label(DeliveryBasis::Declared),
                            object_label(object.unwrap_or(&controller.object))
                        )],
                        open: object.and_then(|object| self.open(object, None)),
                    }
                }),
        );
        facts.extend(controller.statuses.iter().map(|status| Fact {
            label: status.label.clone(),
            value: status.value.clone(),
            note: status.message.clone(),
            evidence: line(&status.evidence),
            open: None,
        }));
        facts.extend(
            controller
                .managed_by
                .iter()
                .map(|claim| self.claim("Managed by", claim)),
        );
        let reported = basis_label(DeliveryBasis::ControllerReport);
        let workloads = &controller.managed_workloads;
        facts.extend(
            workloads
                .iter()
                .take(MANAGED_WORKLOAD_LIMIT)
                .map(|workload| Fact {
                    label: "Manages".into(),
                    value: object_label(workload),
                    note: None,
                    evidence: vec![format!("{reported} · by name")],
                    open: self.open(workload, Some(controller)),
                }),
        );
        let hidden = workloads.len().saturating_sub(MANAGED_WORKLOAD_LIMIT);
        if hidden > 0 {
            facts.push(Fact {
                label: "Manages".into(),
                value: format!(
                    "{hidden} more {}",
                    if hidden == 1 { "workload" } else { "workloads" }
                ),
                evidence: vec![format!("{reported} · not listed here")],
                ..Default::default()
            });
        }
        Section {
            title: format!(
                "{} {}",
                provider(controller.provider),
                object_label(&controller.object)
            ),
            badge: Some(
                if controller.state == DeliveryState::Delivered
                    && self.trace.state != DeliveryState::Delivered
                {
                    Badge::ReportsDelivered
                } else {
                    Badge::State(controller.state)
                },
            ),
            open: self.open(&controller.object, None),
            note: None,
            facts,
        }
    }

    fn sections(&self) -> Vec<Section> {
        let trace = self.trace;
        let mut sections: Vec<_> = trace
            .workloads
            .iter()
            .map(|workload| Section {
                open: self.open(&workload.object, None),
                ..workload_section(workload)
            })
            .chain(trace.controllers.iter().map(|item| self.controller(item)))
            .collect();
        if !trace.claims.is_empty() {
            let (title, note) = if trace.claims_conflict {
                (
                    "Competing claims",
                    Some(
                        "More than one controller claims this object. Each can overwrite the other.",
                    ),
                )
            } else {
                ("Ownership claim", None)
            };
            // A conflict explains the state, so it comes before what each controller reports.
            let index = if trace.claims_conflict {
                0
            } else {
                sections.len()
            };
            sections.insert(
                index,
                Section {
                    title: title.into(),
                    note,
                    facts: trace
                        .claims
                        .iter()
                        .map(|claim| Fact {
                            open: self
                                .claimant(claim)
                                .and_then(|controller| self.open(&controller.object, None)),
                            ..self.claim(provider(claim.provider), claim)
                        })
                        .collect(),
                    ..Default::default()
                },
            );
        }
        if !trace.owner_chain.is_empty() {
            sections.push(Section {
                title: "Owned by".into(),
                facts: trace
                    .owner_chain
                    .iter()
                    .map(|owner| Fact {
                        label: owner.kind.clone(),
                        value: match &owner.namespace {
                            Some(namespace) => format!("{namespace}/{}", owner.name),
                            None => owner.name.clone(),
                        },
                        note: None,
                        evidence: vec![format!(
                            "{} · metadata.ownerReferences{}",
                            basis_label(DeliveryBasis::LiveObservation),
                            owner
                                .uid
                                .as_ref()
                                .map_or_else(String::new, |uid| format!(" · UID {uid}"))
                        )],
                        open: self.open(owner, None),
                    })
                    .collect(),
                ..Default::default()
            });
        }
        sections
    }
}

pub(super) fn view(trace: &DeliveryTrace, timezone: TimestampTimezone) -> View {
    let builder = Builder { trace, timezone };
    let controllers = &trace.controllers;
    View {
        blockers: controllers
            .iter()
            .flat_map(|controller| {
                controller
                    .blockers
                    .iter()
                    .map(move |item| (controller, item))
            })
            .map(|(controller, blocker)| BlockerView {
                title: blocker_title(blocker),
                intentional: blocker.intentional,
                message: blocker.message.clone(),
                next_eligible: blocker
                    .next_eligible_at
                    .as_deref()
                    .map(|at| format!("Next eligible {}", zoned_timestamp(at, timezone))),
                evidence: blocker
                    .evidence
                    .iter()
                    .map(|evidence| evidence_line(evidence, timezone))
                    .collect(),
                inspect: builder
                    .resource(&blocker.inspect, Some(controller))
                    .map(|resource| Open {
                        label: format!("Inspect {}", object_label(&blocker.inspect)),
                        resource,
                    }),
            })
            .collect(),
        sections: builder.sections(),
        gaps: trace
            .gaps
            .iter()
            .chain(controllers.iter().flat_map(|controller| &controller.gaps))
            .map(|gap| {
                let reason = match gap.reason {
                    DeliveryGapReason::Denied => "Access denied",
                    DeliveryGapReason::Missing => "Not found",
                    DeliveryGapReason::Unavailable => "Unavailable",
                    DeliveryGapReason::Truncated => "Incomplete",
                    DeliveryGapReason::NotReported => "Not reported",
                };
                let object = gap
                    .object
                    .as_ref()
                    .map_or_else(String::new, |object| format!(" · {}", object_label(object)));
                (reason, format!("{object} · {}", gap.message))
            })
            .collect(),
        read_at: format!("Read {}", zoned_timestamp(&trace.read_at, timezone)),
    }
}

/// Images live Pods report, one row per container, image, digest and state. After an in-place edit
/// the Pod spec names an image that does not run yet, so it only stands in for a missing report.
fn workload_section(workload: &DeliveryWorkload) -> Section {
    let live = basis_label(DeliveryBasis::LiveObservation);
    let mut running: Vec<((bool, DeliveryContainer), Vec<String>)> = Vec::new();
    for pod in &workload.pods {
        for container in &pod.containers {
            let old = pod.revision == Some(kubecove_lib::models::DeliveryPodRevision::Previous);
            let pod = format!(
                "{}{}",
                object_label(&pod.object),
                if old { " (old revision)" } else { "" }
            );
            let mut shown = container.clone();
            // The kubelet can report a bare image ID, which names no image.
            shown.reported_image = shown
                .reported_image
                .filter(|reported| !reported.starts_with("sha256:"));
            if let Some(reported) = &shown.reported_image {
                shown.image.clone_from(reported);
            }
            let group = (old, shown);
            match running.iter_mut().find(|(other, _)| *other == group) {
                Some((_, pods)) => pods.push(pod),
                None => running.push((group, vec![pod])),
            }
        }
    }
    let mut facts: Vec<Fact> = running
        .into_iter()
        .map(|((_, container), pods)| {
            let count = pods.len();
            let mut note = format!(
                "{} {} in {count} {}",
                if container.init {
                    "Init container"
                } else {
                    "Container"
                },
                if container.ready {
                    "ready"
                } else {
                    "not ready"
                },
                if count == 1 { "Pod" } else { "Pods" },
            );
            if let Some(reason) = &container.reason {
                note.push_str(&format!(", {reason}"));
            }
            note.push_str(". ");
            if container.reported_image.is_none() {
                note.push_str("Image name declared, not reported. ");
            }
            match &container.image_id {
                Some(id) => note.push_str(&format!(
                    "Digest {}",
                    id.rsplit_once('@')
                        .map_or(id.as_str(), |(_, digest)| digest)
                )),
                None => note.push_str("Digest not reported."),
            }
            let mut named = pods[..count.min(EVIDENCE_POD_LIMIT)].join(", ");
            if count > EVIDENCE_POD_LIMIT {
                named.push_str(&format!(" and {} more", count - EVIDENCE_POD_LIMIT));
            }
            let mut evidence = vec![format!("{live} · {named} · {}", container.status_field())];
            if container.reported_image.is_none() {
                let list = if container.init {
                    "initContainers"
                } else {
                    "containers"
                };
                let declared = basis_label(DeliveryBasis::Declared);
                evidence.insert(
                    0,
                    format!("{declared} · {named} · spec.{list}[{}]", container.name),
                );
            }
            Fact {
                label: container.name,
                value: container.image,
                note: Some(note),
                evidence,
                open: None,
            }
        })
        .collect();
    let object = object_label(&workload.object);
    if workload.object.kind != "Pod" {
        facts.push(Fact {
            label: "Rollout".into(),
            value: match workload.rollout {
                DeliveryRollout::Complete => "Complete",
                DeliveryRollout::Progressing => "Progressing",
                DeliveryRollout::Failed => "Failed",
                DeliveryRollout::Unknown => "Unknown",
            }
            .into(),
            evidence: vec![format!("{live} · {object} · status")],
            ..Default::default()
        });
        facts.push(Fact {
            label: "Pod template".into(),
            value: if workload.template_images.is_empty() {
                "No images reported".into()
            } else {
                workload.template_images.join(", ")
            },
            note: Some("What Kubernetes was last told to run.".into()),
            evidence: vec![format!(
                "{} · {object} · spec.template.spec.containers",
                basis_label(DeliveryBasis::Declared)
            )],
            open: None,
        });
    }
    Section {
        title: format!("Running on {object}"),
        note: match (workload.pods_truncated, workload.pods.is_empty()) {
            (true, false) => Some("The Pod list is incomplete, so other images may be running."),
            (true, true) => {
                Some("The Pods could not be read, so the running images are unverified.")
            }
            (false, true) => Some("No Pods were found."),
            (false, false) => None,
        },
        facts,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests;
