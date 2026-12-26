//! The Pod's ephemeral containers as its spec and the kubelet report them.
use crate::models::{DebugContainerPhase, DebugContainerStatus};
use k8s_openapi::api::core::v1::{ContainerState, EphemeralContainer, Pod};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::Time;

/// Waiting reasons that are part of a normal start.
const STARTING: [&str; 2] = ["ContainerCreating", "PodInitializing"];

pub(super) fn all(pod: &Pod) -> Vec<DebugContainerStatus> {
    let containers = pod
        .spec
        .iter()
        .filter_map(|spec| spec.ephemeral_containers.as_ref())
        .flatten();
    containers
        .map(|container| {
            let state = pod
                .status
                .iter()
                .filter_map(|status| status.ephemeral_container_statuses.as_ref())
                .flatten()
                .find(|status| status.name == container.name)
                .and_then(|status| status.state.as_ref());
            project(container, state)
        })
        .collect()
}

fn project(container: &EphemeralContainer, state: Option<&ContainerState>) -> DebugContainerStatus {
    let mut status = DebugContainerStatus {
        name: container.name.clone(),
        image: container.image.clone().unwrap_or_default(),
        target_container: container
            .target_container_name
            .clone()
            .filter(|name| !name.is_empty()),
        phase: DebugContainerPhase::Pending,
        reason: None,
        message: None,
        failing: false,
        started_at: None,
        finished_at: None,
        exit_code: None,
        attachable: false,
    };
    let Some(state) = state else {
        return status;
    };
    if let Some(running) = &state.running {
        status.phase = DebugContainerPhase::Running;
        status.started_at = time(running.started_at.as_ref());
        status.attachable = container.stdin == Some(true) && container.tty == Some(true);
    } else if let Some(ended) = &state.terminated {
        status.phase = DebugContainerPhase::Terminated;
        status.reason.clone_from(&ended.reason);
        // An ended container's message is its own output, which stays out of status reads.
        status.started_at = time(ended.started_at.as_ref());
        status.finished_at = time(ended.finished_at.as_ref());
        status.exit_code = Some(ended.exit_code);
    } else if let Some(waiting) = &state.waiting {
        status.phase = DebugContainerPhase::Waiting;
        status.failing = waiting
            .reason
            .as_deref()
            .is_some_and(|reason| !reason.is_empty() && !STARTING.contains(&reason));
        status.reason.clone_from(&waiting.reason);
        status.message.clone_from(&waiting.message);
    }
    status
}

fn time(time: Option<&Time>) -> Option<String> {
    time.map(|time| time.0.to_string())
}
