//! Live observations of a workload: its owner chain by UID, its Pods and its rollout.
use super::{evidence, identity, read_gap, replaced_gap};
use crate::models::{
    AppError, DeliveryBasis, DeliveryClaim, DeliveryClaimConfirmation, DeliveryContainer,
    DeliveryGap, DeliveryGapReason, DeliveryIdentity, DeliveryObjectRef, DeliveryPod,
    DeliveryPodRevision, DeliveryProvider, DeliveryRollout, DeliveryTrace, DeliveryWorkload,
};
use kube::api::{Api, ApiResource, DynamicObject};
use kube::{Client, Resource, core::ObjectMeta};
use kubecove_kube::commands::helpers::{
    extract_owner_ref_summary, git_ops_claims, list_params, validate_path_segment,
};
use serde_json::Value;

/// Pods or `ReplicaSets` read for one workload.
const MAX_LISTED: u32 = 200;

/// Pod, `ReplicaSet` and Deployment are the longest chain that Kubernetes itself makes.
const MAX_OWNERS: usize = 5;

/// Container states that stop a rollout until someone acts.
pub(super) const FAILING_REASONS: &[&str] = &[
    "CrashLoopBackOff",
    "CreateContainerConfigError",
    "CreateContainerError",
    "ErrImagePull",
    "ImageInspectError",
    "ImagePullBackOff",
    "InvalidImageName",
    "RunContainerError",
];

fn api_resource(kind: &str) -> Option<ApiResource> {
    use k8s_openapi::api::{apps::v1 as apps, core::v1 as core};
    Some(match kind {
        "Pod" => ApiResource::erase::<core::Pod>(&()),
        "ReplicaSet" => ApiResource::erase::<apps::ReplicaSet>(&()),
        "Deployment" => ApiResource::erase::<apps::Deployment>(&()),
        "StatefulSet" => ApiResource::erase::<apps::StatefulSet>(&()),
        "DaemonSet" => ApiResource::erase::<apps::DaemonSet>(&()),
        _ => return None,
    })
}

pub(in crate::commands) fn is_workload(kind: &str) -> bool {
    api_resource(kind).is_some()
}

pub(in crate::commands) struct LiveObject {
    kind: &'static str,
    pub(in crate::commands) reference: DeliveryObjectRef,
    pub(in crate::commands) metadata: ObjectMeta,
    pub(in crate::commands) data: Value,
}

/// The top of a workload's owner chain and the `GitOps` claims it carries.
pub(in crate::commands) struct Owned {
    pub(in crate::commands) workload: Option<LiveObject>,
    pub(in crate::commands) claims: Vec<DeliveryClaim>,
}

fn live_object(cluster: &str, resource: &ApiResource, object: DynamicObject) -> LiveObject {
    let kind = [
        "Pod",
        "ReplicaSet",
        "Deployment",
        "StatefulSet",
        "DaemonSet",
    ]
    .into_iter()
    .find(|kind| *kind == resource.kind)
    .unwrap_or("Pod");
    LiveObject {
        kind,
        reference: DeliveryObjectRef {
            cluster: cluster.to_string(),
            api_version: Some(resource.api_version.clone()),
            kind: resource.kind.clone(),
            namespace: object.metadata.namespace.clone(),
            name: object.metadata.name.clone().unwrap_or_default(),
            uid: object.metadata.uid.clone(),
        },
        metadata: object.metadata,
        data: object.data,
    }
}

