//! Reads the intended workloads live, with what they were in the snapshot.
use super::controller::Managed;
use crate::commands::delivery::flux::object::title;
use crate::commands::delivery::live::{self, LiveObject};
use crate::commands::delivery::{self, MAX_CONTROLLER_WORKLOADS, evidence};
use crate::models::{
    AppError, DeliveryBasis, DeliveryEvidence, DeliveryGap, DeliveryGapReason, DeliveryObjectRef,
    DeliveryPodRevision, DeliveryRollout, DeliveryTargetRole, DeliveryTraceTarget,
    DeliveryWorkload, RecoveryRequest, RecoveryTarget, RecoveryWorkloadMark,
};
use chrono::DateTime;
use kube::Client;
use kube::core::ObjectMeta;
use kubecove_kube::commands::helpers::{git_ops_claims, k8s_creation_timestamp_to_rfc3339};
use serde_json::Value;

/// Which workloads to read, and what they were before the operation.
pub(super) struct Query<'a> {
    pub(super) client: &'a Client,
    pub(super) cluster: &'a str,
    pub(super) controller: &'a RecoveryTarget,
    pub(super) managed: &'a Managed,
    /// The one to recover. Without it, every managed workload counts.
    pub(super) named: Option<&'a DeliveryObjectRef>,
    /// `None` while the snapshot itself is read.
    pub(super) before: Option<&'a RecoveryRequest>,
}

impl<'a> Query<'a> {
    fn marks(&self) -> &'a [RecoveryWorkloadMark] {
        self.before
            .map_or(&[], |request| &request.snapshot.workloads)
    }
}

pub(super) struct Observed {
    pub(super) workload: DeliveryWorkload,
    pub(super) generation: Option<i64>,
    pub(super) scaled_to_zero: bool,
    /// Whether it was created after the operation was sent, so it cannot have run before.
    pub(super) is_new: bool,
    /// Whether the controller is the only one that set its replicas.
    pub(super) replicas_set: bool,
    pub(super) before: Option<RecoveryWorkloadMark>,
    /// Whether the controller manages it. `None` when neither side says.
    pub(super) managed: Option<bool>,
    /// Why this workload shows nothing about the operation, whether it changed or not.
    pub(super) untouched: Option<&'static str>,
}

#[derive(Default)]
pub(super) struct Observations {
    pub(super) items: Vec<Observed>,
    /// A workload that counts was not read, or not every one is known.
    pub(super) incomplete: bool,
    pub(super) gaps: Vec<DeliveryGap>,
}

pub(super) async fn read(query: &Query<'_>) -> Result<Observations, AppError> {
    let mut found = Observations {
        gaps: query.managed.gaps.clone(),
        ..Observations::default()
    };
    if query.managed.remote {
        found.incomplete = true;
        return Ok(found);
    }
    if let Some(named) = query.named {
        match locate(query, named, &mut found.gaps).await? {
            Some((object, before)) => observe(query, &object, before, &mut found).await?,
            None => found.incomplete = true,
        }
        return Ok(found);
    }
    found.incomplete = !query.managed.complete;
    let listed = &query.managed.workloads;
    for reference in listed.iter().take(MAX_CONTROLLER_WORKLOADS) {
        let before = mark(query.marks(), reference);
        let reference = DeliveryObjectRef {
            uid: before.and_then(|before| before.object.uid.clone()),
            ..reference.clone()
        };
        match live::fetch(query.client, &reference).await? {
            Ok(object) => observe(query, &object, before.cloned(), &mut found).await?,
            Err(gap) => {
                found.gaps.push(gap);
                found.incomplete = true;
            }
        }
    }
    if listed.len() > MAX_CONTROLLER_WORKLOADS {
        found.incomplete = true;
        found.gaps.push(DeliveryGap {
            reason: DeliveryGapReason::Truncated,
            message: format!(
                "Read {MAX_CONTROLLER_WORKLOADS} of {} managed workloads. The rest are unverified.",
                listed.len()
            ),
            object: None,
        });
    }
    Ok(found)
}

pub(super) fn same_object(left: &DeliveryObjectRef, right: &DeliveryObjectRef) -> bool {
    left.kind == right.kind && left.namespace == right.namespace && left.name == right.name
}

fn mark<'a>(
    marks: &'a [RecoveryWorkloadMark],
    object: &DeliveryObjectRef,
) -> Option<&'a RecoveryWorkloadMark> {
    marks.iter().find(|mark| same_object(&mark.object, object))
}

