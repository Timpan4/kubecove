//! What a Pending Pod asks for and what the scheduler reported about it.
use super::super::budget_inventory::{requirement, selector_text};
use super::requests::{RequestSpec, pod_requests};
use super::{Reads, capacity, condition, scheduler_message};
use crate::commands::MAX_LIST_CONCURRENCY;
use crate::models::{
    AppError, AppErrorKind, DeclaredConstraint, DeliveryGapReason, PodClaim, PodScheduling,
    ReportedCondition, ReportedEvent, SchedulerReasons,
};
use k8s_openapi::api::core::v1::{
    Affinity, NodeSelectorRequirement, NodeSelectorTerm, PersistentVolumeClaim, Pod,
    PodAffinityTerm, PodSpec, Toleration, TopologySpreadConstraint,
};
use kubecove_kube::commands::list_projection::bounded_join_all;
use serde::Deserialize;

const MAX_CLAIMS: usize = 16;

pub(super) async fn read(reads: &mut Reads, pod: &Pod) -> Result<PodScheduling, AppError> {
    let spec = pod.spec.clone().unwrap_or_default();
    let node = spec.node_name.clone().filter(|name| !name.is_empty());
    let condition = scheduled_condition(pod);
    let gated = condition
        .as_ref()
        .is_some_and(|condition| condition.reason.as_deref() == Some("SchedulingGated"));
    let requests = request_spec(&spec)?;
    let requests = pod_requests(&requests);
    if requests.is_none() {
        reads.gap(
            DeliveryGapReason::Unavailable,
            "Pod requests: an amount in the Pod spec could not be parsed.".into(),
            None,
        );
    }
    let mut scheduling = PodScheduling {
        requests: requests
            .as_ref()
            .map_or_default(super::requests::PodRequests::rows),
        node,
        condition,
        events: Vec::new(),
        reasons: None,
        constraints: Vec::new(),
        claims: Vec::new(),
        capacity: None,
    };
    // Past the scheduler, its old Events and the node totals no longer explain the Pod.
    if scheduling.node.is_some() {
        return Ok(scheduling);
    }
    let name = pod.metadata.name.as_deref().unwrap_or_default();
    let object = reads.reference("Pod", name, pod.metadata.uid.as_deref());
    scheduling.events = reads.events(&object, "FailedScheduling").await?;
    scheduling.reasons = reasons(scheduling.condition.as_ref(), &scheduling.events);
    scheduling.constraints = constraints(&spec);
    scheduling.claims = claims(reads, name, &spec).await?;
    if let Some(requests) = requests.filter(|_| !gated) {
        scheduling.capacity = capacity::read(reads, &requests.amounts).await?;
    }
    Ok(scheduling)
}

pub(crate) fn request_spec(spec: &PodSpec) -> Result<RequestSpec, AppError> {
    serde_json::to_value(spec)
        .and_then(RequestSpec::deserialize)
        .map_err(|error| {
            AppError::new(error.to_string(), AppErrorKind::Serialization).with_source(error)
        })
}

pub(crate) fn scheduled_condition(pod: &Pod) -> Option<ReportedCondition> {
    let conditions = pod.status.as_ref()?.conditions.as_ref()?;
    let found = conditions
        .iter()
        .find(|condition| condition.type_ == "PodScheduled")?;
    Some(condition(
        &found.type_,
        &found.status,
        found.reason.as_ref(),
        found.message.as_ref(),
        found.last_transition_time.as_ref(),
    ))
}

/// Parses the condition, which is current, and an Event only when the condition says nothing.
pub(crate) fn reasons(
    condition: Option<&ReportedCondition>,
    events: &[ReportedEvent],
) -> Option<SchedulerReasons> {
    let message = condition.and_then(|condition| condition.message.as_deref());
    let (source, message) = if let Some(message) = message {
        ("PodScheduled condition".to_string(), message)
    } else {
        let event = events.first()?;
        (format!("Event {}", event.name), event.message.as_str())
    };
    let (nodes, reasons) = scheduler_message::parse(message)?;
    Some(SchedulerReasons {
        source,
        nodes,
        reasons,
    })
}

pub(crate) fn constraints(spec: &PodSpec) -> Vec<DeclaredConstraint> {
    let mut found = Vec::new();
    let mut add = |label: &str, value: String, field: &str| {
        found.push(DeclaredConstraint {
            label: label.into(),
            value,
            field: field.into(),
        });
    };
    for gate in spec.scheduling_gates.iter().flatten() {
        add("Scheduling gate", gate.name.clone(), "spec.schedulingGates");
    }
    if let Some(name) = spec.scheduler_name.as_deref()
        && name != "default-scheduler"
    {
        add("Scheduler", name.into(), "spec.schedulerName");
    }
    for (key, value) in spec.node_selector.iter().flatten() {
        add(
            "Node selector",
            format!("{key}={value}"),
            "spec.nodeSelector",
        );
    }
    if let Some(affinity) = &spec.affinity {
        affinities(affinity, &mut add);
    }
    for constraint in spec.topology_spread_constraints.iter().flatten() {
        add(
            "Topology spread",
            spread(constraint),
            "spec.topologySpreadConstraints",
        );
    }
    for toleration in spec.tolerations.iter().flatten() {
        add("Toleration", tolerated(toleration), "spec.tolerations");
    }
    found
}

