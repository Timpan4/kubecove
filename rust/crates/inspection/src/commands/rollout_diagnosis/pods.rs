//! Current container and scheduling failures of a revision's Pods.

use super::objects::{Scope, object_ref};
use crate::models::{
    RolloutClaim, RolloutEvent, RolloutEvidence, RolloutEvidenceSource, RolloutFailure,
    RolloutFailureKind, redact_sensitive_detail,
};
use k8s_openapi::api::core::v1::{Container, ContainerStateTerminated, ContainerStatus, Pod};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;

/// Pods named per failure.
const MAX_FAILURE_PODS: usize = 5;

pub(super) fn owned_by(metadata: &ObjectMeta, owner_uid: &str) -> bool {
    metadata
        .owner_references
        .iter()
        .flatten()
        .any(|owner| owner.controller == Some(true) && owner.uid == owner_uid)
}

/// Terminating and finished Pods no longer count towards the rollout.
pub(super) fn is_active(pod: &Pod) -> bool {
    pod.metadata.deletion_timestamp.is_none()
        && !matches!(
            pod.status
                .as_ref()
                .and_then(|status| status.phase.as_deref()),
            Some("Succeeded" | "Failed")
        )
}

pub(super) fn is_ready(pod: &Pod) -> bool {
    pod.status
        .iter()
        .flat_map(|status| status.conditions.iter().flatten())
        .any(|condition| condition.type_ == "Ready" && condition.status == "True")
}

/// One entry per distinct failure. Pods that fail the same way share an entry.
pub(super) fn failures_of(scope: &Scope, pods: &[Pod]) -> Vec<RolloutFailure> {
    let mut groups: Vec<RolloutFailure> = Vec::new();
    for failure in pods
        .iter()
        .filter(|pod| is_active(pod))
        .flat_map(|pod| pod_failures(scope, pod))
    {
        let Some(group) = groups.iter_mut().find(|group| {
            group.kind == failure.kind
                && group.container == failure.container
                && group.init_container == failure.init_container
                && group.image == failure.image
                // Only image pulls alternate between reasons for one cause.
                && (group.kind == RolloutFailureKind::ImagePull || group.reason == failure.reason)
                && (group.kind != RolloutFailureKind::Unschedulable
                    || group.message == failure.message)
        }) else {
            groups.push(failure);
            continue;
        };
        let affected = group.affected + 1;
        let mut pods = std::mem::take(&mut group.pods);
        if pods.len() < MAX_FAILURE_PODS {
            pods.extend(failure.pods.iter().cloned());
        }
        // Pods alternate between ErrImagePull and a bare back-off. The one
        // that still carries the registry's reason explains the group.
        if group.registry_reason.is_none() && failure.registry_reason.is_some() {
            *group = failure;
        }
        group.affected = affected;
        group.pods = pods;
    }
    groups
}

fn pod_failures(scope: &Scope, pod: &Pod) -> Vec<RolloutFailure> {
    let Some(status) = pod.status.as_ref() else {
        return Vec::new();
    };
    let object = object_ref(scope, pod);
    let evidence = |source, path: String| RolloutEvidence {
        source,
        object: object.clone(),
        path,
    };
    if let Some(condition) = status.conditions.iter().flatten().find(|condition| {
        condition.type_ == "PodScheduled"
            && condition.status == "False"
            && condition.reason.as_deref() == Some("Unschedulable")
    }) {
        // Nothing has started, so there is no container status to report.
        return vec![RolloutFailure {
            kind: RolloutFailureKind::Unschedulable,
            reason: "Unschedulable".to_owned(),
            message: text(condition.message.as_deref()),
            container: None,
            init_container: false,
            image: None,
            last_exit: None,
            registry_reason: None,
            evidence: evidence(
                RolloutEvidenceSource::Condition,
                "condition PodScheduled".to_owned(),
            ),
            affected: 1,
            pods: vec![object.clone()],
        }];
    }
    let spec = pod.spec.as_ref();
    let init_specs = spec
        .and_then(|spec| spec.init_containers.as_deref())
        .unwrap_or_default();
    let specs = spec.map_or_default(|spec| spec.containers.as_slice());
    let init = status
        .init_container_statuses
        .iter()
        .flatten()
        .map(|status| (true, "initContainerStatuses", init_specs, status));
    let regular = status
        .container_statuses
        .iter()
        .flatten()
        .map(|status| (false, "containerStatuses", specs, status));
    init.chain(regular)
        .filter_map(|(init, field, specs, status)| {
            let current = current_failure(status)?;
            let evidence = evidence(
                RolloutEvidenceSource::ContainerStatus,
                format!("status.{field}[{}].state.{}", status.name, current.state),
            );
            let registry_reason = current
                .registry_message
                .as_deref()
                .map(|message| RolloutClaim {
                    message: redact_sensitive_detail(message),
                    evidence: evidence.clone(),
                });
            Some(RolloutFailure {
                kind: current.kind,
                reason: current.reason,
                message: text(current.message.as_deref()),
                container: Some(status.name.clone()),
                init_container: init,
                image: declared_image(specs, status),
                last_exit: status
                    .last_state
                    .as_ref()
                    .and_then(|state| state.terminated.as_ref())
                    .map(describe_exit),
                registry_reason,
                evidence,
                affected: 1,
                pods: vec![object.clone()],
            })
        })
        .collect()
}

