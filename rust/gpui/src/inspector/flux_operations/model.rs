//! What the Flux operations section and its review say, as `flux-operations-model.ts` says it. Rust
//! writes the reasons, the effect and the warnings, and they are shown as they are.

use crate::preferences::TimestampTimezone;
use kubecove_lib::models::{
    AppError, DeliveryClaim, DeliveryObjectRef, DeliveryProvider, DeliveryRevisionRole,
    DeliverySource, FluxFieldChange, FluxOperationAvailability, FluxOperationConsumers,
    FluxOperationKind, FluxOperationPermission, FluxOperationPreview, FluxOperationState,
    FluxOperationTarget, FluxQueuedState, FluxReleaseSettings, FluxRemediation, ResourceSummary,
};

/// Rust's own unconfirmed message, for an answer that was lost before it reached this client.
pub(super) const UNCONFIRMED: &str = "The answer from Kubernetes was lost, so the request may or may not be stored. KubeCove does not send it again. Check the object before you start a new review.";

/// Replaces the message of a lost answer once a report shows the request.
pub(super) const FOUND: &str =
    "A later read shows this request on the object. This does not show that Flux acted on it.";

pub(super) fn unobserved(error: &str) -> String {
    format!(
        "The state before this operation could not be read, so its result cannot be followed. {error}"
    )
}

pub(super) const WORKSPACE_CHANGED: &str =
    "Nothing was written. The workspace changed since the review. Review the operation again.";

pub(super) const OLD_ARTIFACT: &str =
    "This does not fetch the source. If you expect a newer revision, reconcile the source first.";

/// The object to act on, or `None` for a resource that is not one of Flux's own. Rust says which
/// kinds and versions have operations, and why another one has none.
pub(super) fn target(resource: &ResourceSummary, uid: String) -> Option<FluxOperationTarget> {
    let api_version = resource.api_version.as_deref()?;
    let group = api_version.split('/').next()?;
    if !group.ends_with(".toolkit.fluxcd.io") {
        return None;
    }
    Some(FluxOperationTarget {
        cluster_context: resource.cluster.clone(),
        api_version: api_version.to_owned(),
        kind: resource.kind.clone(),
        namespace: resource.namespace.clone()?,
        name: resource.name.clone(),
        uid,
    })
}

/// Whether Flux fetches the object instead of applying it.
pub(super) fn is_source(target: &FluxOperationTarget) -> bool {
    !matches!(target.kind.as_str(), "Kustomization" | "HelmRelease")
}

pub(super) struct OperationText {
    /// Part of the element IDs.
    pub(super) id: &'static str,
    pub(super) label: &'static str,
    /// Names the operation in "Review {noun} for ...".
    pub(super) noun: &'static str,
    pub(super) description: &'static str,
}

pub(super) fn text(operation: FluxOperationKind, source: bool) -> OperationText {
    match operation {
        FluxOperationKind::Reconcile => OperationText {
            id: "reconcile",
            label: "Reconcile now",
            noun: "reconcile",
            description: if source {
                "Ask Flux to fetch this source now."
            } else {
                "Ask Flux to apply the artifact its source already has. The source is not fetched."
            },
        },
        FluxOperationKind::Suspend => OperationText {
            id: "suspend",
            label: "Suspend",
            noun: "suspend",
            description: if source {
                "Stop Flux from fetching this source until it is resumed."
            } else {
                "Stop Flux from reconciling this object until it is resumed."
            },
        },
        FluxOperationKind::Resume => OperationText {
            id: "resume",
            label: "Resume",
            noun: "resume",
            description: "Let Flux work on this object again, starting now.",
        },
    }
}

pub(super) fn label(operation: FluxOperationKind) -> &'static str {
    text(operation, false).label
}

/// The operations to show. The object is suspended or it is not, so only one of Suspend and
/// Resume can apply.
pub(super) fn listed(state: &FluxOperationState) -> Vec<&FluxOperationAvailability> {
    let hidden = if state.suspended {
        FluxOperationKind::Suspend
    } else {
        FluxOperationKind::Resume
    };
    state
        .operations
        .iter()
        .filter(|item| item.operation != hidden)
        .collect()
}

/// Why an operation cannot be reviewed now. The object's own state comes before the permission.
pub(super) fn blocked(item: &FluxOperationAvailability) -> Option<&str> {
    if item.available {
        return None;
    }
    Some(
        item.blocked_reason
            .as_deref()
            .unwrap_or(&item.permission.reason),
    )
}

/// Rust starts every execute error that wrote nothing with this. Any other error is unconfirmed.
pub(super) fn nothing_written(error: &AppError) -> bool {
    error.message.starts_with("Nothing was written.")
}

pub(super) fn review_title(operation: FluxOperationKind, target: &FluxOperationTarget) -> String {
    format!(
        "Review {} for {}",
        text(operation, false).noun,
        object_title(&target.kind, Some(&target.namespace), &target.name)
    )
}

pub(super) fn object_title(kind: &str, namespace: Option<&str>, name: &str) -> String {
    match namespace {
        Some(namespace) => format!("{kind} {namespace}/{name}"),
        None => format!("{kind} {name}"),
    }
}

