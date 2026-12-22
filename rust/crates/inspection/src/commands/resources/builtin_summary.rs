use crate::commands::ListClient;
use crate::commands::helpers::{
    SharedAssessments, base_resource_summary, base_resource_summary_from, legacy_resource_health,
    resource_age_at,
};
use crate::models::{AppError, HealthAssessment, ResourceHealth, ResourceSummary};
use chrono::{DateTime, TimeZone, Utc};
use k8s_openapi::NamespaceResourceScope;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use kube::{Api, api::ListParams};
use kubecove_kube::commands::live_store::ListedResources;
use serde_json::Value;

/// One namespace when given, otherwise every namespace.
pub(super) fn namespace_or_all<K>(client: &ListClient, namespace: Option<&str>) -> Api<K>
where
    K: kube::Resource<DynamicType = (), Scope = NamespaceResourceScope>,
{
    let client = client.client().clone();
    match namespace {
        Some(namespace) => Api::namespaced(client, namespace),
        None => Api::all(client),
    }
}

pub(super) async fn list_namespaced_summaries<K>(
    client: ListClient,
    cluster_context: &str,
    namespace: Option<&str>,
    params: &ListParams,
    now: DateTime<Utc>,
) -> Result<ListedResources, AppError>
where
    K: BuiltinSummary
        + kube::Resource<DynamicType = (), Scope = NamespaceResourceScope>
        + Clone
        + serde::de::DeserializeOwned
        + Send,
{
    let api = namespace_or_all::<K>(&client, namespace);
    let list = client
        .list_objects(&api, params)
        .await
        .map_err(AppError::from)?;
    let mut shared = SharedAssessments::default();
    Ok(ListedResources::from_list(list, |object| {
        listed_summary(cluster_context, object, now, &mut shared)
    }))
}

/// Status, readiness and restarts read from one object, with the Kubernetes health they imply.
#[derive(Clone, Default)]
pub struct KindStatus {
    pub status: Option<String>,
    pub ready: Option<String>,
    pub restarts: Option<i32>,
    pub health: ResourceHealth,
}

impl KindStatus {
    /// Adds the status to a summary that already holds its assessment.
    fn apply_to(self, mut summary: ResourceSummary) -> ResourceSummary {
        summary.status = self.status;
        summary.ready = self.ready;
        summary.restarts = self.restarts;
        summary.health = legacy_resource_health(summary.health_assessment.state);
        summary
    }
}

/// The one object-to-summary projection of a built-in kind. List rows, details and topology
/// nodes all start from [`builtin_summary`]; details and topology add only their own extras.
pub trait BuiltinSummary: k8s_openapi::Resource + k8s_openapi::Metadata<Ty = ObjectMeta> {
    /// `None` for kinds without Kubernetes health semantics, which keep the default assessment.
    fn kind_status(&self) -> Option<KindStatus> {
        None
    }

    /// Status text for a kind without health semantics; its assessment stays not evaluated.
    fn unassessed_status(&self) -> Option<String> {
        None
    }

    /// The object's `status`, which details return beside the summary.
    fn raw_status(&self) -> Option<serde_json::Result<Value>> {
        None
    }

    /// Identity beyond kind and apiVersion, for kinds that describe an API themselves.
    fn add_identity(_summary: &mut ResourceSummary) {}
}

pub fn builtin_summary<K: BuiltinSummary>(
    cluster: &str,
    object: &K,
    now: DateTime<Utc>,
) -> ResourceSummary {
    shared_summary(cluster, object, now, &mut SharedAssessments::default())
}

