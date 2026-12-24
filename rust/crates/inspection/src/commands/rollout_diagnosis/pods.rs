//! Current container and scheduling failures of a revision's Pods.

use super::objects::{Scope, object_ref};
use crate::commands::helpers::k8s_timestamp_to_datetime;
use crate::models::{
    RolloutClaim, RolloutEvent, RolloutEvidence, RolloutEvidenceSource, RolloutFailure,
    RolloutFailureKind, redact_sensitive_detail,
};
use chrono::{DateTime, Utc};
use k8s_openapi::api::core::v1::{
    Container, ContainerStateTerminated, ContainerStatus, Pod, PodCondition, Probe,
};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;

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

pub(super) fn pod_condition<'a>(pod: &'a Pod, kind: &str) -> Option<&'a PodCondition> {
    pod.status
        .as_ref()?
        .conditions
        .iter()
        .flatten()
        .find(|condition| condition.type_ == kind)
}

pub(super) fn is_ready(pod: &Pod) -> bool {
    pod_condition(pod, "Ready").is_some_and(|condition| condition.status == "True")
}

/// One entry per distinct failure. Pods that fail the same way share an entry.
pub(super) fn failures_of(scope: &Scope, pods: &[Pod]) -> Vec<RolloutFailure> {
    let active = pods.iter().filter(|pod| is_active(pod));
    grouped(active.flat_map(|pod| pod_failures(scope, pod)))
}

/// When an unready Pod counts as a failure rather than as one that is starting.
#[derive(Clone, Copy)]
pub(super) struct ReadinessDeadline {
    /// The Pod has run unready for this many seconds.
    pub(super) seconds: i32,
    /// Kubernetes still waits for the rollout, so no unready Pod holds it back yet.
    pub(super) in_progress: bool,
    /// When Kubernetes gave up on the rollout. It waited for a Pod that was unready by then.
    pub(super) gave_up: Option<DateTime<Utc>>,
    /// When the rollout finished. Every Pod was ready then, so one that ran by then lost that.
    pub(super) completed: Option<DateTime<Utc>>,
}

impl ReadinessDeadline {
    /// Kubernetes' default for `progressDeadlineSeconds`.
    pub(super) const DEFAULT: Self = Self {
        seconds: 600,
        in_progress: false,
        gave_up: None,
        completed: None,
    };
}

/// Pods whose containers all run while the Pod condition says not ready. A Pod
/// that only just started looks the same, so `deadline` tells them apart.
pub(super) fn not_ready_failures(
    scope: &Scope,
    pods: &[Pod],
    deadline: ReadinessDeadline,
) -> Vec<RolloutFailure> {
    if deadline.in_progress {
        return Vec::new();
    }
    let now = Utc::now();
    grouped(pods.iter().filter(|pod| is_active(pod)).filter_map(|pod| {
        let status = pod.status.as_ref()?;
        let condition =
            pod_condition(pod, "Ready").filter(|condition| condition.status == "False")?;
        let containers = status.container_statuses.as_deref().unwrap_or_default();
        if containers.is_empty() {
            return None;
        }
        let sidecars = sidecar_statuses(pod).collect::<Option<Vec<_>>>()?;
        let statuses = || {
            let sidecars = sidecars.iter().map(|status| (true, *status));
            sidecars.chain(containers.iter().map(|status| (false, status)))
        };
        // `None` unless every container and every sidecar runs.
        let running = statuses()
            .map(|(_, status)| status.state.as_ref()?.running.as_ref())
            .collect::<Option<Vec<_>>>()?;
        let started = running
            .iter()
            .filter_map(|state| k8s_timestamp_to_datetime(&state.started_at.as_ref()?.0))
            .max();
        let unready = k8s_timestamp_to_datetime(&condition.last_transition_time.as_ref()?.0)?;
        // A Pod is also unready while it pulls images, so its wait starts with its containers.
        let since = started.map_or(unready, |started| started.max(unready));
        // What the Deployment reports can be older than this run of the containers. These times
        // have whole seconds, so two in the same second have no known order.
        let lost = deadline.completed.is_some_and(|completed| {
            started.is_some_and(|started| {
                let ran_by_then = started < completed && completed <= unready;
                ran_by_then || (started < unready && was_ready(pod, unready))
            })
        });
        let proven = lost || deadline.gave_up.is_some_and(|gave_up| since < gave_up);
        let allowed = i64::from(deadline.seconds).max(startup_seconds(pod));
        // Kubernetes takes any 32-bit period and threshold, so the product can be out of range.
        let allowed = chrono::Duration::try_seconds(allowed).unwrap_or(chrono::Duration::MAX);
        if !proven && now - since < allowed {
            return None;
        }
        let mut unready = statuses().filter(|(_, status)| !status.ready);
        // With several, or with a readiness gate, no single container is to blame.
        let culprit = unready.next().filter(|_| unready.next().is_none());
        let spec = pod.spec.as_ref();
        let specs = |init: bool| {
            let init_specs = spec.and_then(|spec| spec.init_containers.as_deref());
            let specs = spec.map(|spec| spec.containers.as_slice());
            if init { init_specs } else { specs }.unwrap_or_default()
        };
        let object = object_ref(scope, pod);
        Some(RolloutFailure {
            kind: RolloutFailureKind::NotReady,
            reason: condition
                .reason
                .clone()
                .unwrap_or_else(|| "NotReady".to_owned()),
            message: text(condition.message.as_deref()),
            container: culprit.map(|(_, status)| status.name.clone()),
            init_container: culprit.is_some_and(|(init, _)| init),
            image: culprit.and_then(|(init, status)| declared_image(specs(init), status)),
            last_exit: None,
            registry_reason: None,
            evidence: RolloutEvidence {
                source: RolloutEvidenceSource::Condition,
                object: object.clone(),
                path: "condition Ready".to_owned(),
            },
            affected: 1,
            pods: vec![object],
        })
    }))
}

