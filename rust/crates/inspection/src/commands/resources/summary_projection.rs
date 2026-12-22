//! List items decoded straight to the facts their rows need. Each item is
//! reduced while its list decodes, so a list never holds whole objects.
use super::builtin_summary::{BuiltinSummary, KindStatus, assessed_summary};
use super::summary_core::{PodFacts, is_waiting_failure, pod_kind_status};
use crate::commands::helpers::SharedAssessments;
use crate::models::ResourceSummary;
use chrono::{DateTime, Utc};
use k8s_openapi::api::{
    apps::v1::{
        Deployment, DeploymentCondition, DeploymentSpec, DeploymentStatus, ReplicaSet,
        ReplicaSetSpec, ReplicaSetStatus,
    },
    batch::v1::{Job, JobSpec, JobStatus},
    core::v1::Pod,
};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use kube::api::DynamicObject;
use kubecove_kube::commands::list_projection::{Text, Typed};
#[cfg(feature = "bench-support")]
use kubecove_kube::commands::live_store::ListedResources;
use serde::{
    Deserialize, Deserializer,
    de::{DeserializeOwned, SeqAccess, Visitor},
};
use std::marker::PhantomData;

/// A kind whose list items are decoded only as far as their row needs.
pub(super) trait ListRow: BuiltinSummary + Sized {
    type Status: DeserializeOwned;
    type Spec: DeserializeOwned;

    /// The item's metadata and the status [`BuiltinSummary::kind_status`] reads from the
    /// complete object.
    fn read(item: Typed<Self, Self::Status, Self::Spec>) -> (ObjectMeta, KindStatus);
}

#[derive(Clone)]
pub(super) struct Row<K> {
    pub(super) metadata: ObjectMeta,
    kind_status: KindStatus,
    kind: PhantomData<K>,
}

pub(super) type PodProjection = Row<Pod>;
pub(super) type DeploymentProjection = Row<Deployment>;
pub(super) type ReplicaSetProjection = Row<ReplicaSet>;
pub(super) type JobProjection = Row<Job>;

impl<'de, K: ListRow> Deserialize<'de> for Row<K> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Typed::<K, K::Status, K::Spec>::deserialize(deserializer).map(Self::from_item)
    }
}

impl<K: ListRow> Row<K> {
    fn from_item(item: Typed<K, K::Status, K::Spec>) -> Self {
        let (metadata, kind_status) = K::read(item);
        Self {
            metadata,
            kind_status,
            kind: PhantomData,
        }
    }

    /// The row of a watched object, as its list item decodes.
    pub(super) fn from_watched(object: &DynamicObject) -> Option<Self> {
        Typed::from_watched(object).map(Self::from_item)
    }

    pub(super) fn into_summary(
        self,
        cluster: &str,
        now: DateTime<Utc>,
        shared: &mut SharedAssessments,
    ) -> ResourceSummary {
        assessed_summary::<K>(cluster, self.metadata, self.kind_status, now, shared)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PodSummaryStatus {
    phase: Option<String>,
    conditions: Option<ReadyStatus>,
    container_statuses: Option<ContainerFacts>,
    init_container_statuses: Option<ContainerFacts>,
}

/// The status of the first `Ready` condition.
struct ReadyStatus(Option<String>);

#[derive(Deserialize)]
struct ReadyCondition<'a> {
    #[serde(borrow, default, rename = "type", deserialize_with = "null_as_default")]
    type_: Text<'a>,
    #[serde(borrow, default, deserialize_with = "null_as_default")]
    status: Text<'a>,
}

impl<'de> Deserialize<'de> for ReadyStatus {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Conditions;
        impl<'de> Visitor<'de> for Conditions {
            type Value = ReadyStatus;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a sequence")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut ready = None;
                while let Some(condition) = seq.next_element::<ReadyCondition<'de>>()? {
                    if ready.is_none() && condition.type_.0 == "Ready" {
                        ready = Some(condition.status.0.into_owned());
                    }
                }
                Ok(ReadyStatus(ready))
            }
        }
        deserializer.deserialize_seq(Conditions)
    }
}

