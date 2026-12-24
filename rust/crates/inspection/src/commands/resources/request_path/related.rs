//! Where to continue from the findings of a Service: its exact Pods, the rollout that
//! created them and the time since then. What was not read is a gap, never a guess.

use super::super::topology_network::selector_matches;
use super::evaluate::{Evidence, Listing, count, object, pod_object, selector};
use super::pod_state::{is_finished, is_ready};
use super::unreadable_reason;
use crate::commands::helpers::k8s_timestamp_to_datetime;
use crate::models::{LogTimeRange, PathChange, PathFinding, PathObject, PathRelated};
use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use k8s_openapi::api::apps::v1::ReplicaSet;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::OwnerReference;
use kube::{Api, Client, core::ObjectMeta};

const MAX_RELATED_PODS: usize = 5;
/// The events that lead to a change come before the `ReplicaSet` it creates.
const LEAD: TimeDelta = TimeDelta::minutes(5);
const REVISION: &str = "deployment.kubernetes.io/revision";

/// Reads at most the `ReplicaSet` of one Pod.
pub(super) async fn related(
    client: &Client,
    evidence: &Evidence<'_>,
    findings: &[PathFinding],
) -> Option<PathRelated> {
    if findings.is_empty() {
        return None;
    }
    let mut pods = candidates(evidence, findings);
    let omitted = pods.len().saturating_sub(MAX_RELATED_PODS);
    pods.truncate(MAX_RELATED_PODS);
    let (first, metadata) = pods.first()?;

    let mut gaps = Vec::new();
    if matches!(
        evidence.pods,
        Listing::Read {
            truncated: true,
            ..
        }
    ) {
        gaps.push("Only the first page of matching Pods was read. More exist.".to_owned());
    }
    let origin = origin(client, evidence.namespace, &first.name, metadata).await;
    gaps.extend(origin.gap);
    let owner = |pod: &ObjectMeta| controller(pod).map(|owner| owner.uid.clone());
    if origin.created.is_some() && pods.iter().any(|(_, pod)| owner(pod) != owner(metadata)) {
        gaps.push(format!(
            "The rollout change is the one behind Pod {}. Other listed Pods come from another one.",
            first.name
        ));
    }
    let start = if let Some(created) = origin.created {
        Some(created - LEAD)
    } else {
        let oldest = pods.iter().filter_map(|(_, pod)| created(pod)).min();
        if oldest.is_some() {
            gaps.push(format!(
                "The time starts when the oldest of {} was created.",
                count(pods.len(), "listed Pod")
            ));
        }
        oldest
    };
    let end = Utc::now();
    let window = start
        .filter(|start| *start < end)
        .map(|start| LogTimeRange {
            start: rfc3339(start),
            end: rfc3339(end),
        });
    if window.is_none() {
        gaps.push("No start time is known, so Events and logs open without a range.".to_owned());
    }
    Some(PathRelated {
        pods: pods.into_iter().map(|(object, _)| object).collect(),
        omitted,
        change: origin.change,
        window,
        gaps,
    })
}

/// The matched Pods, with those that a finding names first. For a selector that matches
/// none, the closest Pod.
fn candidates<'e>(
    evidence: &'e Evidence<'_>,
    findings: &[PathFinding],
) -> Vec<(PathObject, &'e ObjectMeta)> {
    if let Some(nearest) = &evidence.nearest {
        return vec![(nearest.pod.clone(), &nearest.metadata)];
    }
    let Listing::Read { items, .. } = &evidence.pods else {
        return Vec::new();
    };
    let selector = selector(evidence.service);
    let mut pods: Vec<_> = items
        .iter()
        .filter(|pod| {
            let labels = pod.metadata.labels.as_ref();
            labels.is_some_and(|labels| selector_matches(selector, labels))
        })
        .collect();
    pods.sort_by_key(|pod| {
        let named = pod.metadata.uid.is_some()
            && findings
                .iter()
                .filter_map(|finding| finding.next.as_ref())
                .any(|next| next.kind == "Pod" && next.uid == pod.metadata.uid);
        (!named, is_ready(pod), is_finished(pod))
    });
    pods.into_iter()
        .map(|pod| (pod_object(evidence.namespace, pod), &pod.metadata))
        .collect()
}