/// [`builtin_summary`] of one of several kept rows, which share equal assessments.
pub(super) fn shared_summary<K: BuiltinSummary>(
    cluster: &str,
    object: &K,
    now: DateTime<Utc>,
    shared: &mut SharedAssessments,
) -> ResourceSummary {
    let Some(kind_status) = object.kind_status() else {
        let mut summary = metadata_summary::<K>(cluster, object.metadata(), now);
        summary.status = object.unassessed_status();
        return summary;
    };
    let assessment = shared.assess(
        kind_status.status.as_deref(),
        kind_status.ready.as_deref(),
        kind_status.restarts,
        kind_status.health,
    );
    let summary = identity_summary::<K>(cluster, object.metadata(), now, assessment);
    kind_status.apply_to(summary)
}

/// [`builtin_summary`] of a list item that is dropped afterwards: its strings are moved, and the
/// rows of one list share equal assessments.
pub(super) fn listed_summary<K: BuiltinSummary>(
    cluster: &str,
    mut object: K,
    now: DateTime<Utc>,
    shared: &mut SharedAssessments,
) -> ResourceSummary {
    let kind_status = object.kind_status();
    let unassessed = kind_status
        .is_none()
        .then(|| object.unassessed_status())
        .flatten();
    let metadata = std::mem::take(object.metadata_mut());
    let Some(kind_status) = kind_status else {
        let mut summary = listed_metadata_summary::<K>(cluster, metadata, now);
        summary.status = unassessed;
        return summary;
    };
    assessed_summary::<K>(cluster, metadata, kind_status, now, shared)
}

/// The row of an object whose status was already read.
pub(super) fn assessed_summary<K: BuiltinSummary>(
    cluster: &str,
    metadata: ObjectMeta,
    kind_status: KindStatus,
    now: DateTime<Utc>,
    shared: &mut SharedAssessments,
) -> ResourceSummary {
    let assessment = shared.assess(
        kind_status.status.as_deref(),
        kind_status.ready.as_deref(),
        kind_status.restarts,
        kind_status.health,
    );
    let summary = listed_identity::<K>(cluster, metadata, now, assessment);
    kind_status.apply_to(summary)
}

/// Summary of an object listed as metadata only: identity and ownership evidence, no status.
pub fn metadata_summary<K: BuiltinSummary>(
    cluster: &str,
    metadata: &ObjectMeta,
    now: DateTime<Utc>,
) -> ResourceSummary {
    identity_summary::<K>(cluster, metadata, now, HealthAssessment::default())
}

/// [`metadata_summary`] of metadata that is dropped afterwards: its strings are moved.
pub(super) fn listed_metadata_summary<K: BuiltinSummary>(
    cluster: &str,
    metadata: ObjectMeta,
    now: DateTime<Utc>,
) -> ResourceSummary {
    listed_identity::<K>(cluster, metadata, now, HealthAssessment::default())
}

fn identity_summary<K: BuiltinSummary>(
    cluster: &str,
    metadata: &ObjectMeta,
    now: DateTime<Utc>,
    health_assessment: HealthAssessment,
) -> ResourceSummary {
    let mut summary = base_resource_summary(
        K::KIND,
        K::API_VERSION,
        cluster,
        metadata,
        age_from_metadata_at(metadata, now),
        health_assessment,
    );
    K::add_identity(&mut summary);
    summary
}

fn listed_identity<K: BuiltinSummary>(
    cluster: &str,
    metadata: ObjectMeta,
    now: DateTime<Utc>,
    health_assessment: HealthAssessment,
) -> ResourceSummary {
    let age = age_from_metadata_at(&metadata, now);
    let mut summary = base_resource_summary_from(
        K::KIND,
        K::API_VERSION,
        cluster,
        metadata,
        age,
        health_assessment,
    );
    K::add_identity(&mut summary);
    summary
}

fn age_from_metadata_at(metadata: &ObjectMeta, now: DateTime<Utc>) -> String {
    metadata
        .creation_timestamp
        .as_ref()
        .map(|time| {
            Utc.timestamp_opt(time.0.as_second(), 0)
                .single()
                .unwrap_or(now)
        })
        .map_or_else(|| "unknown".to_string(), |time| resource_age_at(time, now))
}
