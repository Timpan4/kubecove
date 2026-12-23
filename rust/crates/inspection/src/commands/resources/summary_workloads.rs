use super::builtin_summary::{
    BuiltinSummary, KindStatus, list_namespaced_summaries, namespace_or_all,
};
use super::summary_projection::{DeploymentProjection, JobProjection, ReplicaSetProjection};
use crate::commands::ListClient;
use crate::commands::helpers::{Readiness, kubernetes_health};
use crate::models::{AppError, ResourceHealth};
use chrono::{DateTime, Utc};
use k8s_openapi::api::apps::v1::{
    DaemonSet, Deployment, DeploymentStatus, ReplicaSet, StatefulSet,
};
use k8s_openapi::api::autoscaling::v2::HorizontalPodAutoscaler;
use k8s_openapi::api::batch::v1::{CronJob, Job};
use k8s_openapi::api::core::v1::ResourceQuota;
use k8s_openapi::api::networking::v1::{Ingress, NetworkPolicy};
use k8s_openapi::api::policy::v1::PodDisruptionBudget;
use kube::api::ListParams;
use kubecove_kube::commands::live_store::ListedResources;
use serde_json::Value;

impl BuiltinSummary for NetworkPolicy {}

fn replica_health(ready: i32, desired: i32) -> ResourceHealth {
    kubernetes_health(None, Readiness::Counts { ready, desired })
}

impl BuiltinSummary for Deployment {
    fn kind_status(&self) -> Option<KindStatus> {
        if self.status.is_none() && self.spec.replicas.is_none() {
            return Some(KindStatus::default());
        }
        let pending_status = DeploymentStatus::default();
        let status = self.status.as_ref().unwrap_or(&pending_status);
        let available = status.available_replicas.unwrap_or(0);
        let ready = status.ready_replicas.unwrap_or(0);
        let desired = self.spec.replicas.unwrap_or(status.replicas.unwrap_or(0));
        let paused = self.spec.paused == Some(true);
        let failed = status.conditions.iter().flatten().any(|condition| {
            condition.type_.as_deref() == Some("Progressing")
                && condition.status.as_deref() == Some("False")
                && condition.reason.as_deref() == Some("ProgressDeadlineExceeded")
        });
        let updated = status.updated_replicas.unwrap_or(0);
        let rolling = self
            .metadata
            .generation
            .is_some_and(|generation| generation > status.observed_generation.unwrap_or(0))
            || updated < desired
            || status.replicas.unwrap_or(0) > updated
            || status.available_replicas.unwrap_or(0) < desired;
        let lifecycle = if paused {
            Some("Paused".to_string())
        } else if failed {
            Some("Rollout failed".to_string())
        } else if rolling {
            Some("Rolling out".to_string())
        } else {
            (available > 0 || ready > 0 || desired > 0).then(|| format!("Available: {available}"))
        };
        Some(KindStatus {
            status: lifecycle,
            ready: Some(format!("{ready}/{desired}")),
            restarts: None,
            health: if failed && !paused {
                ResourceHealth::Degraded
            } else {
                replica_health(ready, desired)
            },
        })
    }

    fn raw_status(&self) -> Option<serde_json::Result<Value>> {
        self.status.as_ref().map(serde_json::to_value)
    }
}

impl BuiltinSummary for ReplicaSet {
    fn kind_status(&self) -> Option<KindStatus> {
        let desired = self
            .spec
            .replicas
            .or_else(|| self.status.as_ref().map(|status| status.replicas));
        let Some(desired) = desired else {
            return Some(KindStatus::default());
        };
        let ready = self
            .status
            .as_ref()
            .and_then(|status| status.ready_replicas)
            .unwrap_or(0);
        let available = self
            .status
            .as_ref()
            .and_then(|status| status.available_replicas)
            .unwrap_or(0);
        let scaling_down = self
            .status
            .as_ref()
            .is_some_and(|status| status.replicas > desired);
        Some(KindStatus {
            status: Some(if scaling_down {
                "Scaling down".to_string()
            } else if ready < desired || available < desired {
                "Starting".to_string()
            } else {
                format!("Available: {available}")
            }),
            ready: Some(format!("{ready}/{desired}")),
            restarts: None,
            health: replica_health(ready, desired),
        })
    }

    fn raw_status(&self) -> Option<serde_json::Result<Value>> {
        self.status.as_ref().map(serde_json::to_value)
    }
}

impl BuiltinSummary for StatefulSet {
    fn kind_status(&self) -> Option<KindStatus> {
        let Some(status) = &self.status else {
            return Some(KindStatus::default());
        };
        let ready = status.ready_replicas.unwrap_or(0);
        // `status.replicas` counts created Pods, so it hides the ones that are missing.
        let desired = self.spec.replicas.unwrap_or(status.replicas);
        Some(KindStatus {
            ready: Some(format!("{ready}/{desired}")),
            health: replica_health(ready, desired),
            ..KindStatus::default()
        })
    }

    fn raw_status(&self) -> Option<serde_json::Result<Value>> {
        self.status.as_ref().map(serde_json::to_value)
    }
}

impl BuiltinSummary for DaemonSet {
    fn kind_status(&self) -> Option<KindStatus> {
        let Some(status) = &self.status else {
            return Some(KindStatus::default());
        };
        Some(KindStatus {
            ready: Some(format!(
                "{}/{}",
                status.number_ready, status.desired_number_scheduled
            )),
            health: replica_health(status.number_ready, status.desired_number_scheduled),
            ..KindStatus::default()
        })
    }

