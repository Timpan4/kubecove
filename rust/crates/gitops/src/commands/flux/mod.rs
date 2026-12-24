mod operations;

pub use operations::{
    FluxOperationReviewStore, execute_flux_operation, get_flux_operation_state,
    preview_flux_operation,
};

use crate::commands::ClusterAccess;
use crate::commands::gitops_crd::{
    discover_api_resources, find_discovered_api_resource, get_crd_object, list_crd_objects,
    object_age, resource_metadata, resource_status, resource_yaml,
};
use crate::commands::helpers::k8s_creation_timestamp_to_rfc3339;
use crate::models::AppErrorKind;
use crate::models::{
    AppError, DeliveryObjectRef, FluxDetectionSummary, FluxInventoryResource, FluxResourceDetails,
    FluxResourceKind, FluxResourceSummary, HealthAssessment, HealthAssessmentEvidence,
    HealthAssessmentInput, HealthAssessmentSource, HealthAssessmentState, VersionedList,
    YamlEncoding, YamlViewMode, evaluate_health,
};
use kube::Client;
use kube::api::{ApiResource, DynamicObject};
use serde_json::{Value, json};
use std::sync::{Arc, LazyLock};

pub const MAX_FLUX_INVENTORY_ENTRIES: usize = 2048;

use kubecove_kube::commands::flux_catalog::{
    FLUX_KINDS, hide_notification_secrets, notification_text, suspension_evidence,
};

pub async fn detect_flux(
    cluster_context: String,
    kubeconfig_env_var: Option<String>,
) -> Result<FluxDetectionSummary, AppError> {
    let client = ClusterAccess::resolve(kubeconfig_env_var.as_deref())?
        .read_client(&cluster_context)
        .await?;
    let installed = installed_flux_kinds(&client).await?;
    let missing_kinds = flux_kinds()
        .into_iter()
        .filter(|kind| {
            !installed
                .iter()
                .any(|candidate| same_flux_kind(candidate, kind))
        })
        .collect::<Vec<_>>();

    Ok(FluxDetectionSummary {
        detected: !installed.is_empty(),
        kinds: installed,
        missing_kinds,
    })
}

pub async fn list_flux_resources(
    cluster_context: String,
    resource_kind: FluxResourceKind,
    kubeconfig_env_var: Option<String>,
) -> Result<VersionedList<FluxResourceSummary>, AppError> {
    let client = ClusterAccess::resolve(kubeconfig_env_var.as_deref())?
        .read_client(&cluster_context)
        .await?;
    let Some(resource_kind) = installed_flux_kind(&client, &resource_kind).await? else {
        return Ok(VersionedList::default());
    };
    let api_resource = api_resource_from_flux_kind(&resource_kind);
    let resource_kind = Arc::new(resource_kind);
    list_crd_objects(client, &api_resource, |object| {
        Some(flux_summary(&cluster_context, &resource_kind, object))
    })
    .await
}

pub async fn get_flux_resource_details(
    cluster_context: String,
    resource_kind: FluxResourceKind,
    name: String,
    namespace: Option<String>,
    kubeconfig_env_var: Option<String>,
    yaml_view_mode: Option<YamlViewMode>,
    yaml_encoding: Option<YamlEncoding>,
) -> Result<FluxResourceDetails, AppError> {
    let client = ClusterAccess::resolve(kubeconfig_env_var.as_deref())?
        .read_client(&cluster_context)
        .await?;
    let resource_kind = installed_flux_kind(&client, &resource_kind)
        .await?
        .ok_or_else(|| AppError::new("Flux resource kind not found", AppErrorKind::Cluster))?;
    let api_resource = api_resource_from_flux_kind(&resource_kind);
    let namespace = if resource_kind.namespaced {
        Some(namespace.as_deref().ok_or_else(|| {
            AppError::new(
                "Namespace required for namespaced Flux resource",
                AppErrorKind::Validation,
            )
        })?)
    } else {
        None
    };
    let mut object = get_crd_object(client, &api_resource, &name, namespace).await?;
    hide_notification_secrets(&resource_kind.group, &resource_kind.kind, &mut object.data);

    let yaml = resource_yaml(&object, yaml_view_mode, yaml_encoding)?;
    let metadata = resource_metadata(&object)?;
    let summary = flux_summary(&cluster_context, &Arc::new(resource_kind), &object);

    Ok(FluxResourceDetails {
        summary,
        yaml,
        metadata,
        status: bounded_status(&object),
    })
}

