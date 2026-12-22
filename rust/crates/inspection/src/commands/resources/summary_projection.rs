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

impl PodSummaryStatus {
    fn into_facts(self) -> PodFacts {
        let containers = self.container_statuses.unwrap_or_default();
        let init_containers = self.init_container_statuses.unwrap_or_default();

        PodFacts {
            phase: self.phase,
            ready: self.conditions.and_then(|conditions| conditions.0),
            waiting_failure: init_containers
                .waiting_failure
                .or(containers.waiting_failure),
            restarts: containers.restarts,
        }
    }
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

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a sequence")
            }

            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut conditions: A,
            ) -> Result<Self::Value, A::Error> {
                let mut ready = None;
                while let Some(condition) = conditions.next_element::<ReadyCondition<'de>>()? {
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
#[derive(Default)]
struct ContainerFacts {
    /// As `pod_restarts` counts them.
    restarts: Option<i32>,
    /// The first [`is_waiting_failure`] reason.
    waiting_failure: Option<String>,
}

#[derive(Deserialize)]
struct SummaryContainerStatus<'a> {
    #[serde(default, rename = "restartCount", deserialize_with = "null_as_default")]
    restart_count: i32,
    #[serde(borrow)]
    state: Option<SummaryContainerState<'a>>,
}

impl SummaryContainerStatus<'_> {
    fn into_waiting_failure(self) -> Option<String> {
        let reason = self.state?.waiting?.reason?.0;
        is_waiting_failure(&reason).then(|| reason.into_owned())
    }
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

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a sequence")
            }

            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut containers: A,
            ) -> Result<Self::Value, A::Error> {
                let mut restarts = Some(0_i32);
                let mut waiting_failure = None;
                while let Some(container) =
                    containers.next_element::<SummaryContainerStatus<'de>>()?
                {
                    restarts =
                        restarts.and_then(|total| add_restarts(total, container.restart_count));
                    if waiting_failure.is_none() {
                        waiting_failure = container.into_waiting_failure();
                    }
                }

                Ok(ContainerFacts {
                    restarts: restarts.filter(|total| *total > 0),
                    waiting_failure,
                })
            }
        }
        deserializer.deserialize_seq(Containers)
    }
}

/// `None` for a negative count or an overflowing total.
fn add_restarts(total: i32, restart_count: i32) -> Option<i32> {
    if restart_count < 0 {
        return None;
    }

    total.checked_add(restart_count)
}

fn null_as_default<'de, D: Deserializer<'de>, T: Deserialize<'de> + Default>(
    deserializer: D,
) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

/// The status of a kind that reports one for every object, so there is no missing case to keep.
fn reported_status<K: BuiltinSummary>(object: &K) -> KindStatus {
    object.kind_status().unwrap_or_default()
}

impl ListRow for Pod {
    type Status = PodSummaryStatus;
    type Spec = serde::de::IgnoredAny;

    fn read(item: Typed<Self, Self::Status, Self::Spec>) -> (ObjectMeta, KindStatus) {
        let facts = item.status.map(PodSummaryStatus::into_facts);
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

impl SummaryDeploymentCondition {
    fn into_condition(self) -> DeploymentCondition {
        DeploymentCondition {
            type_: self.type_,
            status: self.status,
            reason: self.reason,
            ..DeploymentCondition::default()
        }
    }
}

impl ListRow for Deployment {
    type Status = DeploymentSummaryStatus;
    type Spec = DeploymentSummarySpec;

    fn read(item: Typed<Self, Self::Status, Self::Spec>) -> (ObjectMeta, KindStatus) {
        let deployment = Self {
            metadata: item.metadata,
            spec: item.spec.map_or_default(|spec| DeploymentSpec {
                replicas: spec.replicas,
                paused: spec.paused,
                ..DeploymentSpec::default()
            }),
            status: item.status.map(|status| DeploymentStatus {
                available_replicas: status.replicas.available_replicas,
                ready_replicas: status.replicas.ready_replicas,
                replicas: status.replicas.replicas,
                observed_generation: status.observed_generation,
                updated_replicas: status.updated_replicas,
                conditions: status.conditions.map(|conditions| {
                    conditions
                        .into_iter()
                        .map(SummaryDeploymentCondition::into_condition)
                        .collect()
                }),
                ..DeploymentStatus::default()
            }),
        };
        let kind_status = reported_status(&deployment);

        (deployment.metadata, kind_status)
    }
}

impl ListRow for ReplicaSet {
    type Status = ReplicaStatus;
    type Spec = ReplicaSetSummarySpec;

    fn read(item: Typed<Self, Self::Status, Self::Spec>) -> (ObjectMeta, KindStatus) {
        let replica_set = Self {
            metadata: item.metadata,
            spec: item.spec.map_or_default(|spec| ReplicaSetSpec {
                replicas: spec.replicas,
                ..ReplicaSetSpec::default()
            }),
            status: item.status.map(|status| ReplicaSetStatus {
                available_replicas: status.available_replicas,
                ready_replicas: status.ready_replicas,
                replicas: status.replicas.unwrap_or_default(),
                ..ReplicaSetStatus::default()
            }),
        };
        let kind_status = reported_status(&replica_set);

        (replica_set.metadata, kind_status)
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

    fn read(item: Typed<Self, Self::Status, Self::Spec>) -> (ObjectMeta, KindStatus) {
        let job = Self {
            metadata: item.metadata,
            spec: item.spec.map(|spec| JobSpec {
                completions: spec.completions,
                ..JobSpec::default()
            }),
            status: item.status.map(|status| JobStatus {
                active: status.active,
                failed: status.failed,
                succeeded: status.succeeded,
                ..JobStatus::default()
            }),
        };
        let kind_status = reported_status(&job);

        (job.metadata, kind_status)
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
