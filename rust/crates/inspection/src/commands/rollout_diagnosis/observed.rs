//! The compact state of each object a read saw. Clients compare it between
//! reads to show what changed while someone investigates.

use super::objects::{Scope, object_ref, revision_number};
use super::pods::{is_active, is_ready, pod_condition};
use crate::commands::helpers::{k8s_creation_timestamp_to_rfc3339, k8s_timestamp_to_datetime};
use crate::models::{RolloutFact, RolloutFactField, RolloutObserved};
use k8s_openapi::api::apps::v1::{Deployment, ReplicaSet};
use k8s_openapi::api::core::v1::{Pod, PodSpec};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::{ObjectMeta, Time};

/// Pods observed per read. The rest are counted.
const MAX_OBSERVED_PODS: usize = 20;

fn fact(field: RolloutFactField, value: String) -> RolloutFact {
    RolloutFact {
        field,
        value,
        recorded_at: None,
    }
}

fn recorded(time: Option<&Time>) -> Option<String> {
    k8s_timestamp_to_datetime(&time?.0).map(|time| time.to_rfc3339())
}

fn observed<K>(scope: &Scope, object: &K, facts: Vec<RolloutFact>) -> RolloutObserved
where
    K: kube::Resource,
    K::DynamicType: Default,
{
    RolloutObserved {
        object: object_ref(scope, object),
        created_at: k8s_creation_timestamp_to_rfc3339(&object.meta().creation_timestamp),
        facts,
    }
}

fn revision(metadata: &ObjectMeta) -> Option<RolloutFact> {
    revision_number(metadata).map(|number| fact(RolloutFactField::Revision, number.to_string()))
}

/// The declared images. A status can name a digest for the same image.
fn images(spec: Option<&PodSpec>) -> Option<RolloutFact> {
    let spec = spec?;
    let init = spec.init_containers.iter().flatten();
    let images: Vec<_> = init
        .chain(&spec.containers)
        .map(|container| {
            let image = container.image.as_deref().unwrap_or("image not reported");
            format!("{}: {image}", container.name)
        })
        .collect();
    (!images.is_empty()).then(|| fact(RolloutFactField::Images, images.join(", ")))
}

/// The UID is part of the value, so a recreated owner reads as a change.
fn owner(metadata: &ObjectMeta) -> RolloutFact {
    let owner = metadata
        .owner_references
        .iter()
        .flatten()
        .find(|owner| owner.controller == Some(true));
    fact(
        RolloutFactField::Owner,
        owner.map_or("none".to_owned(), |owner| {
            format!("{} {} (UID {})", owner.kind, owner.name, owner.uid)
        }),
    )
}

pub(super) fn deployment(scope: &Scope, deployment: &Deployment) -> RolloutObserved {
    let ready = deployment
        .status
        .as_ref()
        .and_then(|status| status.ready_replicas)
        .unwrap_or(0);
    let desired = deployment.spec.replicas.unwrap_or(1);
    let mut facts = vec![fact(
        RolloutFactField::Readiness,
        format!("{ready} of {desired} ready"),
    )];
    facts.extend(revision(&deployment.metadata));
    facts.extend(images(deployment.spec.template.spec.as_ref()));
    observed(scope, deployment, facts)
}

/// Its ready count repeats the Deployment's and the Pods', so it is left out.
pub(super) fn replica_set(scope: &Scope, set: &ReplicaSet) -> RolloutObserved {
    let mut facts = Vec::new();
    facts.extend(revision(&set.metadata));
    let template = set.spec.template.as_ref();
    facts.extend(images(template.and_then(|template| template.spec.as_ref())));
    facts.push(owner(&set.metadata));
    observed(scope, set, facts)
}

pub(super) fn pod(scope: &Scope, pod: &Pod) -> RolloutObserved {
    let ready = pod_condition(pod, "Ready");
    let readiness = if is_ready(pod) {
        "Ready".to_owned()
    } else {
        match ready.and_then(|condition| condition.reason.as_deref()) {
            Some(reason) => format!("Not ready ({reason})"),
            None => "Not ready".to_owned(),
        }
    };
    let mut facts = vec![RolloutFact {
        recorded_at: recorded(ready.and_then(|ready| ready.last_transition_time.as_ref())),
        ..fact(RolloutFactField::Readiness, readiness)
    }];
    let status = pod.status.as_ref();
    let containers: Vec<_> = status
        .into_iter()
        .flat_map(|status| {
            let init = status.init_container_statuses.iter().flatten();
            init.chain(status.container_statuses.iter().flatten())
        })
        .collect();
    // Before the kubelet reports, the count is unknown rather than zero.
    if !containers.is_empty() {
        let restarts: i64 = containers
            .iter()
            .map(|status| i64::from(status.restart_count))
            .sum();
        let last_exit = containers
            .iter()
            .filter_map(|status| status.last_state.as_ref()?.terminated.as_ref())
            .filter_map(|ended| ended.finished_at.as_ref())
            .max_by_key(|time| time.0);
        facts.push(RolloutFact {
            recorded_at: recorded(last_exit),
            ..fact(RolloutFactField::Restarts, restarts.to_string())
        });
    }
    facts.extend(images(pod.spec.as_ref()));
    facts.push(owner(&pod.metadata));
    observed(scope, pod, facts)
}

/// The opened Pod, the first active Pods by name, and how many are left out.
/// The order is fixed, so the same Pods are compared from read to read.
pub(super) fn pods(
    scope: &Scope,
    pods: &[Pod],
    opened: Option<&Pod>,
) -> (Vec<RolloutObserved>, usize) {
    let is_opened =
        |pod: &Pod| opened.is_some_and(|opened| opened.metadata.uid == pod.metadata.uid);
    let mut active: Vec<&Pod> = pods
        .iter()
        .filter(|pod| is_active(pod) && !is_opened(pod))
        .collect();
    active.sort_by_key(|pod| pod.metadata.name.as_deref());
    // The list is newer than the read that opened the Pod, and the failures come from it.
    let current = pods.iter().find(|pod| is_opened(pod)).or(opened);
    let mut seen: Vec<&Pod> = current.into_iter().chain(active).collect();
    let left_out = seen.len().saturating_sub(MAX_OBSERVED_PODS);
    seen.truncate(MAX_OBSERVED_PODS);
    let observed = seen.into_iter().map(|item| pod(scope, item)).collect();
    (observed, left_out)
}
