//! Follows a Pod or workload to what bounds its capacity: autoscalers, quotas, limit ranges,
//! nodes and the optional KEDA and Karpenter objects.
//!
//! `workload_diagnosis` already reads owners, refusals, requests and autoscalers. This adds the
//! links between them. `quotas`, `usage`, `nodes` and `providers` each read one part, and
//! `findings` names what the parts show. A denied or partial read becomes a gap.
mod findings;
mod nodes;
mod providers;
mod quotas;
mod usage;

#[cfg(test)]
mod tests;

use super::resources::workload_diagnosis::{
    Reads, autoscalers, creation, owners,
    requests::{Amounts, PodRequests, pod_requests},
    scheduling,
};
use crate::commands::helpers::{validate_namespace, validate_path_segment};
use crate::commands::{BackendCancellationRegistry, ClusterAccess, FiniteRead, diagnostic_field};
use crate::models::{
    AppError, AppErrorKind, CapacityChain, CapacityChainRequest, CapacityPods, CreationRefusal,
    DeliveryGapReason, DeliveryObjectRef, EffectiveRequest, PendingPod,
};
use crate::runtime::State;
use chrono::{SecondsFormat, Utc};
use k8s_openapi::api::apps::v1::{DaemonSet, Deployment, ReplicaSet, StatefulSet};
use k8s_openapi::api::batch::v1::Job;
use k8s_openapi::api::core::v1::{Pod, PodSpec};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::LabelSelector;
use kube::api::{ListParams, ObjectMeta};
use kube::core::Selector;

const MAX_PODS: usize = 1000;

pub async fn get_capacity_chain(
    request: CapacityChainRequest,
    request_id: Option<String>,
    cancel_scope: Option<String>,
    cancellations: State<'_, BackendCancellationRegistry>,
) -> Result<CapacityChain, AppError> {
    let CapacityChainRequest {
        cluster_context,
        kind,
        name,
        namespace,
        uid,
        kubeconfig_env_var,
    } = request;
    if cluster_context.trim().is_empty() {
        return Err(AppError::new(
            "a capacity explanation requires an exact context",
            AppErrorKind::Validation,
        ));
    }
    validate_namespace(Some(&namespace))?;
    validate_path_segment(&name, "resource name")?;
    FiniteRead::new("get_capacity_chain")
        .label("context", &cluster_context)
        .label("kind", &kind)
        .label("namespace", &namespace)
        .label("name", &name)
        .cancellable(&cancellations, cancel_scope, request_id)
        .run(
            Box::pin(async move {
                let client = ClusterAccess::resolve(kubeconfig_env_var.as_deref())?
                    .read_client(&cluster_context)
                    .await?;
                let mut reads = Reads {
                    client,
                    cluster: cluster_context,
                    namespace,
                    gaps: Vec::new(),
                };
                Box::pin(chain(&mut reads, &kind, &name, uid.as_deref())).await
            }),
            |chain| {
                vec![
                    diagnostic_field("kind", &chain.object.kind),
                    diagnostic_field("findings", chain.findings.len()),
                    diagnostic_field("gaps", chain.gaps.len()),
                ]
            },
        )
        .await
}

/// The controller whose Pods the chain is about.
struct Controller {
    metadata: ObjectMeta,
    desired: Option<i32>,
    selector: Option<LabelSelector>,
    template: Option<PodSpec>,
    creation: Option<CreationRefusal>,
}

/// What one Pod asks of quotas and nodes. `None` for an amount that could not be parsed.
struct PodAmounts {
    requests: Option<Amounts>,
    limits: Option<Amounts>,
}