struct CurrentFailure {
    kind: RolloutFailureKind,
    state: &'static str,
    reason: String,
    message: Option<String>,
    registry_message: Option<String>,
}

fn current_failure(status: &ContainerStatus) -> Option<CurrentFailure> {
    let state = status.state.as_ref()?;
    if let Some(waiting) = &state.waiting {
        let reason = waiting.reason.as_deref()?;
        let kind = match reason {
            "ErrImagePull" | "ImagePullBackOff" | "RegistryUnavailable" => {
                RolloutFailureKind::ImagePull
            }
            "CrashLoopBackOff" => RolloutFailureKind::CrashLoop,
            "CreateContainerConfigError"
            | "CreateContainerError"
            | "RunContainerError"
            | "InvalidImageName"
            | "ErrImageNeverPull" => RolloutFailureKind::ContainerConfig,
            _ => return None,
        };
        let message = waiting.message.clone();
        let registry_message = match reason {
            "ErrImagePull" | "RegistryUnavailable" => message
                .clone()
                .filter(|message| !message.trim().is_empty() && message != reason),
            "ImagePullBackOff" => message.as_deref().and_then(back_off_cause),
            _ => None,
        };
        return Some(CurrentFailure {
            kind,
            state: "waiting",
            reason: reason.to_owned(),
            message,
            registry_message,
        });
    }
    let ended = state.terminated.as_ref()?;
    (ended.exit_code != 0).then(|| CurrentFailure {
        kind: RolloutFailureKind::ContainerExit,
        state: "terminated",
        reason: ended.reason.clone().unwrap_or_else(|| "Error".to_owned()),
        message: Some(describe_exit(ended)),
        registry_message: None,
    })
}

/// What follows `Back-off pulling image "app:1"`. Older kubelets stop there.
fn back_off_cause(message: &str) -> Option<String> {
    let rest = message.strip_prefix("Back-off pulling image \"")?;
    let (_, cause) = rest.split_once('"')?;
    let cause = cause.trim_start_matches([':', ' ']).trim();
    (!cause.is_empty() && cause != "ErrImagePull").then(|| cause.to_owned())
}

/// The kubelet reports the pull error once in an Event of the Pod and then
/// only backs off. The Event fills the reason in for that Pod and image.
pub(super) fn apply_registry_events(failures: &mut [RolloutFailure], events: &[RolloutEvent]) {
    for failure in failures {
        if failure.kind != RolloutFailureKind::ImagePull || failure.registry_reason.is_some() {
            continue;
        }
        let Some(image) = failure.image.as_deref() else {
            continue;
        };
        let prefix = format!("Failed to pull image \"{image}\"");
        failure.registry_reason = events
            .iter()
            .filter(|event| event.reason == "Failed")
            .filter(|event| {
                failure
                    .pods
                    .iter()
                    .any(|pod| pod.uid == event.evidence.object.uid)
            })
            .find_map(|event| {
                let cause = event.message.strip_prefix(&prefix)?;
                let cause = cause.trim_start_matches([':', ' ']).trim();
                (!cause.is_empty()).then(|| RolloutClaim {
                    message: cause.to_owned(),
                    evidence: event.evidence.clone(),
                })
            });
    }
}

/// The image the Pod asks for. The status can name a resolved digest instead.
fn declared_image(specs: &[Container], status: &ContainerStatus) -> Option<String> {
    specs
        .iter()
        .find(|container| container.name == status.name)
        .and_then(|container| container.image.clone())
        .or_else(|| Some(status.image.clone()))
        .filter(|image| !image.is_empty())
}

fn describe_exit(ended: &ContainerStateTerminated) -> String {
    let reason = ended.reason.as_deref().unwrap_or("Terminated");
    format!("{reason} (exit {})", ended.exit_code)
}

fn text(value: Option<&str>) -> Option<String> {
    value
        .filter(|value| !value.trim().is_empty())
        .map(redact_sensitive_detail)
}