/// What a row reads from one list of container statuses.
struct ContainerFacts {
    /// As `pod_restarts` counts them.
    restarts: Option<i32>,
    /// The first waiting reason that reports a failure.
    waiting: Option<String>,
}

#[derive(Deserialize)]
struct SummaryContainerStatus<'a> {
    #[serde(default, rename = "restartCount", deserialize_with = "null_as_default")]
    restart_count: i32,
    #[serde(borrow)]
    state: Option<SummaryContainerState<'a>>,
}

#[derive(Deserialize)]
struct SummaryContainerState<'a> {
    #[serde(borrow)]
    waiting: Option<SummaryWaiting<'a>>,
}

#[derive(Deserialize)]
struct SummaryWaiting<'a> {
    #[serde(borrow)]
    reason: Option<Text<'a>>,
}

impl<'de> Deserialize<'de> for ContainerFacts {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Containers;
        impl<'de> Visitor<'de> for Containers {
            type Value = ContainerFacts;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a sequence")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut restarts = Some(0_i32);
                let mut waiting = None;
                while let Some(status) = seq.next_element::<SummaryContainerStatus<'de>>()? {
                    restarts = restarts
                        .filter(|_| status.restart_count >= 0)
                        .and_then(|total| total.checked_add(status.restart_count));
                    if waiting.is_none() {
                        waiting = status
                            .state
                            .and_then(|state| state.waiting)
                            .and_then(|waiting| waiting.reason)
                            .filter(|reason| is_waiting_failure(&reason.0))
                            .map(|reason| reason.0.into_owned());
                    }
                }
                Ok(ContainerFacts {
                    restarts: restarts.filter(|total| *total > 0),
                    waiting,
                })
            }
        }
        deserializer.deserialize_seq(Containers)
    }
}

fn null_as_default<'de, D: Deserializer<'de>, T: Deserialize<'de> + Default>(
    deserializer: D,
) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

impl ListRow for Pod {
    type Status = PodSummaryStatus;
    type Spec = serde::de::IgnoredAny;