pub fn flux_kinds() -> Vec<FluxResourceKind> {
    FLUX_KINDS
        .iter()
        .map(
            |(group, version, kind, plural, namespaced, category)| FluxResourceKind {
                group: (*group).to_string(),
                version: (*version).to_string(),
                api_version: format!("{group}/{version}"),
                kind: (*kind).to_string(),
                plural: (*plural).to_string(),
                namespaced: *namespaced,
                category: (*category).to_string(),
            },
        )
        .collect()
}

fn installed_flux_kinds_from_resources(resources: &[ApiResource]) -> Vec<FluxResourceKind> {
    flux_kinds()
        .into_iter()
        .filter_map(|catalog_kind| {
            let resource =
                find_discovered_api_resource(resources, &catalog_kind.group, &catalog_kind.kind)?;
            Some(FluxResourceKind {
                group: resource.group,
                version: resource.version,
                api_version: resource.api_version,
                kind: resource.kind,
                plural: resource.plural,
                namespaced: catalog_kind.namespaced,
                category: catalog_kind.category,
            })
        })
        .collect()
}

#[cfg(feature = "bench-support")]
pub fn benchmark_installed_flux_kinds_from_resources(
    resources: &[ApiResource],
) -> Vec<FluxResourceKind> {
    installed_flux_kinds_from_resources(resources)
}

async fn installed_flux_kinds(client: &Client) -> Result<Vec<FluxResourceKind>, AppError> {
    let groups: std::collections::BTreeSet<&str> =
        FLUX_KINDS.iter().map(|(group, ..)| *group).collect();
    let groups: Vec<&str> = groups.into_iter().collect();
    let resources = discover_api_resources(client, &groups).await?;
    Ok(installed_flux_kinds_from_resources(&resources))
}

async fn installed_flux_kind(
    client: &Client,
    kind: &FluxResourceKind,
) -> Result<Option<FluxResourceKind>, AppError> {
    Ok(installed_flux_kinds(client)
        .await?
        .into_iter()
        .find(|candidate| same_flux_kind(candidate, kind)))
}

fn same_flux_kind(left: &FluxResourceKind, right: &FluxResourceKind) -> bool {
    left.group == right.group && left.kind == right.kind
}

fn api_resource_from_flux_kind(kind: &FluxResourceKind) -> ApiResource {
    ApiResource {
        group: kind.group.clone(),
        version: kind.version.clone(),
        api_version: kind.api_version.clone(),
        kind: kind.kind.clone(),
        plural: kind.plural.clone(),
    }
}

fn ready_condition(status: Option<&Value>) -> Option<&Value> {
    status?
        .get("conditions")?
        .as_array()?
        .iter()
        .find(|condition| condition.get("type").and_then(Value::as_str) == Some("Ready"))
}

fn bounded_status(object: &DynamicObject) -> Option<Value> {
    let mut status = resource_status(object)?;
    if let Some(entries) = status
        .get_mut("inventory")
        .and_then(|inventory| inventory.get_mut("entries"))
        .and_then(Value::as_array_mut)
    {
        entries.truncate(MAX_FLUX_INVENTORY_ENTRIES);
    }
    Some(status)
}

pub(crate) fn inventory(data: &Value) -> Vec<FluxInventoryResource> {
    inventory_rows(inventory_entries(data.get("status")))
}

fn inventory_entries(status: Option<&Value>) -> &[Value] {
    status
        .and_then(|status| status.get("inventory")?.get("entries")?.as_array())
        .map_or(&[], Vec::as_slice)
}

fn inventory_rows(entries: &[Value]) -> Vec<FluxInventoryResource> {
    entries
        .iter()
        .take(MAX_FLUX_INVENTORY_ENTRIES)
        .filter_map(|entry| {
            let id = entry.get("id").and_then(Value::as_str)?.trim();
            (!id.is_empty()).then(|| FluxInventoryResource {
                id: id.to_string(),
                version: entry
                    .get("v")
                    .or_else(|| entry.get("version"))
                    .and_then(Value::as_str)
                    .map(str::to_string),
            })
        })
        .collect()
}

fn inventory_partial(entries: &[Value]) -> bool {
    entries.len() > MAX_FLUX_INVENTORY_ENTRIES
}