/// Reads one workload object by reference. The inner error is a gap in the evidence.
pub(in crate::commands) async fn fetch(
    client: &Client,
    reference: &DeliveryObjectRef,
) -> Result<Result<LiveObject, DeliveryGap>, AppError> {
    let (Some(resource), Some(namespace)) = (
        api_resource(&reference.kind),
        reference.namespace.as_deref(),
    ) else {
        return Ok(Err(DeliveryGap {
            reason: DeliveryGapReason::Unavailable,
            message: format!(
                "{} {} is not a traced workload.",
                reference.kind, reference.name
            ),
            object: Some(reference.clone()),
        }));
    };
    // A controller's status can name anything, and a name such as `api?x=1` would read another object.
    if validate_path_segment(namespace, "Namespace")
        .and_then(|()| validate_path_segment(&reference.name, "Name"))
        .is_err()
    {
        return Ok(Err(DeliveryGap {
            reason: DeliveryGapReason::Unavailable,
            message: format!(
                "A reported {} has a name that is not valid.",
                reference.kind
            ),
            object: None,
        }));
    }
    let api = Api::<DynamicObject>::namespaced_with(client.clone(), namespace, &resource);
    match api.get(&reference.name).await {
        Ok(object) => {
            let live = live_object(&reference.cluster, &resource, object);
            if identity(reference.uid.as_deref(), live.reference.uid.as_deref())
                == DeliveryIdentity::Replaced
            {
                return Ok(Err(replaced_gap(&live.reference)));
            }
            Ok(Ok(live))
        }
        Err(error) => Ok(Err(read_gap(error.into(), reference.clone())?)),
    }
}

/// Follows controller owner references by UID from the trace target to the object no other
/// workload controls. Returns `None` when the target itself could not be established.
pub(in crate::commands) async fn resolve(
    client: &Client,
    trace: &mut DeliveryTrace,
) -> Result<Option<Owned>, AppError> {
    let expected = trace.target.uid.clone();
    let mut unchecked = trace.target.clone();
    unchecked.uid = None;
    let mut current = match fetch(client, &unchecked).await? {
        Ok(object) => object,
        Err(gap) => {
            trace.identity = match gap.reason {
                DeliveryGapReason::Missing => DeliveryIdentity::Missing,
                _ => DeliveryIdentity::Unreadable,
            };
            trace.gaps.push(gap);
            return Ok(None);
        }
    };
    trace.identity = identity(expected.as_deref(), current.reference.uid.as_deref());
    if trace.identity == DeliveryIdentity::Replaced {
        trace.gaps.push(replaced_gap(&current.reference));
        return Ok(None);
    }
    trace.target = current.reference.clone();

    while let Some(owner) = extract_owner_ref_summary(&current.metadata) {
        let reference = DeliveryObjectRef {
            cluster: trace.cluster.clone(),
            api_version: Some(owner.api_version),
            kind: owner.kind,
            namespace: current.reference.namespace.clone(),
            name: owner.name,
            uid: Some(owner.uid),
        };
        let looped = trace
            .owner_chain
            .iter()
            .chain([&trace.target])
            .any(|seen| seen.uid == reference.uid);
        trace.owner_chain.push(reference.clone());
        let supported = api_resource(&reference.kind)
            .is_some_and(|resource| Some(&resource.api_version) == reference.api_version.as_ref());
        let next = if looped || trace.owner_chain.len() > MAX_OWNERS {
            Err(DeliveryGap {
                reason: DeliveryGapReason::Truncated,
                message: format!(
                    "The owner references of {} {} form a loop or go deeper than {MAX_OWNERS} owners. The rest were not followed.",
                    trace.target.kind, trace.target.name
                ),
                object: Some(reference),
            })
        } else if supported {
            fetch(client, &reference).await?
        } else {
            Err(DeliveryGap {
                reason: DeliveryGapReason::Unavailable,
                message: format!(
                    "{} {} controls this workload. KubeCove does not trace that kind.",
                    reference.kind, reference.name
                ),
                object: Some(reference),
            })
        };
        match next {
            Ok(object) => current = object,
            Err(gap) => {
                // The claims sit on the owner that could not be read, so stop here.
                trace.gaps.push(gap);
                return Ok(Some(Owned {
                    claims: claims(&current, trace),
                    workload: Some(current),
                }));
            }
        }
    }
    Ok(Some(Owned {
        claims: claims(&current, trace),
        workload: Some(current),
    }))
}