    fn raw_status(&self) -> Option<serde_json::Result<Value>> {
        self.status.as_ref().map(serde_json::to_value)
    }
}

impl BuiltinSummary for Job {
    fn kind_status(&self) -> Option<KindStatus> {
        let Some(status) = &self.status else {
            return Some(KindStatus::default());
        };
        let succeeded = status.succeeded.unwrap_or(0);
        let completions = self
            .spec
            .as_ref()
            .and_then(|spec| spec.completions)
            .unwrap_or(1);
        let (phase, health) = if status.failed.unwrap_or(0) > 0 {
            ("Failed", ResourceHealth::Degraded)
        } else if succeeded > 0 {
            ("Complete", ResourceHealth::Healthy)
        } else if status.active.unwrap_or(0) > 0 {
            ("Active", replica_health(succeeded, completions))
        } else {
            ("Pending", ResourceHealth::Attention)
        };
        Some(KindStatus {
            status: Some(phase.to_string()),
            ready: Some(format!("{succeeded}/{completions}")),
            restarts: None,
            health,
        })
    }

    fn raw_status(&self) -> Option<serde_json::Result<Value>> {
        self.status.as_ref().map(serde_json::to_value)
    }
}

impl BuiltinSummary for HorizontalPodAutoscaler {
    fn raw_status(&self) -> Option<serde_json::Result<Value>> {
        self.status.as_ref().map(serde_json::to_value)
    }
}

impl BuiltinSummary for CronJob {
    fn kind_status(&self) -> Option<KindStatus> {
        let active = self
            .status
            .as_ref()
            .and_then(|status| status.active.as_ref())
            .map_or(0, Vec::len);
        // Active runs are not a health signal, so a CronJob is never classified.
        Some(KindStatus {
            status: (active > 0).then(|| format!("{active} active")),
            ..KindStatus::default()
        })
    }

    fn raw_status(&self) -> Option<serde_json::Result<Value>> {
        self.status.as_ref().map(serde_json::to_value)
    }
}

pub(super) async fn workload_resource_summaries(
    client: ListClient,
    cluster_context: &str,
    kind: &str,
    namespace: Option<&str>,
    params: &ListParams,
) -> Result<Option<ListedResources>, AppError> {
    let now = Utc::now();
    let summaries = match kind {
        "Deployment" => {
            deployment_summaries(client, cluster_context, namespace, params, now).await?
        }
        "ReplicaSet" => {
            replicaset_summaries(client, cluster_context, namespace, params, now).await?
        }
        "StatefulSet" => {
            list_namespaced_summaries::<StatefulSet>(
                client,
                cluster_context,
                namespace,
                params,
                now,
            )
            .await?
        }
        "DaemonSet" => {
            list_namespaced_summaries::<DaemonSet>(client, cluster_context, namespace, params, now)
                .await?
        }
        "NetworkPolicy" => {
            list_namespaced_summaries::<NetworkPolicy>(
                client,
                cluster_context,
                namespace,
                params,
                now,
            )
            .await?
        }
        "Ingress" => {
            list_namespaced_summaries::<Ingress>(client, cluster_context, namespace, params, now)
                .await?
        }
        "Job" => job_summaries(client, cluster_context, namespace, params, now).await?,
        "HorizontalPodAutoscaler" => {
            list_namespaced_summaries::<HorizontalPodAutoscaler>(
                client,
                cluster_context,
                namespace,
                params,
                now,
            )
            .await?
        }
        "PodDisruptionBudget" => {
            list_namespaced_summaries::<PodDisruptionBudget>(
                client,
                cluster_context,
                namespace,
                params,
                now,
            )
            .await?
        }
        "ResourceQuota" => {
            list_namespaced_summaries::<ResourceQuota>(
                client,
                cluster_context,
                namespace,
                params,
                now,
            )
            .await?
        }
        "CronJob" => {
            list_namespaced_summaries::<CronJob>(client, cluster_context, namespace, params, now)
                .await?
        }
        _ => return Ok(None),
    };

    Ok(Some(summaries))
}

async fn deployment_summaries(
    client: ListClient,
    cluster_context: &str,
    namespace: Option<&str>,
    params: &ListParams,
    now: DateTime<Utc>,
) -> Result<ListedResources, AppError> {
    let api = namespace_or_all::<Deployment>(&client, namespace);
    let list = client.list::<_, DeploymentProjection>(&api, params).await?;

    Ok(ListedResources::from_list(list, |shared, deployment| {
        deployment.into_summary(cluster_context, now, shared)
    }))
}

async fn replicaset_summaries(
    client: ListClient,
    cluster_context: &str,
    namespace: Option<&str>,
    params: &ListParams,
    now: DateTime<Utc>,
) -> Result<ListedResources, AppError> {
    let api = namespace_or_all::<ReplicaSet>(&client, namespace);
    let list = client.list::<_, ReplicaSetProjection>(&api, params).await?;

    Ok(ListedResources::from_list(list, |shared, replica_set| {
        replica_set.into_summary(cluster_context, now, shared)
    }))
}

async fn job_summaries(
    client: ListClient,
    cluster_context: &str,
    namespace: Option<&str>,
    params: &ListParams,
    now: DateTime<Utc>,
) -> Result<ListedResources, AppError> {
    let api = namespace_or_all::<Job>(&client, namespace);
    let list = client.list::<_, JobProjection>(&api, params).await?;

    Ok(ListedResources::from_list(list, |shared, job| {
        job.into_summary(cluster_context, now, shared)
    }))
}