/// Whether a Pod that is unready since `unready` was ready before. The kubelet writes `Ready` as
/// False in its first status, no later than `Initialized`, and moves the time only on a change.
fn was_ready(pod: &Pod, unready: DateTime<Utc>) -> bool {
    pod_condition(pod, "Initialized")
        .filter(|condition| condition.status == "True")
        .and_then(|condition| {
            k8s_timestamp_to_datetime(&condition.last_transition_time.as_ref()?.0)
        })
        .is_some_and(|initialized| initialized < unready)
}

/// How long the probes of the slowest container that is not ready let it take from its start.
fn startup_seconds(pod: &Pod) -> i64 {
    let status = pod.status.as_ref();
    let statuses = status.into_iter().flat_map(|status| {
        let init = status.init_container_statuses.iter().flatten();
        init.chain(status.container_statuses.iter().flatten())
    });
    let unready: Vec<_> = statuses.filter(|status| !status.ready).collect();
    let specs = pod.spec.iter().flat_map(|spec| {
        let init = spec.init_containers.iter().flatten();
        init.chain(&spec.containers)
    });
    specs
        .filter_map(|container| {
            let status = unready
                .iter()
                .find(|status| status.name == container.name)?;
            // The kubelet runs no other probe until the startup probe succeeds.
            let startup = container
                .startup_probe
                .as_ref()
                .filter(|_| status.started != Some(true))
                .map_or(0, |probe| {
                    probe_seconds(probe, probe.failure_threshold.unwrap_or(3))
                });
            let readiness = container.readiness_probe.as_ref().map_or(0, |probe| {
                probe_seconds(probe, probe.success_threshold.unwrap_or(1))
            });
            Some(startup.max(readiness))
        })
        .max()
        .unwrap_or(0)
}

/// The initial delay of a probe and `times` runs of it.
fn probe_seconds(probe: &Probe, times: i32) -> i64 {
    let period = i64::from(probe.period_seconds.unwrap_or(10));
    i64::from(probe.initial_delay_seconds.unwrap_or(0))
        + period * i64::from(times)
        + i64::from(probe.timeout_seconds.unwrap_or(1))
}

/// The status of each init container that keeps running beside the Pod's
/// containers, or `None` for one the kubelet has not reported.
fn sidecar_statuses(pod: &Pod) -> impl Iterator<Item = Option<&ContainerStatus>> {
    let specs = pod.spec.iter().flat_map(|spec| &spec.init_containers);
    let statuses = pod
        .status
        .as_ref()
        .and_then(|status| status.init_container_statuses.as_deref())
        .unwrap_or_default();
    specs
        .flatten()
        .filter(|container| container.restart_policy.as_deref() == Some("Always"))
        .map(move |container| statuses.iter().find(|status| status.name == container.name))
}

fn grouped(failures: impl Iterator<Item = RolloutFailure>) -> Vec<RolloutFailure> {
    let mut groups: Vec<RolloutFailure> = Vec::new();
    for failure in failures {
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
        pods.extend(failure.pods.iter().cloned());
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