async fn chain(
    reads: &mut Reads,
    kind: &str,
    name: &str,
    uid: Option<&str>,
) -> Result<CapacityChain, AppError> {
    let mut object = reads.reference(kind, name, None);
    let (opened, chain, controller) = if kind == "Pod" {
        let pod: Pod = reads.target(kind, name, uid).await?;
        object.uid.clone_from(&pod.metadata.uid);
        let chain = owners(reads, &pod.metadata).await?;
        let controller = workload_of(reads, &chain).await?;
        (Some(pod), chain, controller)
    } else {
        let controller = Box::pin(read_controller(reads, kind, name, uid)).await?;
        object.uid.clone_from(&controller.metadata.uid);
        let chain = owners(reads, &controller.metadata).await?;
        (None, chain, Some(controller))
    };
    let workload = chain.last().unwrap_or(&object).clone();
    let siblings = match &controller {
        Some(controller) => pods_of(reads, controller.selector.as_ref()).await?,
        None => None,
    };
    let running: Vec<&Pod> = siblings
        .iter()
        .flatten()
        .filter(|pod| phase(pod) == Some("Running"))
        .collect();
    let first_waiting = siblings
        .iter()
        .flatten()
        .filter(|pod| waiting(pod))
        .min_by_key(|pod| pod.metadata.name.as_deref());
    let pending = match &opened {
        Some(pod) => Some(pod).filter(|pod| waiting(pod)),
        None => first_waiting,
    };
    let counts = siblings.as_ref().map(|pods| CapacityPods {
        desired: controller
            .as_ref()
            .and_then(|controller| controller.desired),
        running: running.len(),
        waiting: pods.iter().filter(|pod| waiting(pod)).count(),
    });
    let template = controller
        .as_ref()
        .and_then(|controller| controller.template.as_ref());
    let spec = pending
        .or(opened.as_ref())
        .and_then(|pod| pod.spec.as_ref())
        .or(template)
        .cloned()
        .unwrap_or_default();
    let (requests, amounts) = amounts(reads, &spec)?;

    let scheduling = match pending {
        Some(pod) => Some(pending_pod(reads, pod).await?),
        None => None,
    };
    let measured = usage::read(
        reads,
        &running,
        controller
            .as_ref()
            .and_then(|controller| controller.selector.as_ref()),
    )
    .await?;
    let autoscalers = autoscalers::targeting(reads, &workload).await?;
    let quotas = quotas::quotas(reads, &amounts).await?;
    let limit_ranges = quotas::limit_ranges(reads).await?;
    let comparison = Box::pin(nodes::read(reads, &spec, amounts.requests.as_ref())).await?;
    let (nodes, node_findings, pools) = match comparison {
        Some(comparison) => (
            Some(comparison.nodes),
            comparison.findings,
            comparison.pools,
        ),
        None => (None, Vec::new(), nodes::Pools::new()),
    };
    let providers = Box::pin(providers::read(reads, &workload, &pools)).await?;
    let creation = controller.and_then(|controller| controller.creation);
    let mut result = CapacityChain {
        cluster: reads.cluster.clone(),
        read_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
        object,
        owners: chain,
        findings: Vec::new(),
        pods: counts,
        pending: scheduling,
        creation,
        requests,
        constraints: scheduling::constraints(&spec),
        measured,
        autoscalers,
        quotas,
        limit_ranges,
        nodes,
        providers,
        gaps: std::mem::take(&mut reads.gaps),
    };
    result.findings = findings::of(&result, node_findings);
    Ok(result)
}

/// A Pending Pod without a node.
fn waiting(pod: &Pod) -> bool {
    let node = pod.spec.as_ref().and_then(|spec| spec.node_name.as_deref());
    phase(pod) == Some("Pending") && node.is_none_or(str::is_empty)
}

/// `status.phase` of a Pod that is not being deleted.
fn phase(pod: &Pod) -> Option<&str> {
    let kept = pod.metadata.deletion_timestamp.is_none();
    let status = pod.status.as_ref().filter(|_| kept)?;
    status.phase.as_deref()
}

/// The topmost owner that has a Pod selector. A `CronJob` has none, so its Job is used.
async fn workload_of(
    reads: &mut Reads,
    chain: &[DeliveryObjectRef],
) -> Result<Option<Controller>, AppError> {
    let supported = |owner: &&DeliveryObjectRef| {
        matches!(
            (owner.api_version.as_deref(), owner.kind.as_str()),
            (
                Some("apps/v1"),
                "Deployment" | "ReplicaSet" | "StatefulSet" | "DaemonSet"
            ) | (Some("batch/v1"), "Job")
        )
    };
    let Some(owner) = chain.iter().rev().find(supported) else {
        return Ok(None);
    };
    let read = Box::pin(read_controller(
        reads,
        &owner.kind,
        &owner.name,
        owner.uid.as_deref(),
    ))
    .await;
    match read {
        Ok(controller) => Ok(Some(controller)),
        Err(error) => {
            let what = format!("{} {}", owner.kind, owner.name);
            reads.failed(error, &what, Some(owner.clone()))?;
            Ok(None)
        }
    }
}