/// Only required terms. Preferred ones never keep a Pod from being scheduled.
fn affinities(affinity: &Affinity, add: &mut impl FnMut(&str, String, &str)) {
    let node = affinity.node_affinity.as_ref();
    let required = node.and_then(|node| {
        node.required_during_scheduling_ignored_during_execution
            .as_ref()
    });
    if let Some(selector) = required {
        let terms = selector.node_selector_terms.iter().map(node_term);
        add(
            "Required node affinity",
            terms.collect::<Vec<_>>().join(" or "),
            "spec.affinity.nodeAffinity",
        );
    }
    let near = affinity.pod_affinity.as_ref();
    let near = near.and_then(|pod| {
        pod.required_during_scheduling_ignored_during_execution
            .as_ref()
    });
    for term in near.into_iter().flatten() {
        add(
            "Required Pod affinity",
            pod_term(term),
            "spec.affinity.podAffinity",
        );
    }
    let apart = affinity.pod_anti_affinity.as_ref();
    let apart = apart.and_then(|pod| {
        pod.required_during_scheduling_ignored_during_execution
            .as_ref()
    });
    for term in apart.into_iter().flatten() {
        add(
            "Required Pod anti-affinity",
            pod_term(term),
            "spec.affinity.podAntiAffinity",
        );
    }
}

pub(crate) fn node_term(term: &NodeSelectorTerm) -> String {
    let requirements = |list: &Option<Vec<NodeSelectorRequirement>>| {
        list.iter()
            .flatten()
            .map(|item| requirement(&item.key, &item.operator, item.values.as_deref()))
            .collect::<Vec<_>>()
    };
    let mut parts = requirements(&term.match_expressions);
    parts.extend(requirements(&term.match_fields));
    if parts.is_empty() {
        // Kubernetes matches no node with an empty term.
        "an empty term, which matches no node".into()
    } else {
        parts.join(" and ")
    }
}

fn pod_term(term: &PodAffinityTerm) -> String {
    let selector = match &term.label_selector {
        Some(_) => selector_text(term.label_selector.as_ref()),
        None => "no Pods".into(),
    };
    format!("per {}: {selector}", term.topology_key)
}

fn spread(constraint: &TopologySpreadConstraint) -> String {
    let effect = match constraint.when_unsatisfiable.as_str() {
        "ScheduleAnyway" => "preferred only",
        _ => "required",
    };
    format!(
        "max skew {} per {}, {effect}",
        constraint.max_skew, constraint.topology_key
    )
}

fn tolerated(toleration: &Toleration) -> String {
    let taint = match (toleration.key.as_deref(), toleration.value.as_deref()) {
        (None | Some(""), _) => "every taint".to_string(),
        (Some(key), Some(value)) if !value.is_empty() => match toleration.operator.as_deref() {
            None | Some("" | "Equal") => format!("{key}={value}"),
            Some(operator) => format!("{key} {operator} {value}"),
        },
        (Some(key), _) => key.to_string(),
    };
    match toleration.effect.as_deref().filter(|text| !text.is_empty()) {
        Some(effect) => format!("{taint}:{effect}"),
        None => taint,
    }
}

async fn claims(reads: &mut Reads, pod: &str, spec: &PodSpec) -> Result<Vec<PodClaim>, AppError> {
    let mut names: Vec<String> = spec
        .volumes
        .iter()
        .flatten()
        .filter_map(|volume| match &volume.persistent_volume_claim {
            Some(claim) => Some(claim.claim_name.clone()),
            // The claim of a generic ephemeral volume has a fixed name.
            None => volume
                .ephemeral
                .as_ref()
                .map(|_| format!("{pod}-{}", volume.name)),
        })
        .collect();
    names.sort();
    names.dedup();
    if names.len() > MAX_CLAIMS {
        reads.gap(
            DeliveryGapReason::Truncated,
            format!("Claims: read {MAX_CLAIMS} of {}.", names.len()),
            None,
        );
        names.truncate(MAX_CLAIMS);
    }
    let api = reads.api::<PersistentVolumeClaim>();
    // Each future owns its name and client, which keeps the command's future `Send`.
    let fetches: Vec<_> = names
        .iter()
        .cloned()
        .map(|name| {
            let api = api.clone();
            async move { api.get(&name).await }
        })
        .collect();
    let results = bounded_join_all(fetches, MAX_LIST_CONCURRENCY).await;
    let mut claims = Vec::new();
    for (name, result) in names.iter().zip(results) {
        let mut object = reads.reference("PersistentVolumeClaim", name, None);
        let phase = match result {
            Ok(claim) => {
                object.uid = claim.metadata.uid;
                claim.status.and_then(|status| status.phase)
            }
            Err(error) => {
                let what = format!("PersistentVolumeClaim {name}");
                reads.failed(error, &what, Some(object.clone()))?;
                None
            }
        };
        claims.push(PodClaim { object, phase });
    }
    Ok(claims)
}