/// The named workload. A Pod or `ReplicaSet` stands for the owner that the snapshot followed it
/// to, because a rollout replaces it.
async fn locate(
    query: &Query<'_>,
    named: &DeliveryObjectRef,
    gaps: &mut Vec<DeliveryGap>,
) -> Result<Option<(LiveObject, Option<RecoveryWorkloadMark>)>, AppError> {
    let before = mark(query.marks(), named).or(match query.marks() {
        [owner] if matches!(named.kind.as_str(), "Pod" | "ReplicaSet") => Some(owner),
        _ => None,
    });
    if let Some(before) = before {
        let reference = DeliveryObjectRef {
            cluster: query.cluster.to_string(),
            ..before.object.clone()
        };
        return Ok(match live::fetch(query.client, &reference).await? {
            Ok(object) => Some((object, Some(before.clone()))),
            Err(gap) => {
                gaps.push(gap);
                None
            }
        });
    }
    let target = DeliveryTraceTarget {
        role: DeliveryTargetRole::Workload,
        api_version: named.api_version.clone(),
        kind: named.kind.clone(),
        namespace: named.namespace.clone(),
        name: named.name.clone(),
        uid: named.uid.clone(),
    };
    if delivery::validate_target(query.cluster, &target).is_err() {
        gaps.push(DeliveryGap {
            reason: DeliveryGapReason::Unavailable,
            message: format!("{} is not a workload KubeCove can observe.", title(named)),
            object: Some(named.clone()),
        });
        return Ok(None);
    }
    let mut trace = delivery::unread(query.cluster, &target);
    let owned = live::resolve(query.client, &mut trace).await?;
    gaps.append(&mut trace.gaps);
    Ok(owned
        .and_then(|owned| owned.workload)
        .map(|object| (object, None)))
}

async fn observe(
    query: &Query<'_>,
    object: &LiveObject,
    before: Option<RecoveryWorkloadMark>,
    found: &mut Observations,
) -> Result<(), AppError> {
    let known = found.gaps.len();
    let workload = live::observe(query.client, query.cluster, object, &mut found.gaps).await?;
    if workload.pods_truncated && found.gaps.len() == known {
        found.gaps.push(DeliveryGap {
            reason: DeliveryGapReason::Truncated,
            message: format!("Not every Pod of {} was read.", title(&workload.object)),
            object: Some(workload.object.clone()),
        });
    }
    let listed = query
        .managed
        .workloads
        .iter()
        .any(|managed| same_object(managed, &workload.object));
    found.items.push(Observed {
        generation: object.metadata.generation,
        scaled_to_zero: wants_none(object),
        is_new: query
            .before
            .is_some_and(|request| created_after(object, &request.submitted_at)),
        replicas_set: sets_replicas(&object.metadata, &query.controller.kind),
        before,
        managed: if listed || claims(object, query.controller) {
            Some(true)
        } else {
            query.managed.complete.then_some(false)
        },
        untouched: None,
        workload,
    });
    Ok(())
}

fn wants_none(object: &LiveObject) -> bool {
    let count = |field| object.data.pointer(field).and_then(Value::as_i64);
    match object.reference.kind.as_str() {
        "Pod" => false,
        // Its controller counts the nodes, and a new one says zero until it did.
        "DaemonSet" => {
            count("/status/observedGeneration") >= object.metadata.generation
                && count("/status/desiredNumberScheduled") == Some(0)
        }
        _ => count("/spec/replicas") == Some(0),
    }
}

/// Allows no difference between the clocks, because an older workload can have run all along.
fn created_after(object: &LiveObject, since: &str) -> bool {
    k8s_creation_timestamp_to_rfc3339(&object.metadata.creation_timestamp)
        .and_then(|created| DateTime::parse_from_rfc3339(&created).ok())
        .zip(DateTime::parse_from_rfc3339(since).ok())
        .is_some_and(|(created, since)| created > since)
}

/// Whether the replicas belong to the controller alone. An autoscaler, `kubectl` or an unknown owner
/// can have started the Pods instead.
fn sets_replicas(metadata: &ObjectMeta, controller: &str) -> bool {
    let manager = match controller {
        // Its application controller syncs and its server runs resource actions.
        "Application" => "argocd-",
        "HelmRelease" => "helm-controller",
        _ => "kustomize-controller",
    };
    let mut owners = metadata
        .managed_fields
        .iter()
        .flatten()
        .filter(|entry| {
            entry
                .fields_v1
                .as_ref()
                .is_some_and(|fields| fields.0.pointer("/f:spec/f:replicas").is_some())
        })
        .peekable();
    owners.peek().is_some()
        && owners.all(|entry| {
            entry.subresource.as_deref().is_none_or(str::is_empty)
                && entry
                    .manager
                    .as_deref()
                    .is_some_and(|name| name.starts_with(manager))
        })
}