fn claims(object: &LiveObject, trace: &mut DeliveryTrace) -> Vec<DeliveryClaim> {
    let group = object
        .reference
        .api_version
        .as_deref()
        .and_then(|version| version.split_once('/'))
        .map_or("", |(group, _)| group);
    let found = git_ops_claims(&object.metadata, group, object.kind);
    if found.foreign_tracking_id.is_some() {
        trace.gaps.push(DeliveryGap {
            reason: DeliveryGapReason::NotReported,
            message: "The Argo CD tracking annotation names another object, so it does not show who manages this one.".into(),
            object: Some(object.reference.clone()),
        });
    }
    found
        .claims
        .into_iter()
        .map(|claim| DeliveryClaim {
            provider: match claim.provider {
                "argo" => DeliveryProvider::Argo,
                _ => DeliveryProvider::Flux,
            },
            kind: claim.kind.to_string(),
            evidence: evidence(DeliveryBasis::Declared, &object.reference, &claim.field()),
            name: claim.name,
            namespace: claim.namespace,
            confirmation: DeliveryClaimConfirmation::Unknown,
        })
        .collect()
}

/// Observes the workload's Pods, matched by owner UID, and how far its rollout got.
pub(in crate::commands) async fn observe(
    client: &Client,
    cluster: &str,
    workload: &LiveObject,
    gaps: &mut Vec<DeliveryGap>,
) -> Result<DeliveryWorkload, AppError> {
    let mut truncated = false;
    let mut held_back = false;
    let pods = if workload.kind == "Pod" {
        vec![DeliveryPod {
            revision: Some(DeliveryPodRevision::Current),
            ..pod(cluster, &workload.reference, &workload.data)
        }]
    } else {
        match controlled_pods(client, cluster, workload, &mut truncated, &mut held_back).await? {
            Ok(pods) => pods,
            Err(gap) => {
                gaps.push(gap);
                truncated = true;
                Vec::new()
            }
        }
    };
    let template_images = images(if workload.kind == "Pod" {
        workload.data.pointer("/spec")
    } else {
        workload.data.pointer("/spec/template/spec")
    });
    Ok(DeliveryWorkload {
        object: workload.reference.clone(),
        rollout: rollout(workload, &pods, held_back),
        template_images,
        pods,
        pods_truncated: truncated,
    })
}

async fn controlled_pods(
    client: &Client,
    cluster: &str,
    workload: &LiveObject,
    truncated: &mut bool,
    held_back: &mut bool,
) -> Result<Result<Vec<DeliveryPod>, DeliveryGap>, AppError> {
    let Some(uid) = workload.reference.uid.clone() else {
        return Ok(Ok(Vec::new()));
    };
    let mut current_set = None;
    let owners = if workload.kind == "Deployment" {
        match controlled(client, cluster, workload, "ReplicaSet", &[uid], truncated).await? {
            Ok(sets) => {
                let named = current_replica_set(workload, &sets, *truncated);
                *held_back = named.is_some_and(|set| is_held_back(workload, set));
                current_set = named.and_then(|set| set.reference.uid.clone());
                sets.into_iter()
                    .filter_map(|set| set.reference.uid)
                    .collect()
            }
            Err(gap) => return Ok(Err(gap)),
        }
    } else {
        vec![uid]
    };
    Ok(
        controlled(client, cluster, workload, "Pod", &owners, truncated)
            .await?
            .map(|pods| {
                pods.iter()
                    // A finished or evicted Pod no longer runs anything.
                    .filter(|object| {
                        !matches!(
                            object.data.pointer("/status/phase").and_then(Value::as_str),
                            Some("Succeeded" | "Failed")
                        )
                    })
                    .map(|object| {
                        let revision = pod_revision(workload, object, current_set.as_deref());
                        let found = DeliveryPod {
                            revision: revision.map(|revision| {
                                if *held_back {
                                    DeliveryPodRevision::Previous
                                } else {
                                    revision
                                }
                            }),
                            ..pod(cluster, &object.reference, &object.data)
                        };
                        (object.metadata.deletion_timestamp.is_some(), found)
                    })
                    // On a lost node a deleted Pod stays until the node returns.
                    .filter(|(deleted, pod)| !deleted || pod.ready)
                    .map(|(_, pod)| pod)
                    .collect()
            }),
    )
}