fn object(object: &DeliveryObjectRef) -> String {
    object_title(&object.kind, object.namespace.as_deref(), &object.name)
}

/// The source objects of a review, with the name of the button that opens each.
pub(super) fn source_objects(
    preview: &FluxOperationPreview,
) -> impl Iterator<Item = (String, &DeliveryObjectRef)> {
    preview
        .sources
        .iter()
        .filter_map(|source| source.object.as_ref())
        .map(|source| (format!("Open {}", object(source)), source))
}

/// Whether the operation applies what a source fetched earlier, which can be old.
pub(super) fn uses_old_artifact(preview: &FluxOperationPreview) -> bool {
    !is_source(&preview.target)
        && preview.operation != FluxOperationKind::Suspend
        && source_objects(preview).next().is_some()
}

/// When the source got the artifact that the operation applies.
pub(super) fn fetched_at(
    preview: &FluxOperationPreview,
    timezone: TimestampTimezone,
) -> Option<String> {
    let available = preview
        .revisions
        .iter()
        .find(|revision| revision.role == DeliveryRevisionRole::Available)?;
    let recorded = available.evidence.recorded_at.as_deref()?;
    let time = super::super::delivery_trace::zoned_timestamp(recorded, timezone);
    Some(format!("Available since {time}"))
}

/// Lines under one heading of the review.
pub(super) struct Section {
    pub(super) title: &'static str,
    pub(super) lines: Vec<String>,
    /// Facts to weigh before the submit, not just context.
    pub(super) caution: bool,
}

/// What the review shows below the effect, most important first. A section without lines is left
/// out.
pub(super) fn sections(
    preview: &FluxOperationPreview,
    permission: Option<&FluxOperationPermission>,
) -> Vec<Section> {
    let queued = preview.queued_change.as_ref();
    let waits = queued.is_some_and(|queued| queued.state == FluxQueuedState::Waiting);
    let mut source = lines(&preview.sources, source_line);
    source.extend(preview.revisions.iter().map(|revision| {
        let role = match revision.role {
            DeliveryRevisionRole::Configured => "Configured",
            DeliveryRevisionRole::Available => "Available",
            DeliveryRevisionRole::Attempted => "Attempted",
            DeliveryRevisionRole::Applied => "Applied",
        };
        format!("{role}: {}", revision.value)
    }));
    let section = |title, caution, lines| Section {
        title,
        lines,
        caution,
    };
    [
        section("Read before you continue", true, preview.warnings.clone()),
        section("Field changes", false, lines(&preview.changes, change)),
        section(
            "Blocked now",
            true,
            lines(&preview.blockers, |blocker| blocker.message.clone()),
        ),
        section(
            "Queued change",
            waits,
            queued
                .map(|queued| queued.message.clone())
                .into_iter()
                .collect(),
        ),
        section(SOURCE, false, source),
        section("Managed by", false, lines(&preview.owners, owner)),
        section("Depends on", false, lines(&preview.dependencies, object)),
        section(
            "Used by",
            false,
            preview
                .consumers
                .as_ref()
                .map(consumers)
                .unwrap_or_default(),
        ),
        section(
            "Remediation and drift",
            false,
            preview.release.as_ref().map(release).unwrap_or_default(),
        ),
        section(
            "Permission",
            false,
            permission
                .map(|item| format!("{}: {}", item.required_permission, item.reason))
                .into_iter()
                .collect(),
        ),
        section(
            "Not verified",
            false,
            lines(&preview.gaps, |gap| gap.message.clone()),
        ),
    ]
    .into_iter()
    .filter(|section| !section.lines.is_empty())
    .collect()
}

/// The section that also opens the source objects.
pub(super) const SOURCE: &str = "Source";

fn lines<T>(items: &[T], line: impl Fn(&T) -> String) -> Vec<String> {
    items.iter().map(line).collect()
}

fn change(change: &FluxFieldChange) -> String {
    format!(
        "{}: {} → {}",
        change.field,
        change.before.as_deref().unwrap_or("Not set"),
        change.after.as_deref().unwrap_or("Not set")
    )
}

fn owner(claim: &DeliveryClaim) -> String {
    let provider = match claim.provider {
        DeliveryProvider::Argo => "Argo CD",
        DeliveryProvider::Flux => "Flux",
    };
    let title = object_title(&claim.kind, claim.namespace.as_deref(), &claim.name);
    format!("{provider} {title}")
}

fn source_line(source: &DeliverySource) -> String {
    match &source.path {
        Some(path) => format!("{}, path {path}", source.label),
        None => source.label.clone(),
    }
}

