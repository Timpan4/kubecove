//! Names what bounds the workload, from the evidence that was read. Nothing is inferred from a
//! part that is missing.
use super::quotas::{base, left};
use crate::commands::quantity::Quantity;
use crate::commands::resources::workload_diagnosis::requests::display;
use crate::models::{
    AutoscalerStatus, CapacityChain, CapacityFinding, CapacityFindingKind, NamedQuota,
};

/// `nodes` holds for every node. It explains a Pod only while one waits for a node.
pub(super) fn of(
    chain: &CapacityChain,
    nodes: Vec<(CapacityFindingKind, String)>,
) -> Vec<CapacityFinding> {
    let mut found = Vec::new();
    let refused = chain.creation.iter().flat_map(|creation| &creation.quotas);
    found.extend(refused.clone().map(refusal));
    if wants_more(chain) {
        for quota in chain.quotas.iter().flatten() {
            let known = refused
                .clone()
                .any(|named| named.object.name == quota.object.name);
            if known {
                continue;
            }
            found.extend(quota.limits.iter().filter(|limit| limit.short).map(|limit| {
                let resource = &limit.resource;
                let one = limit.per_pod.as_deref().unwrap_or_default();
                let left = remaining(resource, limit.used.as_deref(), Some(&limit.hard));
                CapacityFinding {
                    kind: CapacityFindingKind::QuotaExhausted,
                    summary: format!(
                        "ResourceQuota {} has {} of {resource} left, and one more Pod adds {one}.",
                        quota.object.name,
                        left.map_or_else(|| "too little".into(), |(_, text)| text),
                    ),
                    object: Some(quota.object.clone()),
                }
            }));
        }
    }
    for autoscaler in chain.autoscalers.iter().flatten() {
        found.extend(metrics(autoscaler));
        found.extend(maximum(autoscaler));
    }
    let Some(pending) = &chain.pending else {
        return found;
    };
    let gated = pending
        .condition
        .as_ref()
        .is_some_and(|condition| condition.reason.as_deref() == Some("SchedulingGated"));
    let nodes = if gated {
        let text = "The Pod has a scheduling gate, so the scheduler does not consider it yet.";
        vec![(CapacityFindingKind::UnsatisfiedConstraint, text.into())]
    } else {
        nodes
    };
    found.extend(nodes.into_iter().map(|(kind, summary)| CapacityFinding {
        kind,
        summary,
        object: Some(pending.object.clone()),
    }));
    found
}

/// The controller or an autoscaler wants more Pods than exist.
fn wants_more(chain: &CapacityChain) -> bool {
    let short = chain.pods.as_ref().is_some_and(|pods| {
        let exist = i32::try_from(pods.running + pods.waiting).unwrap_or(i32::MAX);
        pods.desired.is_some_and(|desired| desired > exist)
    });
    // Without both counts, nothing says that the autoscaler wants more.
    let mut autoscalers = chain.autoscalers.iter().flatten();
    short
        || autoscalers.any(|autoscaler| {
            let counts = autoscaler.desired.zip(autoscaler.current);
            counts.is_some_and(|(desired, current)| desired > current)
        })
}

fn remaining(resource: &str, used: Option<&str>, hard: Option<&str>) -> Option<(Quantity, String)> {
    let left = left(used?, hard?)?;
    Some((left, display(base(resource), left)))
}

fn refusal(quota: &NamedQuota) -> CapacityFinding {
    let name = &quota.object.name;
    let asked: Vec<String> = quota
        .limits
        .iter()
        .filter_map(|limit| {
            let refused = limit.refused.as_deref()?;
            let left = remaining(
                &limit.resource,
                limit.used.as_deref(),
                limit.hard.as_deref(),
            )?;
            // The amounts are read after the refusal, so only what is short now is named.
            let short = Quantity::parse(refused).is_none_or(|refused| left.0 < refused);
            short.then(|| {
                format!(
                    "It asked for {} {refused}, and {} is left.",
                    limit.resource, left.1
                )
            })
        })
        .collect();
    let named = quota.limits.iter().any(|limit| limit.refused.is_some());
    let unknown = quota
        .limits
        .iter()
        .any(|limit| limit.used.is_none() || limit.hard.is_none());
    let detail = if !asked.is_empty() {
        asked.join(" ")
    } else if !named {
        "The Pod does not specify every amount that the quota counts.".into()
    } else if unknown {
        "What is left is not known.".into()
    } else {
        "The quota has room for it now.".into()
    };
    CapacityFinding {
        kind: CapacityFindingKind::QuotaExhausted,
        summary: format!("ResourceQuota {name} refused a Pod. {detail}"),
        object: Some(quota.object.clone()),
    }
}

/// A metric without a value is missing, not zero.
fn metrics(autoscaler: &AutoscalerStatus) -> Option<CapacityFinding> {
    let active = condition(autoscaler, "ScalingActive");
    // At zero replicas the autoscaler is off and reads no metrics.
    if active.is_some_and(|(_, reason)| reason == Some("ScalingDisabled")) {
        return None;
    }
    let name = &autoscaler.object.name;
    let missing: Vec<&str> = autoscaler
        .metrics
        .iter()
        .filter(|metric| metric.measured.is_none())
        .map(|metric| metric.name.as_str())
        .collect();
    let scales = active.is_some_and(|(status, _)| status == "True");
    let summary = match (missing.is_empty(), scales) {
        (false, true) => format!(
            "HorizontalPodAutoscaler {name} has no value for {}. It scales on its other metrics.",
            missing.join(", ")
        ),
        (false, false) => format!(
            "HorizontalPodAutoscaler {name} has no value for {}, so it cannot scale on it.",
            missing.join(", ")
        ),
        (true, false) => {
            let reason = active?.1.filter(|reason| reason.starts_with("FailedGet"))?;
            format!("HorizontalPodAutoscaler {name} cannot read its metrics: {reason}.")
        }
        (true, true) => return None,
    };
    Some(CapacityFinding {
        kind: CapacityFindingKind::MissingMetric,
        summary,
        object: Some(autoscaler.object.clone()),
    })
}

fn maximum(autoscaler: &AutoscalerStatus) -> Option<CapacityFinding> {
    let limited = condition(autoscaler, "ScalingLimited")?;
    (limited == ("True", Some("TooManyReplicas"))).then(|| CapacityFinding {
        kind: CapacityFindingKind::AtMaximum,
        summary: format!(
            "HorizontalPodAutoscaler {} wants more than its maximum of {} replicas.",
            autoscaler.object.name, autoscaler.max
        ),
        object: Some(autoscaler.object.clone()),
    })
}

fn condition<'a>(
    autoscaler: &'a AutoscalerStatus,
    condition_type: &str,
) -> Option<(&'a str, Option<&'a str>)> {
    let found = autoscaler
        .conditions
        .iter()
        .find(|condition| condition.condition_type == condition_type)?;
    Some((found.status.as_str(), found.reason.as_deref()))
}