/// The `ReplicaSet` for the Deployment's current template, unless the Deployment is held back.
/// The Deployment controller numbers both with the same revision.
fn current_replica_set<'a>(
    deployment: &LiveObject,
    sets: &'a [LiveObject],
    truncated: bool,
) -> Option<&'a LiveObject> {
    let revision = |object: &LiveObject| {
        object
            .metadata
            .annotations
            .as_ref()?
            .get("deployment.kubernetes.io/revision")
            .cloned()
    };
    let wanted = revision(deployment);
    match sets {
        // The only ReplicaSet is the current one unless its number says otherwise.
        [only] if !truncated && (wanted.is_none() || revision(only).is_none()) => Some(only),
        _ => sets
            .iter()
            .find(|set| wanted.is_some() && revision(set) == wanted),
    }
}

/// Whether the Deployment was paused before its latest template got a `ReplicaSet`. The
/// controller then leaves the revision on `set`, which has the template from before.
fn is_held_back(deployment: &LiveObject, set: &LiveObject) -> bool {
    let template = |object: &LiveObject| {
        let mut template = object.data.pointer("/spec/template")?.clone();
        // The controller adds this label to the template of each `ReplicaSet`.
        if let Some(labels) = template
            .pointer_mut("/metadata/labels")
            .and_then(Value::as_object_mut)
        {
            labels.remove("pod-template-hash");
        }
        Some(template)
    };
    deployment.data.pointer("/spec/paused") == Some(&Value::Bool(true))
        && template(set).is_some_and(|before| Some(before) != template(deployment))
}

/// Whether `pod` runs the workload's current template. `None` when Kubernetes does not say.
fn pod_revision(
    workload: &LiveObject,
    pod: &LiveObject,
    current_set: Option<&str>,
) -> Option<DeliveryPodRevision> {
    let label = |key: &str| Some(pod.metadata.labels.as_ref()?.get(key)?.as_str());
    let observed = workload
        .data
        .pointer("/status/observedGeneration")
        .and_then(Value::as_i64);
    if observed < workload.metadata.generation && observed.is_some() {
        // The controller has not numbered the new template yet, so its numbers are the old ones.
        return None;
    }
    let current = match workload.kind {
        "Deployment" => {
            let current = current_set?;
            pod.metadata
                .owner_references
                .iter()
                .flatten()
                .any(|owner| owner.controller == Some(true) && owner.uid == current)
        }
        "StatefulSet" => {
            let revision = workload.data.pointer("/status/updateRevision")?.as_str()?;
            label("controller-revision-hash")? == revision
        }
        // Its status names no revision, but its controller numbers the template on both.
        "DaemonSet" => {
            let generation = workload
                .metadata
                .annotations
                .as_ref()?
                .get("deprecated.daemonset.template.generation")?;
            label("pod-template-generation")? == generation
        }
        _ if keeps_template(workload) => true,
        _ => return None,
    };
    Some(if current {
        DeliveryPodRevision::Current
    } else {
        DeliveryPodRevision::Previous
    })
}

/// Whether every Pod of a `ReplicaSet` has its current template. A `ReplicaSet` does not replace
/// the Pods of an earlier template and does not number templates, so only one that was never
/// edited shows that. A Deployment or an Argo Rollout makes a new one for each template. Another
/// controller may edit the one it has.
fn keeps_template(set: &LiveObject) -> bool {
    set.metadata.generation == Some(1)
        || extract_owner_ref_summary(&set.metadata).is_some_and(|owner| {
            let group = owner.api_version.split('/').next();
            matches!(
                (group, owner.kind.as_str()),
                (Some("apps"), "Deployment") | (Some("argoproj.io"), "Rollout")
            )
        })
}