fn release(settings: &FluxReleaseSettings) -> Vec<String> {
    let drift = match settings.drift_detection.as_str() {
        "enabled" => "Enabled, corrects drift",
        "warn" => "Warn only",
        "disabled" => "Disabled",
        other => other,
    };
    let count = |amount: i64, noun: &str| {
        let plural = if amount == 1 { "" } else { "s" };
        format!("{amount} {noun}{plural}")
    };
    vec![
        format!("Install: {}", remediation(&settings.install)),
        format!("Upgrade: {}", remediation(&settings.upgrade)),
        format!("Drift detection: {drift}"),
        format!(
            "Reported failures: {}, {}",
            count(settings.install_failures, "install"),
            count(settings.upgrade_failures, "upgrade")
        ),
    ]
}

fn remediation(settings: &FluxRemediation) -> String {
    let remediation = &settings.remediation;
    if settings.strategy.as_deref() == Some("RetryOnFailure") {
        return "Retries without remediation.".into();
    }
    let retries = match settings.retries {
        0 if settings.remediate_last_failure => {
            return format!("No retries, {remediation} after a failure.");
        }
        0 => return "No retries. The failure is left as it is.".into(),
        ..0 => return format!("Unlimited retries, {remediation} before each."),
        1 => "1 retry".to_owned(),
        count => format!("{count} retries"),
    };
    let last = if settings.remediate_last_failure {
        " and after the last failure."
    } else {
        ". The last failure is left as it is."
    };
    format!("{retries}, {remediation} before each{last}")
}

fn consumers(consumers: &FluxOperationConsumers) -> Vec<String> {
    let mut lines = lines(&consumers.objects, object);
    let hidden = consumers.total.saturating_sub(consumers.objects.len());
    if hidden > 0 {
        lines.push(format!("{hidden} more are not shown."));
    }
    if !consumers.complete {
        lines.push("This list may be incomplete.".into());
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::{blocked, listed, nothing_written, remediation};
    use kubecove_lib::models::{
        AppError, AppErrorKind, FluxOperationKind, FluxOperationState, FluxRemediation,
    };
    use serde_json::json;

    fn state(suspended: bool) -> FluxOperationState {
        let permission = json!({ "allowed": false, "reason": "Kubernetes denied patch helmreleases.helm.toolkit.fluxcd.io.", "requiredPermission": "patch helmreleases.helm.toolkit.fluxcd.io" });
        let item = |operation: &str, blocked: Option<&str>| {
            let mut item =
                json!({ "operation": operation, "available": false, "permission": permission });
            if let Some(reason) = blocked {
                item["blockedReason"] = json!(reason);
            }
            item
        };
        serde_json::from_value(json!({
            "target": { "clusterContext": "dev", "apiVersion": "helm.toolkit.fluxcd.io/v2", "kind": "HelmRelease", "namespace": "shop", "name": "api", "uid": "uid-1" },
            "resourceVersion": "4",
            "suspended": suspended,
            "operations": [
                item("reconcile", suspended.then_some("HelmRelease shop/api is suspended, so a reconcile request does nothing. Resume it first.")),
                item("suspend", None),
                item("resume", None),
            ],
        }))
        .unwrap()
    }

    // Failure mode: both Suspend and Resume show.
    #[test]
    fn only_the_operation_that_changes_the_suspension_shows() {
        for (suspended, expected) in [
            (false, FluxOperationKind::Suspend),
            (true, FluxOperationKind::Resume),
        ] {
            let state = state(suspended);
            let shown: Vec<_> = listed(&state).iter().map(|item| item.operation).collect();
            assert_eq!(shown, [FluxOperationKind::Reconcile, expected]);
        }
    }

    #[test]
    fn the_state_of_the_object_explains_a_block_before_its_permission() {
        let suspended = state(true);
        let reason = |index: usize| blocked(&suspended.operations[index]).unwrap();
        assert!(reason(0).contains("Resume it first"));
        assert!(reason(2).starts_with("Kubernetes denied"));
    }

    // Failure mode: a lost connection reads as a refusal, which offers the same request again.
    #[test]
    fn only_a_stated_refusal_means_nothing_was_written() {
        let error = |message: &str| AppError::new(message, AppErrorKind::Network);
        assert!(nothing_written(&error(
            "Nothing was written. Flux operation review expired, review the action again"
        )));
        assert!(!nothing_written(&error(
            "connection closed before message completed"
        )));
        assert!(!nothing_written(&error(
            "The server said: Nothing was written."
        )));
    }

    // Failure mode: a release that is left failed reads as one that rolls back.
    #[test]
    fn remediation_says_what_happens_after_the_last_failure() {
        for (strategy, retries, last, expected) in [
            (None, 0, false, "No retries. The failure is left as it is."),
            (None, 0, true, "No retries, rollback after a failure."),
            (None, -1, false, "Unlimited retries, rollback before each."),
            (
                None,
                1,
                false,
                "1 retry, rollback before each. The last failure is left as it is.",
            ),
            (
                None,
                3,
                true,
                "3 retries, rollback before each and after the last failure.",
            ),
            (
                Some("RetryOnFailure"),
                3,
                true,
                "Retries without remediation.",
            ),
        ] {
            let settings = FluxRemediation {
                strategy: strategy.map(str::to_owned),
                retries,
                remediation: "rollback".into(),
                remediate_last_failure: last,
            };
            assert_eq!(remediation(&settings), expected);
        }
    }
}