fn flux_summary(
    cluster_context: &str,
    kind: &Arc<FluxResourceKind>,
    object: &DynamicObject,
) -> FluxResourceSummary {
    // The row and its delivery facts share one copy of the object's identity.
    let (delivery, identity) = crate::commands::delivery::list_facts::flux_object(
        DeliveryObjectRef {
            cluster: cluster_context.to_string(),
            api_version: Some(kind.api_version.clone()),
            kind: kind.kind.clone(),
            namespace: object.metadata.namespace.clone(),
            name: object.metadata.name.clone().unwrap_or_default(),
            uid: object.metadata.uid.clone(),
        },
        object,
    );
    let status = object.data.get("status");
    let ready = ready_condition(status);
    let ready_text = |field| ready?.get(field)?.as_str();
    let spec = object.data.get("spec");
    let source_ref = spec.and_then(|spec| spec.get("sourceRef"));
    let source = |field| Some(source_ref?.get(field)?.as_str()?.to_string());
    let entries = inventory_entries(status);
    let ready_status = ready_text("status");
    let suspended = spec
        .and_then(|spec| spec.get("suspend"))
        .and_then(Value::as_bool);
    FluxResourceSummary {
        cluster: identity.cluster,
        name: identity.name,
        namespace: identity.namespace,
        age: object_age(&object.metadata),
        created_at: k8s_creation_timestamp_to_rfc3339(&object.metadata.creation_timestamp),
        health_assessment: flux_health_assessment(ready_status, suspended == Some(true)),
        ready_status: ready_status.map(str::to_string),
        suspended,
        source_kind: source("kind"),
        source_name: source("name"),
        source_namespace: source("namespace"),
        interval: spec
            .and_then(|spec| spec.get("interval"))
            .and_then(Value::as_str)
            .map(str::to_string),
        last_applied_revision: status_revision(status, "lastAppliedRevision"),
        last_attempted_revision: status_revision(status, "lastAttemptedRevision"),
        artifact_revision: status_revision(
            status.and_then(|status| status.get("artifact")),
            "revision",
        ),
        ready_reason: non_empty_string(ready.and_then(|ready| ready.get("reason"))),
        message: ready_text("message")
            .map(|message| notification_text(&kind.group, &kind.kind, message.to_string())),
        inventory: inventory_rows(entries),
        inventory_partial: inventory_partial(entries),
        uid: identity.uid,
        delivery,
        resource_kind: Arc::clone(kind),
    }
}

#[cfg(feature = "bench-support")]
pub fn benchmark_flux_summary(
    cluster_context: &str,
    resource_kind: &Arc<FluxResourceKind>,
    object: &DynamicObject,
) -> FluxResourceSummary {
    flux_summary(cluster_context, resource_kind, object)
}

/// A suspended object keeps its last Ready report as evidence, but that classifies nothing.
fn flux_health_assessment(ready_status: Option<&str>, suspended: bool) -> HealthAssessment {
    // Almost every row has one of these four, so they all share four allocations.
    static READY: LazyLock<HealthAssessment> = LazyLock::new(|| assess_ready(Some("True"), false));
    static NOT_READY: LazyLock<HealthAssessment> =
        LazyLock::new(|| assess_ready(Some("False"), false));
    static HELD_READY: LazyLock<HealthAssessment> =
        LazyLock::new(|| assess_ready(Some("True"), true));
    static HELD_NOT_READY: LazyLock<HealthAssessment> =
        LazyLock::new(|| assess_ready(Some("False"), true));
    match (ready_status, suspended) {
        (Some("True"), false) => READY.clone(),
        (Some("False"), false) => NOT_READY.clone(),
        (Some("True"), true) => HELD_READY.clone(),
        (Some("False"), true) => HELD_NOT_READY.clone(),
        (other, _) => assess_ready(other, suspended),
    }
}

fn assess_ready(ready_status: Option<&str>, suspended: bool) -> HealthAssessment {
    let evidence = ready_status
        .map(|status| HealthAssessmentEvidence {
            source: HealthAssessmentSource::Kubernetes,
            raw: Value::String(status.to_string()),
            state: Some(match status {
                "True" => HealthAssessmentState::Healthy,
                "False" => HealthAssessmentState::Degraded,
                _ => HealthAssessmentState::Unknown,
            }),
            current: !suspended,
            reason: format!("Flux Ready condition is {status}"),
        })
        .into_iter()
        .chain(suspended.then(|| suspension_evidence(json!({ "suspend": true }))))
        .collect();
    evaluate_health(HealthAssessmentInput {
        recognized_semantics: true,
        provider_available: true,
        evidence,
    })
}