async fn controlled(
    client: &Client,
    cluster: &str,
    workload: &LiveObject,
    kind: &str,
    owners: &[String],
    truncated: &mut bool,
) -> Result<Result<Vec<LiveObject>, DeliveryGap>, AppError> {
    let unread = |reason, message| DeliveryGap {
        reason,
        message,
        object: Some(workload.reference.clone()),
    };
    let (Some(resource), Some(namespace)) =
        (api_resource(kind), workload.reference.namespace.as_deref())
    else {
        return Ok(Ok(Vec::new()));
    };
    let Some(selector) = label_selector(workload.data.pointer("/spec/selector")) else {
        return Ok(Err(unread(
            DeliveryGapReason::NotReported,
            format!(
                "{} {} has no selector to find its {kind}s by.",
                workload.kind, workload.reference.name
            ),
        )));
    };
    let api = Api::<DynamicObject>::namespaced_with(client.clone(), namespace, &resource);
    let params = list_params().labels(&selector).limit(MAX_LISTED);
    let list = match api.list(&params).await {
        Ok(list) => list,
        Err(error) => {
            let mut gap = read_gap(error.into(), workload.reference.clone())?;
            gap.message = match gap.reason {
                DeliveryGapReason::Denied => {
                    format!(
                        "You have no permission to list {kind}s in {namespace}. What runs is unverified."
                    )
                }
                _ => format!("{kind}s in {namespace} could not be read. What runs is unverified."),
            };
            return Ok(Err(gap));
        }
    };
    *truncated |= list
        .metadata
        .continue_
        .as_deref()
        .is_some_and(|token| !token.is_empty());
    Ok(Ok(list
        .items
        .into_iter()
        .filter(|object| {
            object
                .meta()
                .owner_references
                .iter()
                .flatten()
                .any(|owner| owner.controller == Some(true) && owners.contains(&owner.uid))
        })
        .map(|object| live_object(cluster, &resource, object))
        .collect()))
}

fn label_selector(selector: Option<&Value>) -> Option<String> {
    let selector = selector?;
    let mut parts: Vec<String> = selector
        .get("matchLabels")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(key, value)| Some(format!("{key}={}", value.as_str()?)))
        .collect();
    for expression in selector
        .get("matchExpressions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let key = expression.get("key")?.as_str()?;
        let values = expression
            .get("values")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(",");
        parts.push(match expression.get("operator")?.as_str()? {
            "In" => format!("{key} in ({values})"),
            "NotIn" => format!("{key} notin ({values})"),
            "Exists" => key.to_string(),
            "DoesNotExist" => format!("!{key}"),
            _ => return None,
        });
    }
    (!parts.is_empty()).then(|| parts.join(","))
}