/// What created a Pod. `created` dates its revision and is unknown for a `StatefulSet`.
#[derive(Default)]
struct Origin {
    change: Option<PathChange>,
    created: Option<DateTime<Utc>>,
    gap: Option<String>,
}

impl Origin {
    fn gap(text: String) -> Self {
        Self {
            gap: Some(text),
            ..Self::default()
        }
    }
}

async fn origin(client: &Client, namespace: &str, pod: &str, metadata: &ObjectMeta) -> Origin {
    let Some(owner) = controller(metadata) else {
        return Origin::gap(format!(
            "Pod {pod} has no controller, so there is no rollout change to open."
        ));
    };
    match (owner.api_version.as_str(), owner.kind.as_str()) {
        ("apps/v1", "ReplicaSet") => from_replica_set(client, namespace, pod, owner).await,
        ("apps/v1", "StatefulSet") => Origin {
            change: Some(PathChange {
                workload: owner_object(namespace, owner),
                revision: None,
                created_at: None,
            }),
            created: None,
            gap: Some("The time of the StatefulSet change was not read.".to_owned()),
        },
        (_, kind) => Origin::gap(format!(
            "Pod {pod} belongs to {kind} {}. KubeCove lists no rollout changes for it.",
            owner.name
        )),
    }
}

async fn from_replica_set(
    client: &Client,
    namespace: &str,
    pod: &str,
    owner: &OwnerReference,
) -> Origin {
    let name = &owner.name;
    let api: Api<ReplicaSet> = Api::namespaced(client.clone(), namespace);
    let set = match api.get_opt(name).await {
        // A new ReplicaSet can take the name, so its time says nothing about this Pod.
        Ok(Some(set)) if set.metadata.uid.as_ref() == Some(&owner.uid) => set.metadata,
        Ok(_) => {
            return Origin::gap(format!(
                "ReplicaSet {name}, which created Pod {pod}, no longer exists. The rollout change is unknown."
            ));
        }
        Err(error) => {
            return Origin::gap(format!(
                "ReplicaSet {name} could not be read: {}. The rollout change is unknown.",
                unreadable_reason(&error)
            ));
        }
    };
    let deployment = controller(&set)
        .filter(|owner| owner.api_version == "apps/v1" && owner.kind == "Deployment");
    let created = created(&set);
    let Some(deployment) = deployment else {
        return Origin {
            created,
            ..Origin::gap(format!(
                "No Deployment owns ReplicaSet {name}, so there is no rollout change to open."
            ))
        };
    };
    let annotations = set.annotations.as_ref();
    Origin {
        change: Some(PathChange {
            workload: owner_object(namespace, deployment),
            revision: annotations.and_then(|values| values.get(REVISION).cloned()),
            created_at: created.map(rfc3339),
        }),
        created,
        gap: None,
    }
}

fn controller(metadata: &ObjectMeta) -> Option<&OwnerReference> {
    let mut owners = metadata.owner_references.iter().flatten();
    owners.find(|owner| owner.controller == Some(true))
}

fn owner_object(namespace: &str, owner: &OwnerReference) -> PathObject {
    let metadata = ObjectMeta {
        name: Some(owner.name.clone()),
        uid: Some(owner.uid.clone()),
        ..ObjectMeta::default()
    };
    object(&owner.api_version, &owner.kind, namespace, &metadata)
}

fn created(metadata: &ObjectMeta) -> Option<DateTime<Utc>> {
    let time = metadata.creation_timestamp.as_ref()?;
    k8s_timestamp_to_datetime(&time.0)
}

fn rfc3339(time: DateTime<Utc>) -> String {
    time.to_rfc3339_opts(SecondsFormat::Millis, true)
}
