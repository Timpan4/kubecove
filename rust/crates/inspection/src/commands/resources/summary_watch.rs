//! The row a typed list holds for one watched object, so a watch event can
//! update a cached list without listing the kind again.
use super::builtin_summary::{BuiltinSummary, builtin_summary, metadata_summary};
use super::summary_projection::{ListRow, Row};
use crate::commands::helpers::SharedAssessments;
use crate::models::ResourceSummary;
use chrono::Utc;
use k8s_openapi::api::{
    apps::v1::{DaemonSet, Deployment, ReplicaSet, StatefulSet},
    autoscaling::v2::HorizontalPodAutoscaler,
    batch::v1::{CronJob, Job},
    core::v1::{
        ConfigMap, Node, PersistentVolume, PersistentVolumeClaim, Pod, ResourceQuota, Secret,
        Service,
    },
    networking::v1::{Ingress, NetworkPolicy},
    policy::v1::PodDisruptionBudget,
    storage::v1::StorageClass,
};
use k8s_openapi::apiextensions_apiserver::pkg::apis::apiextensions::v1::CustomResourceDefinition;
use kube::api::DynamicObject;
use serde::de::DeserializeOwned;

#[inline(never)]
fn watch_object_value(object: &DynamicObject) -> Option<serde_json::Value> {
    serde_json::to_value(object).ok()
}

/// The row `resources_summary_from` lists for `object` of the typed `kind`.
/// Each kind goes through the projection its list decodes, so the row matches
/// a fresh list's row. `None` for a kind without a typed list or an object
/// that does not decode.
pub fn watched_resource_summary(
    kind: &str,
    cluster_context: &str,
    object: &DynamicObject,
) -> Option<ResourceSummary> {
    fn decoded<T: DeserializeOwned>(object: &DynamicObject) -> Option<T> {
        serde_json::from_value(watch_object_value(object)?).ok()
    }
    fn typed<K: BuiltinSummary + DeserializeOwned>(
        cluster_context: &str,
        object: &DynamicObject,
        now: chrono::DateTime<Utc>,
    ) -> Option<ResourceSummary> {
        Some(builtin_summary(
            cluster_context,
            &decoded::<K>(object)?,
            now,
        ))
    }
    fn projected<K: ListRow>(
        cluster_context: &str,
        object: &DynamicObject,
        now: chrono::DateTime<Utc>,
    ) -> Option<ResourceSummary> {
        let row = Row::<K>::from_watched(object)?;
        Some(row.into_summary(cluster_context, now, &mut SharedAssessments::default()))
    }
    let now = Utc::now();
    match kind {
        "Pod" => projected::<Pod>(cluster_context, object, now),
        "Deployment" => projected::<Deployment>(cluster_context, object, now),
        "ReplicaSet" => projected::<ReplicaSet>(cluster_context, object, now),
        "Job" => projected::<Job>(cluster_context, object, now),
        // Their lists read metadata only.
        "ConfigMap" => Some(metadata_summary::<ConfigMap>(
            cluster_context,
            &object.metadata,
            now,
        )),
        "Secret" => Some(metadata_summary::<Secret>(
            cluster_context,
            &object.metadata,
            now,
        )),
        "Service" => typed::<Service>(cluster_context, object, now),
        "PersistentVolumeClaim" => typed::<PersistentVolumeClaim>(cluster_context, object, now),
        "StatefulSet" => typed::<StatefulSet>(cluster_context, object, now),
        "DaemonSet" => typed::<DaemonSet>(cluster_context, object, now),
        "Ingress" => typed::<Ingress>(cluster_context, object, now),
        "HorizontalPodAutoscaler" => {
            let types = object.types.as_ref()?;
            if types.api_version != <HorizontalPodAutoscaler as k8s_openapi::Resource>::API_VERSION
                || types.kind != kind
                || object.metadata.namespace.is_none()
            {
                return None;
            }
            typed::<HorizontalPodAutoscaler>(cluster_context, object, now)
        }
        "NetworkPolicy" => {
            let types = object.types.as_ref()?;
            if types.api_version != <NetworkPolicy as k8s_openapi::Resource>::API_VERSION
                || types.kind != kind
                || object.metadata.namespace.is_none()
            {
                return None;
            }
            typed::<NetworkPolicy>(cluster_context, object, now)
        }
        "PodDisruptionBudget" => {
            let types = object.types.as_ref()?;
            if types.api_version != <PodDisruptionBudget as k8s_openapi::Resource>::API_VERSION
                || types.kind != kind
                || object.metadata.namespace.is_none()
            {
                return None;
            }
            typed::<PodDisruptionBudget>(cluster_context, object, now)
        }
        "ResourceQuota" => {
            let types = object.types.as_ref()?;
            if types.api_version != <ResourceQuota as k8s_openapi::Resource>::API_VERSION
                || types.kind != kind
                || object.metadata.namespace.is_none()
            {
                return None;
            }
            typed::<ResourceQuota>(cluster_context, object, now)
        }
        "CronJob" => typed::<CronJob>(cluster_context, object, now),
        "Node" => typed::<Node>(cluster_context, object, now),
        "StorageClass" => typed::<StorageClass>(cluster_context, object, now),
        "PersistentVolume" => typed::<PersistentVolume>(cluster_context, object, now),
        "CustomResourceDefinition" => {
            typed::<CustomResourceDefinition>(cluster_context, object, now)
        }
        _ => None,
    }
}