fn images(pod_spec: Option<&Value>) -> Vec<String> {
    pod_spec
        .and_then(|spec| spec.get("containers"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|container| container.get("image")?.as_str())
        .map(str::to_string)
        .collect()
}

fn pod(cluster: &str, reference: &DeliveryObjectRef, data: &Value) -> DeliveryPod {
    let statuses = |field: &str| {
        data.pointer(&format!("/status/{field}"))
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice)
    };
    let mut containers: Vec<_> = data
        .pointer("/spec/containers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|spec| container(spec, statuses("containerStatuses"), false))
        .collect();
    // An init container matters here only while it stops the Pod.
    containers.extend(
        data.pointer("/spec/initContainers")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|spec| container(spec, statuses("initContainerStatuses"), true))
            .filter(|container| {
                container
                    .reason
                    .as_deref()
                    .is_some_and(|reason| FAILING_REASONS.contains(&reason))
            }),
    );
    let ready = data
        .pointer("/status/conditions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .any(|condition| condition["type"] == "Ready" && condition["status"] == "True");
    DeliveryPod {
        object: DeliveryObjectRef {
            cluster: cluster.to_string(),
            ..reference.clone()
        },
        ready,
        revision: None,
        containers,
    }
}

fn container(spec: &Value, statuses: &[Value], init: bool) -> DeliveryContainer {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
    let status = statuses
        .iter()
        .find(|status| status["name"] == spec["name"]);
    let field = |pointer: &str| {
        status
            .and_then(|status| status.pointer(pointer))
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    DeliveryContainer {
        name: text(&spec["name"]),
        init,
        image: text(&spec["image"]),
        reported_image: field("/image"),
        image_id: field("/imageID"),
        ready: status.is_some_and(|status| status["ready"] == true),
        reason: field("/state/waiting/reason").or_else(|| field("/state/terminated/reason")),
    }
}

/// A container that cannot start, with its Pod, among the Pods of the current template. One left
/// from an earlier template says nothing about this rollout.
pub(in crate::commands) fn failing_container(
    pods: &[DeliveryPod],
) -> Option<(&DeliveryPod, &DeliveryContainer)> {
    failing(pods, Some(DeliveryPodRevision::Current))
}

fn failing(
    pods: &[DeliveryPod],
    revision: Option<DeliveryPodRevision>,
) -> Option<(&DeliveryPod, &DeliveryContainer)> {
    pods.iter()
        .filter(|pod| pod.revision == revision)
        .flat_map(|pod| pod.containers.iter().map(move |container| (pod, container)))
        .find(|(_, container)| {
            container
                .reason
                .as_deref()
                .is_some_and(|reason| FAILING_REASONS.contains(&reason))
        })
}

fn rollout(workload: &LiveObject, pods: &[DeliveryPod], held_back: bool) -> DeliveryRollout {
    let count = |pointer: &str| workload.data.pointer(pointer).and_then(Value::as_i64);
    let observed = |pointer: &str| count(pointer).unwrap_or(0);
    if workload.kind == "Pod" {
        // A Pod in a terminal phase is never ready again, whether or not it did its work.
        match workload
            .data
            .pointer("/status/phase")
            .and_then(Value::as_str)
        {
            Some("Failed") => return DeliveryRollout::Failed,
            Some("Succeeded") => return DeliveryRollout::Complete,
            _ => {}
        }
    }
    let complete = match workload.kind {
        "Pod" => pods.first().is_some_and(|pod| pod.ready),
        _ if workload.data.get("status").is_none() => return DeliveryRollout::Unknown,
        "DaemonSet" => {
            let desired = observed("/status/desiredNumberScheduled");
            observed("/status/updatedNumberScheduled") >= desired
                && observed("/status/numberAvailable") >= desired
        }
        "ReplicaSet" => observed("/status/readyReplicas") >= count("/spec/replicas").unwrap_or(1),
        "StatefulSet" => {
            let desired = count("/spec/replicas").unwrap_or(1);
            let revision = |field| workload.data.pointer(field).and_then(Value::as_str);
            // Kubernetes advances `currentRevision` only while it rolls the Pods itself.
            let on_delete = workload.data.pointer("/spec/updateStrategy/type")
                == Some(&Value::String("OnDelete".into()));
            // A partition keeps the lower ordinals on the old revision on purpose.
            let partition = count("/spec/updateStrategy/rollingUpdate/partition").unwrap_or(0);
            observed("/status/readyReplicas") >= desired
                && if partition > 0 {
                    observed("/status/updatedReplicas") >= desired - partition
                } else {
                    // During a rollback the revisions can match while a Pod still has the other one.
                    (on_delete
                        || revision("/status/currentRevision")
                            == revision("/status/updateRevision"))
                        && observed("/status/updatedReplicas") >= desired
                }
        }
        _ => {
            let desired = count("/spec/replicas").unwrap_or(1);
            observed("/status/updatedReplicas") >= desired
                && observed("/status/replicas") <= desired
                && observed("/status/availableReplicas") >= desired
        }
    };
    let generation = workload.metadata.generation.unwrap_or(0);
    let current = workload.kind == "Pod" || observed("/status/observedGeneration") >= generation;
    // While it is held back, its counts and conditions describe the template from before.
    if !current || held_back {
        return DeliveryRollout::Progressing;
    }
    if complete {
        // Ready Pods of an edited ReplicaSet can all have the template from before the edit.
        let unproven = workload.kind == "ReplicaSet"
            && count("/spec/replicas") != Some(0)
            && !keeps_template(workload);
        return if unproven {
            DeliveryRollout::Unknown
        } else {
            DeliveryRollout::Complete
        };
    }
    let deadline_exceeded = workload
        .data
        .pointer("/status/conditions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .any(|condition| {
            condition["type"] == "Progressing" && condition["reason"] == "ProgressDeadlineExceeded"
        });
    if deadline_exceeded || failing_container(pods).is_some() {
        DeliveryRollout::Failed
    } else if failing(pods, None).is_some() {
        // It fails, but nothing says whether the current template does.
        DeliveryRollout::Unknown
    } else {
        DeliveryRollout::Progressing
    }
}