// Each revision fact has exactly one source field. Do not fall back between them:
// `artifact.revision` is the source's current artifact, not an applied revision.
fn non_empty_string(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
        .map(str::to_string)
}

fn status_revision(parent: Option<&Value>, field: &str) -> Option<String> {
    non_empty_string(parent?.get(field))
}

#[cfg(test)]
#[path = "revision_tests.rs"]
mod revision_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_flux_kinds_preserve_discovered_api_identity() {
        let resources = vec![
            ApiResource {
                group: "source.toolkit.fluxcd.io".into(),
                version: "v1beta2".into(),
                api_version: "source.toolkit.fluxcd.io/v1beta2".into(),
                kind: "GitRepository".into(),
                plural: "gitrepositories-v1beta2".into(),
            },
            ApiResource {
                group: "example.com".into(),
                version: "v1".into(),
                api_version: "example.com/v1".into(),
                kind: "Unknown".into(),
                plural: "unknowns".into(),
            },
        ];

        let installed = installed_flux_kinds_from_resources(&resources);
        assert_eq!(installed.len(), 1);
        assert_eq!(
            installed[0],
            FluxResourceKind {
                group: "source.toolkit.fluxcd.io".into(),
                version: "v1beta2".into(),
                api_version: "source.toolkit.fluxcd.io/v1beta2".into(),
                kind: "GitRepository".into(),
                plural: "gitrepositories-v1beta2".into(),
                namespaced: true,
                category: "Sources".into(),
            }
        );
        assert!(same_flux_kind(
            &installed[0],
            &flux_kinds()
                .into_iter()
                .find(|kind| kind.kind == "GitRepository")
                .expect("catalog kind")
        ));
    }

    #[test]
    fn extracts_ready_status_and_inventory_entries() {
        let data = json!({
            "status": {
                "conditions": [
                    { "type": "Ready", "status": "True", "message": "Applied revision main@sha1:abc" }
                ],
                "inventory": {
                    "entries": [
                        { "id": "default_api_apps_Deployment", "v": "v1" }
                    ]
                }
            }
        });

        let ready = ready_condition(data.get("status")).expect("Ready condition");
        assert_eq!(ready["status"], "True");
        assert_eq!(ready["message"], "Applied revision main@sha1:abc");
        assert_eq!(inventory(&data).len(), 1);
        assert!(!inventory_partial(inventory_entries(data.get("status"))));
    }

    #[test]
    fn classifies_flux_ready_condition_as_kubernetes_health_evidence() {
        let healthy = flux_health_assessment(Some("True"), false);
        let degraded = flux_health_assessment(Some("False"), false);
        let unknown = flux_health_assessment(None, false);

        assert_eq!(healthy.state, HealthAssessmentState::Healthy);
        assert_eq!(degraded.state, HealthAssessmentState::Degraded);
        assert_eq!(unknown.state, HealthAssessmentState::Unknown);
        assert_eq!(
            healthy.winning_sources,
            vec![HealthAssessmentSource::Kubernetes]
        );
    }

    #[test]
    fn reports_bounded_inventory_as_partial() {
        let entries = (0..=MAX_FLUX_INVENTORY_ENTRIES)
            .map(|index| json!({ "id": format!("default_resource-{index}__ConfigMap") }))
            .collect::<Vec<_>>();
        let data = json!({ "status": { "inventory": { "entries": entries } } });
        let object: DynamicObject = serde_json::from_value(json!({
            "apiVersion": "kustomize.toolkit.fluxcd.io/v1",
            "kind": "Kustomization",
            "metadata": { "name": "apps", "namespace": "flux-system" },
            "status": data["status"].clone()
        }))
        .expect("dynamic object");

        assert_eq!(inventory(&data).len(), MAX_FLUX_INVENTORY_ENTRIES);
        assert!(inventory_partial(inventory_entries(data.get("status"))));
        assert_eq!(
            bounded_status(&object)
                .and_then(|status| status.pointer("/inventory/entries").cloned())
                .and_then(|entries| entries.as_array().map(Vec::len)),
            Some(MAX_FLUX_INVENTORY_ENTRIES)
        );
    }
}
