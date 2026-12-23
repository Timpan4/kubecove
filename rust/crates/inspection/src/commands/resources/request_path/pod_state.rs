//! Readiness of one Pod, as its status reports it.

use crate::models::redact_sensitive_detail;
use k8s_openapi::api::core::v1::{Pod, PodCondition};

const MAX_CONDITION_CHARS: usize = 300;

fn phase(pod: &Pod) -> Option<&str> {
    pod.status.as_ref()?.phase.as_deref()
}

pub(super) fn is_finished(pod: &Pod) -> bool {
    matches!(phase(pod), Some("Succeeded" | "Failed"))
}

fn ready_condition(pod: &Pod) -> Option<&PodCondition> {
    let conditions = pod.status.as_ref()?.conditions.as_ref()?;
    conditions
        .iter()
        .find(|condition| condition.type_ == "Ready")
}

pub(super) fn is_ready(pod: &Pod) -> bool {
    !is_finished(pod)
        && pod.metadata.deletion_timestamp.is_none()
        && ready_condition(pod).is_some_and(|condition| condition.status == "True")
}

/// The Pod's readiness, with the reason and message that Kubernetes reports.
pub(super) fn pod_state(pod: &Pod) -> String {
    if is_finished(pod) {
        return format!("Finished, phase {}", phase(pod).unwrap_or_default());
    }
    if pod.metadata.deletion_timestamp.is_some() {
        return "Terminating".to_owned();
    }
    let Some(condition) = ready_condition(pod) else {
        return format!(
            "No Ready condition, phase {}",
            phase(pod).unwrap_or("not reported")
        );
    };
    if condition.status == "True" {
        return "Ready".to_owned();
    }
    let reported: Vec<_> = [&condition.reason, &condition.message]
        .into_iter()
        .flatten()
        .filter(|text| !text.trim().is_empty())
        .map(String::as_str)
        .collect();
    let detail: String = redact_sensitive_detail(&reported.join(", "))
        .chars()
        .take(MAX_CONDITION_CHARS)
        .collect();
    let detail = detail.trim_end_matches('.');
    if detail.is_empty() {
        format!("Ready is {}", condition.status)
    } else {
        format!("Ready is {}, {detail}", condition.status)
    }
}
