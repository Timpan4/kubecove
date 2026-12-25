//! Which Pods the request means, read from Kubernetes with the user's own access.

use super::amounts::TargetAmounts;
use super::profiles::invalid;
use crate::commands::helpers::{extract_owner_ref_summary, validate_path_segment};
use crate::models::{AppError, AppErrorKind, MetricTarget};
use k8s_openapi::api::{
    apps::v1::ReplicaSet,
    core::v1::{Pod, PodSpec},
};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use kube::{
    Client, Resource,
    api::{Api, GetParams, ListParams},
};
use kubecove_kube::commands::list_projection::{self, Typed};
use serde::Deserialize;

/// A longer list would make the query longer than proxies accept in a URL.
const MAX_PODS: usize = 50;
const SAME_NAME: &str =
    "Samples are found by Pod name, so those of an earlier Pod with the same name are included.";

/// A Pod reduced to its owners, phase and spec.
pub(super) type PodRow = Typed<Pod, PodPhase, PodSpec>;

#[derive(Clone, Deserialize)]
pub(super) struct PodPhase {
    pub phase: Option<String>,
}

pub(super) struct TargetPods {
    pub names: Vec<String>,
    /// Counted from every Pod of the target, also from those past `MAX_PODS`.
    pub amounts: TargetAmounts,
    pub message: Option<String>,
}

pub(super) async fn resolve(client: Client, target: &MetricTarget) -> Result<TargetPods, AppError> {
    validate_path_segment(&target.namespace, "namespace")?;
    validate_path_segment(&target.name, "name")?;
    let namespace = target.namespace.as_str();
    let pods = match target.kind.as_str() {
        "Pod" => {
            let request = kube::core::Request::new(Pod::url_path(&(), Some(namespace)))
                .get(&target.name, &GetParams::default())
                .map_err(kube::Error::BuildRequest)?;
            let pod: PodRow = client
                .request(request)
                .await
                .map_err(|error| denied(error.into(), "get pods", namespace))?;
            let message = keeps_name(&pod.metadata).then(|| SAME_NAME.to_owned());
            return Ok(TargetPods {
                names: vec![target.name.clone()],
                amounts: TargetAmounts::of(&[pod]),
                message,
            });
        }
        "Deployment" => {
            let sets = owned_by(
                replica_sets(client.clone(), namespace).await?,
                |set| set,
                "Deployment",
                std::slice::from_ref(&target.name),
            );
            let sets: Vec<_> = sets.into_iter().filter_map(|set| set.name).collect();
            pods_of(client, namespace, "ReplicaSet", &sets).await?
        }
        kind @ ("ReplicaSet" | "StatefulSet" | "DaemonSet" | "Job") => {
            pods_of(client, namespace, kind, std::slice::from_ref(&target.name)).await?
        }
        _ => {
            return Err(invalid(
                "Metric history is available for Pods and the workloads that own them.",
            ));
        }
    };
    Ok(limited(&pods, &target.kind))
}

async fn pods_of(
    client: Client,
    namespace: &str,
    kind: &str,
    owners: &[String],
) -> Result<Vec<PodRow>, AppError> {
    let api = Api::<Pod>::namespaced(client, namespace);
    let pods = list_projection::list::<_, PodRow>(api, &ListParams::default())
        .await
        .map_err(|error| denied(error.into(), "list pods", namespace))?;
    Ok(owned_by(pods.items, |pod| &pod.metadata, kind, owners))
}

/// Whether a new Pod can take this Pod's name. These controllers give each Pod a random one.
fn keeps_name(pod: &ObjectMeta) -> bool {
    !extract_owner_ref_summary(pod).is_some_and(|owner| {
        matches!(
            owner.kind.as_str(),
            "ReplicaSet" | "ReplicationController" | "DaemonSet" | "Job"
        )
    })
}

fn limited(pods: &[PodRow], kind: &str) -> TargetPods {
    let mut names: Vec<String> = pods
        .iter()
        .filter_map(|pod| pod.metadata.name.clone())
        .collect();
    names.sort_unstable();
    let total = names.len();
    names.truncate(MAX_PODS);
    let replaced = if kind == "StatefulSet" {
        SAME_NAME
    } else {
        "Samples of replaced Pods are not shown."
    };
    let message = if total == 0 {
        format!("This {kind} has no Pods now. Samples of replaced Pods are not shown.")
    } else if total > MAX_PODS {
        format!("Only {MAX_PODS} of {total} Pods are included. {replaced}")
    } else {
        format!("Only Pods that exist now are included. {replaced}")
    };
    TargetPods {
        names,
        amounts: TargetAmounts::of(pods),
        message: Some(message),
    }
}

async fn replica_sets(client: Client, namespace: &str) -> Result<Vec<ObjectMeta>, AppError> {
    let list = Api::<ReplicaSet>::namespaced(client, namespace)
        .list_metadata(&ListParams::default())
        .await
        .map_err(|error| denied(error.into(), "list replicasets", namespace))?;
    Ok(list.items.into_iter().map(|item| item.metadata).collect())
}

fn owned_by<T>(
    objects: Vec<T>,
    metadata: impl Fn(&T) -> &ObjectMeta,
    kind: &str,
    names: &[String],
) -> Vec<T> {
    objects
        .into_iter()
        .filter(|object| {
            let owners = &metadata(object).owner_references;
            owners.iter().flatten().any(|owner| {
                owner.controller == Some(true) && owner.kind == kind && names.contains(&owner.name)
            })
        })
        .collect()
}

/// Whether the user may list Pods in `namespace`, or in the whole cluster without one.
pub(super) async fn may_list(client: Client, namespace: Option<&str>) -> Result<bool, AppError> {
    let api: Api<Pod> = match namespace {
        Some(namespace) => Api::namespaced(client, namespace),
        None => Api::all(client),
    };
    match api.list_metadata(&ListParams::default().limit(1)).await {
        Ok(_) => Ok(true),
        Err(error) => match AppError::from(error) {
            error if error.kind == AppErrorKind::Forbidden => Ok(false),
            error => Err(error),
        },
    }
}

fn denied(error: AppError, verb: &str, namespace: &str) -> AppError {
    if error.kind != AppErrorKind::Forbidden {
        return error;
    }
    AppError::new(
        format!("Kubernetes denied {verb} in namespace {namespace}, so no metrics were requested."),
        AppErrorKind::Forbidden,
    )
    .with_source(error)
}