    fn read(item: Typed<Self, Self::Status, Self::Spec>) -> (ObjectMeta, KindStatus) {
        let facts = item.status.map(|status| {
            let (restarts, waiting) = status
                .container_statuses
                .map_or((None, None), |facts| (facts.restarts, facts.waiting));
            PodFacts {
                phase: status.phase,
                ready: status.conditions.and_then(|conditions| conditions.0),
                waiting: status
                    .init_container_statuses
                    .and_then(|facts| facts.waiting)
                    .or(waiting),
                restarts,
            }
        });
        let deleting = item.metadata.deletion_timestamp.is_some();
        (item.metadata, pod_kind_status(deleting, facts))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ReplicaStatus {
    available_replicas: Option<i32>,
    ready_replicas: Option<i32>,
    replicas: Option<i32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DeploymentSummaryStatus {
    #[serde(flatten)]
    replicas: ReplicaStatus,
    observed_generation: Option<i64>,
    updated_replicas: Option<i32>,
    conditions: Option<Vec<SummaryDeploymentCondition>>,
}

#[derive(Deserialize)]
pub(super) struct DeploymentSummarySpec {
    replicas: Option<i32>,
    paused: Option<bool>,
}

#[derive(Deserialize)]
pub(super) struct ReplicaSetSummarySpec {
    replicas: Option<i32>,
}

#[derive(Deserialize)]
struct SummaryDeploymentCondition {
    #[serde(rename = "type")]
    type_: Option<String>,
    status: Option<String>,
    reason: Option<String>,
}

impl ListRow for Deployment {
    type Status = DeploymentSummaryStatus;
    type Spec = DeploymentSummarySpec;

    fn read(value: Typed<Self, Self::Status, Self::Spec>) -> (ObjectMeta, KindStatus) {
        let resource = Self {
            metadata: value.metadata,
            spec: value.spec.map_or_default(|spec| DeploymentSpec {
                replicas: spec.replicas,
                paused: spec.paused,
                ..DeploymentSpec::default()
            }),
            status: value.status.map(|status| DeploymentStatus {
                available_replicas: status.replicas.available_replicas,
                ready_replicas: status.replicas.ready_replicas,
                replicas: status.replicas.replicas,
                observed_generation: status.observed_generation,
                updated_replicas: status.updated_replicas,
                conditions: status.conditions.map(|conditions| {
                    conditions
                        .into_iter()
                        .map(|condition| DeploymentCondition {
                            type_: condition.type_,
                            status: condition.status,
                            reason: condition.reason,
                            ..DeploymentCondition::default()
                        })
                        .collect()
                }),
                ..DeploymentStatus::default()
            }),
        };
        // These kinds always report a status, so there is no missing case to keep.
        let kind_status = resource.kind_status().unwrap_or_default();
        (resource.metadata, kind_status)
    }
}

impl ListRow for ReplicaSet {
    type Status = ReplicaStatus;
    type Spec = ReplicaSetSummarySpec;

    fn read(value: Typed<Self, Self::Status, Self::Spec>) -> (ObjectMeta, KindStatus) {
        let resource = Self {
            metadata: value.metadata,
            spec: value.spec.map_or_default(|spec| ReplicaSetSpec {
                replicas: spec.replicas,
                ..ReplicaSetSpec::default()
            }),
            status: value.status.map(|status| ReplicaSetStatus {
                available_replicas: status.available_replicas,
                ready_replicas: status.ready_replicas,
                replicas: status.replicas.unwrap_or_default(),
                ..ReplicaSetStatus::default()
            }),
        };
        // These kinds always report a status, so there is no missing case to keep.
        let kind_status = resource.kind_status().unwrap_or_default();
        (resource.metadata, kind_status)
    }
}

#[derive(Deserialize)]
pub(super) struct JobSummaryStatus {
    active: Option<i32>,
    failed: Option<i32>,
    succeeded: Option<i32>,
}

#[derive(Deserialize)]
pub(super) struct JobSummarySpec {
    completions: Option<i32>,
}

impl ListRow for Job {
    type Status = JobSummaryStatus;
    type Spec = JobSummarySpec;

    fn read(value: Typed<Self, Self::Status, Self::Spec>) -> (ObjectMeta, KindStatus) {
        let resource = Self {
            metadata: value.metadata,
            spec: value.spec.map(|spec| JobSpec {
                completions: spec.completions,
                ..JobSpec::default()
            }),
            status: value.status.map(|status| JobStatus {
                active: status.active,
                failed: status.failed,
                succeeded: status.succeeded,
                ..JobStatus::default()
            }),
        };
        // These kinds always report a status, so there is no missing case to keep.
        let kind_status = resource.kind_status().unwrap_or_default();
        (resource.metadata, kind_status)
    }
}

#[cfg(feature = "bench-support")]
pub fn decode_pod_list_summaries(
    text: &str,
    now: DateTime<Utc>,
) -> Result<Vec<ResourceSummary>, serde_json::Error> {
    let list: kube::api::ObjectList<PodProjection> = serde_json::from_str(text)?;
    let mut shared = SharedAssessments::default();
    Ok(
        ListedResources::from_list(list, |pod| pod.into_summary("benchmark", now, &mut shared))
            .rows,
    )
}

#[cfg(feature = "bench-support")]
pub fn decode_summary_projection(kind: &str, text: &str) -> Result<usize, serde_json::Error> {
    macro_rules! decode {
        ($projection:ty) => {{
            let list: kube::api::ObjectList<$projection> = serde_json::from_str(text)?;
            std::hint::black_box(list).items.len()
        }};
    }
    Ok(match kind {
        "Deployment" => decode!(DeploymentProjection),
        "ReplicaSet" => decode!(ReplicaSetProjection),
        "Job" => decode!(JobProjection),
        "Event" => decode!(crate::commands::event_projection::EventProjection),
        "Widget" => decode!(kubecove_kube::commands::list_projection::DynamicRow),
        _ => unreachable!("benchmark kind"),
    })
}

#[cfg(test)]
#[path = "summary_projection_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "summary_parity_tests.rs"]
mod parity_tests;

#[cfg(test)]
#[path = "summary_lifecycle_tests.rs"]
mod lifecycle_tests;
