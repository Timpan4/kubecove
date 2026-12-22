use super::builtin_summary::{
    BuiltinSummary, KindStatus, list_namespaced_summaries, listed_metadata_summary,
    namespace_or_all,
};
use super::summary_projection::PodProjection;
use crate::commands::ListClient;
use crate::commands::helpers::{Readiness, SharedAssessments, kubernetes_health, pod_restarts};
use crate::models::{AppError, ResourceHealth};
use chrono::Utc;
use k8s_openapi::api::core::v1::{
    ConfigMap, ContainerStatus, PersistentVolumeClaim, Pod, PodStatus, Secret, Service,
};
use k8s_openapi::api::discovery::v1::EndpointSlice;
use kube::api::ListParams;
use kubecove_kube::commands::live_store::ListedResources;
use serde_json::Value;

/// What a Pod's row reads from its status.
pub(super) struct PodFacts {
    pub(super) phase: Option<String>,
    /// The status of the first `Ready` condition.
    pub(super) ready: Option<String>,
    /// The first [`is_waiting_failure`] reason, init containers first.
    pub(super) waiting_failure: Option<String>,
    pub(super) restarts: Option<i32>,
}

/// Whether a container's waiting reason reports a failure rather than normal startup.
pub(super) fn is_waiting_failure(reason: &str) -> bool {
    !reason.is_empty() && !matches!(reason, "ContainerCreating" | "PodInitializing")
}

/// The one status projection of a Pod, from a complete object or a decoded list item.
pub(super) fn pod_kind_status(deleting: bool, facts: Option<PodFacts>) -> KindStatus {
    let Some(facts) = facts else {
        return kind_status_without_facts(deleting);
    };

    let phase = facts.phase.filter(|phase| !phase.is_empty());
    let has_finished = matches!(phase.as_deref(), Some("Succeeded" | "Failed"));
    let waiting_failure = facts.waiting_failure.filter(|_| !has_finished);

    let (status, health) = if deleting {
        (Some("Terminating".to_string()), ResourceHealth::Attention)
    } else if let Some(reason) = waiting_failure {
        (Some(reason), ResourceHealth::Degraded)
    } else if phase.as_deref() == Some("Pending") {
        (Some("Starting".to_string()), ResourceHealth::Attention)
    } else {
        let readiness = facts
            .ready
            .as_deref()
            .map_or(Readiness::Absent, Readiness::Condition);
        let health = kubernetes_health(phase.as_deref(), readiness);
        (phase, health)
    };

    KindStatus {
        status,
        ready: facts.ready,
        restarts: facts.restarts,
        health,
    }
}

fn kind_status_without_facts(deleting: bool) -> KindStatus {
    if !deleting {
        return KindStatus::default();
    }

    KindStatus {
        status: Some("Terminating".into()),
        health: ResourceHealth::Attention,
        ..KindStatus::default()
    }
}

fn pod_facts(status: &PodStatus) -> PodFacts {
    let ready_condition = status
        .conditions
        .iter()
        .flatten()
        .find(|condition| condition.type_ == "Ready");

    PodFacts {
        phase: status.phase.clone(),
        ready: ready_condition.map(|condition| condition.status.clone()),
        waiting_failure: first_waiting_failure(status).map(str::to_string),
        restarts: pod_restarts(status.container_statuses.as_deref()),
    }
}

fn first_waiting_failure(status: &PodStatus) -> Option<&str> {
    let init_containers = status.init_container_statuses.iter().flatten();
    let containers = status.container_statuses.iter().flatten();

    init_containers
        .chain(containers)
        .filter_map(waiting_reason)
        .find(|reason| is_waiting_failure(reason))
}

fn waiting_reason(container: &ContainerStatus) -> Option<&str> {
    let waiting = container.state.as_ref()?.waiting.as_ref()?;
    waiting.reason.as_deref()
}

impl BuiltinSummary for Pod {
    fn kind_status(&self) -> Option<KindStatus> {
        let facts = self.status.as_ref().map(pod_facts);
        let deleting = self.metadata.deletion_timestamp.is_some();

        Some(pod_kind_status(deleting, facts))
    }

    fn raw_status(&self) -> Option<serde_json::Result<Value>> {
        self.status.as_ref().map(serde_json::to_value)
    }
}

impl BuiltinSummary for Service {
    fn raw_status(&self) -> Option<serde_json::Result<Value>> {
        self.status.as_ref().map(serde_json::to_value)
    }
}

impl BuiltinSummary for ConfigMap {}

impl BuiltinSummary for Secret {}

impl BuiltinSummary for PersistentVolumeClaim {
    fn unassessed_status(&self) -> Option<String> {
        self.status
            .as_ref()
            .and_then(|status| status.phase.clone())
            .filter(|phase| !phase.is_empty())
    }

    fn raw_status(&self) -> Option<serde_json::Result<Value>> {
        self.status.as_ref().map(serde_json::to_value)
    }
}

impl BuiltinSummary for EndpointSlice {}

pub(super) async fn core_resource_summaries(
    client: ListClient,
    cluster_context: &str,
    kind: &str,
    namespace: Option<&str>,
    params: &ListParams,
) -> Result<Option<ListedResources>, AppError> {
    let now = Utc::now();
    let summaries = match kind {
        "Pod" => {
            let api = namespace_or_all::<Pod>(&client, namespace);
            let list = client.list::<_, PodProjection>(&api, params).await?;
            let mut shared = SharedAssessments::default();
            ListedResources::from_list(list, |pod| {
                pod.into_summary(cluster_context, now, &mut shared)
            })
        }
        "Service" => {
            list_namespaced_summaries::<Service>(client, cluster_context, namespace, params, now)
                .await?
        }
        "ConfigMap" => {
            let api = namespace_or_all::<ConfigMap>(&client, namespace);
            let list = client.list_metadata(&api, params).await?;
            ListedResources::from_list(list, |config_map| {
                listed_metadata_summary::<ConfigMap>(cluster_context, config_map.metadata, now)
            })
        }
        "Secret" => {
            let api = namespace_or_all::<Secret>(&client, namespace);
            let list = client.list_metadata(&api, params).await?;
            ListedResources::from_list(list, |secret| {
                listed_metadata_summary::<Secret>(cluster_context, secret.metadata, now)
            })
        }
        "PersistentVolumeClaim" => {
            list_namespaced_summaries::<PersistentVolumeClaim>(
                client,
                cluster_context,
                namespace,
                params,
                now,
            )
            .await?
        }
        _ => return Ok(None),
    };

    Ok(Some(summaries))
}