/// Whether the workload's own metadata names the controller. An older `HelmRelease` reports no
/// inventory, but Flux labels what it installs.
fn claims(object: &LiveObject, controller: &RecoveryTarget) -> bool {
    let group = object
        .reference
        .api_version
        .as_deref()
        .and_then(|version| version.split_once('/'))
        .map_or("", |(group, _)| group);
    git_ops_claims(&object.metadata, group, &object.reference.kind)
        .claims
        .iter()
        .any(|claim| {
            claim.kind == controller.kind
                && claim.name == controller.name
                && claim.namespace.as_deref() == Some(controller.namespace.as_str())
        })
}

impl Observed {
    pub(super) fn mark(&self) -> RecoveryWorkloadMark {
        RecoveryWorkloadMark {
            object: self.workload.object.clone(),
            generation: self.generation,
            template_images: self.workload.template_images.clone(),
            pod_uids: self
                .workload
                .pods
                .iter()
                .filter_map(|pod| pod.object.uid.clone())
                .collect(),
            // The rollout of none is always complete, and a workload without Pods did not run.
            rollout: (!self.scaled_to_zero).then_some(self.workload.rollout),
        }
    }

    /// Whether the spec changed since `before`.
    pub(super) fn respecified(&self, before: &RecoveryWorkloadMark) -> bool {
        self.generation != before.generation
            || self.workload.template_images != before.template_images
    }

    /// Whether the Pod template changed since `before`: it has other images, or the current one has
    /// none of the Pods from then. Scaling changes the spec and keeps the Pods.
    pub(super) fn retemplated(&self, before: &RecoveryWorkloadMark) -> bool {
        let kept = self.workload.pods.iter().any(|pod| {
            pod.revision != Some(DeliveryPodRevision::Previous)
                && pod
                    .object
                    .uid
                    .as_ref()
                    .is_none_or(|uid| before.pod_uids.contains(uid))
        });
        self.workload.template_images != before.template_images
            || !before.pod_uids.is_empty() && !kept
    }

    /// Whether the spec or the set of Pods changed since `before`. No recorded Pods can also mean
    /// that they could not be read, so that alone shows no change.
    pub(super) fn changed(&self, before: &RecoveryWorkloadMark) -> bool {
        let pods = &self.workload.pods;
        self.respecified(before)
            || !before.pod_uids.is_empty()
                && (pods.len() != before.pod_uids.len()
                    || pods.iter().any(|pod| {
                        pod.object
                            .uid
                            .as_ref()
                            .is_none_or(|uid| !before.pod_uids.contains(uid))
                    }))
    }

    /// Why the Pods of a workload that was at zero in `before` are no result of the operation.
    pub(super) fn started_elsewhere(&self, before: &RecoveryWorkloadMark) -> Option<&'static str> {
        if before.rollout.is_some() {
            None
        } else if !self.respecified(before) {
            Some("its spec did not change")
        } else {
            (!self.replicas_set).then_some("nothing shows that this operation set its replicas")
        }
    }

    /// Whether it is a Pod that did its work, which is never ready again.
    pub(super) fn finished(&self) -> bool {
        self.workload.object.kind == "Pod"
            && self.workload.rollout == DeliveryRollout::Complete
            && self.workload.pods.iter().all(|pod| !pod.ready)
    }

    /// Why the rollout failed, with the field that says so.
    pub(super) fn failure(&self) -> (String, DeliveryEvidence) {
        let object = &self.workload.object;
        if let Some((pod, container)) = live::failing_container(&self.workload.pods) {
            let kind = if container.init {
                "init container"
            } else {
                "container"
            };
            return (
                format!(
                    "{kind} {} in Pod {} reports {}",
                    container.name,
                    pod.object.name,
                    container.reason.as_deref().unwrap_or("an error")
                ),
                evidence(
                    DeliveryBasis::LiveObservation,
                    &pod.object,
                    &format!("{}.state", container.status_field()),
                ),
            );
        }
        let (reason, field) = if object.kind == "Pod" {
            ("it ended in phase Failed", "status.phase")
        } else {
            (
                "it exceeded its progress deadline",
                "status.conditions[Progressing]",
            )
        };
        (
            reason.to_string(),
            evidence(DeliveryBasis::LiveObservation, object, field),
        )
    }
}