async fn read_controller(
    reads: &mut Reads,
    kind: &str,
    name: &str,
    uid: Option<&str>,
) -> Result<Controller, AppError> {
    Ok(match kind {
        "Deployment" => {
            let object: Deployment = reads.target(kind, name, uid).await?;
            Controller {
                creation: creation::deployment(reads, &object).await?,
                desired: Some(object.spec.replicas.unwrap_or(1)),
                selector: Some(object.spec.selector),
                template: object.spec.template.spec,
                metadata: object.metadata,
            }
        }
        "ReplicaSet" => {
            let object: ReplicaSet = reads.target(kind, name, uid).await?;
            Controller {
                creation: creation::replica_set(reads, &object).await?,
                desired: Some(object.spec.replicas.unwrap_or(1)),
                selector: Some(object.spec.selector),
                template: object.spec.template.and_then(|template| template.spec),
                metadata: object.metadata,
            }
        }
        "StatefulSet" => {
            let object: StatefulSet = reads.target(kind, name, uid).await?;
            Controller {
                creation: creation::stateful_set(reads, &object).await?,
                desired: Some(object.spec.replicas.unwrap_or(1)),
                selector: Some(object.spec.selector),
                template: object.spec.template.spec,
                metadata: object.metadata,
            }
        }
        "DaemonSet" => {
            let object: DaemonSet = reads.target(kind, name, uid).await?;
            Controller {
                creation: creation::daemon_set(reads, &object).await?,
                desired: object
                    .status
                    .as_ref()
                    .map(|status| status.desired_number_scheduled),
                selector: Some(object.spec.selector),
                template: object.spec.template.spec,
                metadata: object.metadata,
            }
        }
        "Job" => {
            let object: Job = reads.target(kind, name, uid).await?;
            let creation = creation::job(reads, &object).await?;
            let spec = object.spec.unwrap_or_default();
            Controller {
                creation,
                desired: None,
                selector: spec.selector,
                template: spec.template.spec,
                metadata: object.metadata,
            }
        }
        _ => {
            return Err(AppError::new(
                format!("{kind} has no capacity explanation"),
                AppErrorKind::UnsupportedOperation,
            ));
        }
    })
}

/// `None` when the Pods were not all read, because a partial count looks like a real one.
async fn pods_of(
    reads: &mut Reads,
    selector: Option<&LabelSelector>,
) -> Result<Option<Vec<Pod>>, AppError> {
    let Some(params) = matching(selector) else {
        return Ok(None);
    };
    let what = "Pods of the workload";
    let api = reads.api::<Pod>();
    let Some(pods) = reads.list::<_, Pod>(api, params, MAX_PODS, what).await? else {
        return Ok(None);
    };
    if !pods.complete {
        reads.gap(
            DeliveryGapReason::Truncated,
            format!("{what}: more than {MAX_PODS} exist, so they are not counted."),
            None,
        );
        return Ok(None);
    }
    Ok(Some(pods.items))
}

/// List parameters for a selector. An empty one would match every Pod, so it matches none.
fn matching(selector: Option<&LabelSelector>) -> Option<ListParams> {
    let selector = Selector::try_from(selector?.clone()).ok()?;
    (!selector.selects_all()).then(|| ListParams::default().labels_from(&selector))
}

async fn pending_pod(reads: &mut Reads, pod: &Pod) -> Result<PendingPod, AppError> {
    let name = pod.metadata.name.as_deref().unwrap_or_default();
    let object = reads.reference("Pod", name, pod.metadata.uid.as_deref());
    let condition = scheduling::scheduled_condition(pod);
    let events = reads.events(&object, "FailedScheduling").await?;
    Ok(PendingPod {
        reasons: scheduling::reasons(condition.as_ref(), &events),
        object,
        condition,
        events,
    })
}

fn amounts(
    reads: &mut Reads,
    spec: &PodSpec,
) -> Result<(Vec<EffectiveRequest>, PodAmounts), AppError> {
    let requests = pod_requests(&scheduling::request_spec(spec)?);
    let limits = pod_requests(&scheduling::request_spec(&limits_as_requests(spec))?);
    if requests.is_none() || limits.is_none() {
        reads.gap(
            DeliveryGapReason::Unavailable,
            "Pod requests: an amount in the Pod spec could not be parsed.".into(),
            None,
        );
    }
    let rows = requests.as_ref().map_or_else(Vec::new, PodRequests::rows);
    let amounts = PodAmounts {
        requests: requests.map(|requests| requests.amounts),
        limits: limits.map(|limits| limits.amounts),
    };
    Ok((rows, amounts))
}

/// Kubernetes adds up limits as it does requests, so the same count runs over a spec whose
/// requests are its limits. Overhead counts only toward a resource that has a limit.
pub(super) fn limits_as_requests(spec: &PodSpec) -> PodSpec {
    let mut spec = spec.clone();
    let containers = spec.containers.iter_mut();
    let mut limited = std::collections::BTreeSet::new();
    let declared = containers
        .chain(spec.init_containers.iter_mut().flatten())
        .map(|container| &mut container.resources)
        .chain([&mut spec.resources]);
    for resources in declared.flatten() {
        resources.requests = resources.limits.take();
        limited.extend(
            resources
                .requests
                .iter()
                .flatten()
                .map(|(name, _)| name.clone()),
        );
    }
    if let Some(overhead) = &mut spec.overhead {
        overhead.retain(|resource, _| limited.contains(resource));
    }
    spec
}
