use super::details::PreparedResourceDetails;
use crate::commands::helpers::{
    list_params, normalize_k8s_yaml_value, serialize_json_value_document,
};
use crate::commands::{
    BackendCancellationRegistry, ClusterAccess, ClusterLiveStore, FiniteRead, diagnostic_field,
};
use crate::models::AppErrorKind;
use crate::models::{
    AppError, DiscoveredResourceKind, ResourceDetailsFull, ResourceSummary, YamlEncoding,
    YamlViewMode,
};
use crate::runtime::State;
use kube::api::{Api, DynamicObject};
#[cfg(feature = "bench-support")]
pub use kubecove_kube::commands::dynamic_projection::dynamic_resource_summaries_at;
pub(crate) use kubecove_kube::commands::dynamic_projection::{
    api_resource_from_discovered, dynamic_resource_summary, dynamic_resource_summary_at,
};
use kubecove_kube::commands::list_projection::DynamicRow;
use kubecove_kube::commands::live_store::{ListSnapshot, ListedResources};
use serde_json::Value;
use std::sync::Arc;

fn dynamic_status_value(data: &Value) -> Option<Value> {
    data.get("status").cloned()
}

fn is_core_v1_secret(resource_kind: &DiscoveredResourceKind) -> bool {
    resource_kind.group.is_empty()
        && resource_kind.version == "v1"
        && resource_kind.plural == "secrets"
}

fn redact_dynamic_secret_fields(value: &mut Value) {
    if let Some(annotation) =
        value.pointer_mut("/metadata/annotations/kubectl.kubernetes.io~1last-applied-configuration")
    {
        *annotation = Value::String("REDACTED".into());
    }
    let Value::Object(root) = value else {
        return;
    };

    for field in ["data", "stringData"] {
        if let Some(Value::Object(values)) = root.get_mut(field) {
            for value in values.values_mut() {
                *value = Value::String("REDACTED".to_string());
            }
        }
    }
}

#[cfg(any(test, feature = "bench-support"))]
pub fn serialize_dynamic_resource_document(
    resource_kind: &DiscoveredResourceKind,
    object: &DynamicObject,
    mode: YamlViewMode,
    encoding: YamlEncoding,
) -> Result<String, AppError> {
    let value = prepare_dynamic_resource_document(resource_kind, object, mode)?;
    serialize_json_value_document(&value, encoding)
}

fn prepare_dynamic_resource_document(
    resource_kind: &DiscoveredResourceKind,
    object: &DynamicObject,
    mode: YamlViewMode,
) -> Result<Value, AppError> {
    let mut value = serde_json::to_value(object)
        .map_err(|e| AppError::new(e.to_string(), AppErrorKind::Serialization).with_source(e))?;
    normalize_k8s_yaml_value(&mut value, mode);
    if is_core_v1_secret(resource_kind) {
        redact_dynamic_secret_fields(&mut value);
    }
    Ok(value)
}

/// The objects of a kind in `namespace`, or in the whole cluster without one or
/// for a cluster-scoped kind.
pub(super) fn dynamic_api(
    client: kube::Client,
    resource_kind: &DiscoveredResourceKind,
    api_resource: &kube::api::ApiResource,
    namespace: Option<&str>,
) -> Api<DynamicObject> {
    match namespace {
        Some(namespace) if resource_kind.namespaced => {
            Api::namespaced_with(client, namespace, api_resource)
        }
        _ => Api::all_with(client, api_resource),
    }
}

pub async fn dynamic_resources_summary_with_labels_from(
    access: &ClusterAccess,
    cluster_context: String,
    resource_kind: DiscoveredResourceKind,
    namespace: Option<String>,
    label_selector: Option<&str>,
) -> Result<ListedResources, AppError> {
    crate::commands::helpers::validate_namespace(namespace.as_deref())?;
    let mut params = list_params();
    if let Some(selector) = label_selector.map(str::trim).filter(|s| !s.is_empty()) {
        params = params.labels(selector);
    }
    let list_client = access.list_client(&cluster_context).await?;
    let client = list_client.client().clone();
    let api_resource = api_resource_from_discovered(&resource_kind)?;
    let api = dynamic_api(client, &resource_kind, &api_resource, namespace.as_deref());

    let objects = list_client.list::<_, DynamicRow>(&api, &params).await?;
    Ok(ListedResources::from_list(objects, |_, object| {
        dynamic_resource_summary(&cluster_context, &resource_kind, &object.into())
    }))
}

pub async fn list_dynamic_resources(
    cluster_context: String,
    resource_kind: DiscoveredResourceKind,
    namespace: Option<String>,
    kubeconfig_env_var: Option<String>,
    live_store: State<'_, ClusterLiveStore>,
) -> Result<Arc<Vec<ResourceSummary>>, AppError> {
    Ok(list_dynamic_resource_snapshot(
        cluster_context,
        resource_kind,
        namespace,
        kubeconfig_env_var,
        live_store,
    )
    .await?
    .rows)
}

/// `list_dynamic_resources` with the version of the list its rows came from,
/// for a native view that starts its watch at that version.
pub async fn list_dynamic_resource_snapshot(
    cluster_context: String,
    resource_kind: DiscoveredResourceKind,
    namespace: Option<String>,
    kubeconfig_env_var: Option<String>,
    live_store: State<'_, ClusterLiveStore>,
) -> Result<ListSnapshot, AppError> {
    FiniteRead::new("list_dynamic_resources")
        .label("context", &cluster_context)
        .label("kind", &resource_kind.kind)
        .label("api_version", &resource_kind.api_version)
        .label("namespace", namespace.as_deref().unwrap_or("<all>"))
        .run(
            async {
                let access = ClusterAccess::resolve(kubeconfig_env_var.as_deref())?
                    .sharing_lists(&live_store);
                live_store
                    .dynamic_resources(
                        access.source_key().to_string(),
                        cluster_context.clone(),
                        resource_kind.clone(),
                        namespace.clone(),
                        {
                            let cluster_context = cluster_context.clone();
                            let resource_kind = resource_kind.clone();
                            let namespace = namespace.clone();
                            let columns_store = live_store.inner().clone();
                            move || async move {
                                super::printer::dynamic_rows_with_columns(
                                    &access,
                                    &columns_store,
                                    cluster_context,
                                    resource_kind,
                                    namespace,
                                )
                                .await
                            }
                        },
                    )
                    .await
            },
            |rows| {
                vec![
                    diagnostic_field("kind", &resource_kind.kind),
                    diagnostic_field("rows", rows.rows.len()),
                ]
            },
        )
        .await
}

pub async fn dynamic_resource_details_from(
    access: &ClusterAccess,
    cluster_context: String,
    resource_kind: DiscoveredResourceKind,
    name: String,
    namespace: Option<String>,
    yaml_view_mode: Option<YamlViewMode>,
    yaml_encoding: Option<YamlEncoding>,
) -> Result<ResourceDetailsFull, AppError> {
    let object = fetch_dynamic_detail_object(
        access,
        &cluster_context,
        &resource_kind,
        &name,
        namespace.as_deref(),
    )
    .await?;
    dynamic_resource_details_from_object(
        cluster_context,
        resource_kind,
        object,
        yaml_view_mode.unwrap_or_default(),
        yaml_encoding.unwrap_or_default(),
    )
}

pub async fn dynamic_resource_details_document_from(
    access: &ClusterAccess,
    cluster_context: &str,
    resource_kind: &DiscoveredResourceKind,
    name: &str,
    namespace: Option<&str>,
) -> Result<PreparedResourceDetails, AppError> {
    let object =
        fetch_dynamic_detail_object(access, cluster_context, resource_kind, name, namespace)
            .await?;
    dynamic_details_from_fetched(
        cluster_context,
        resource_kind,
        object,
        YamlViewMode::Kubectl,
    )
}

async fn fetch_dynamic_detail_object(
    access: &ClusterAccess,
    cluster_context: &str,
    resource_kind: &DiscoveredResourceKind,
    name: &str,
    namespace: Option<&str>,
) -> Result<DynamicObject, AppError> {
    crate::commands::helpers::validate_path_segment(name, "resource name")?;
    crate::commands::helpers::validate_namespace(namespace)?;
    if resource_kind.namespaced && namespace.is_none() {
        return Err(AppError::new(
            format!("namespace required for {}", resource_kind.kind),
            AppErrorKind::Cluster,
        ));
    }

    let client = access.read_client(cluster_context).await?;
    let api_resource = api_resource_from_discovered(resource_kind)?;
    let api: Api<DynamicObject> = if resource_kind.namespaced {
        Api::namespaced_with(
            client,
            namespace.expect("namespaced resource has namespace"),
            &api_resource,
        )
    } else {
        Api::all_with(client, &api_resource)
    };

    api.get(name).await.map_err(AppError::from)
}

pub fn dynamic_resource_details_from_object(
    cluster_context: String,
    resource_kind: DiscoveredResourceKind,
    object: DynamicObject,
    yaml_view_mode: YamlViewMode,
    yaml_encoding: YamlEncoding,
) -> Result<ResourceDetailsFull, AppError> {
    dynamic_details_from_fetched(&cluster_context, &resource_kind, object, yaml_view_mode)?
        .map_document(|document| serialize_json_value_document(&document, yaml_encoding))
        .map(Into::into)
}

pub fn dynamic_details_from_fetched(
    cluster_context: &str,
    resource_kind: &DiscoveredResourceKind,
    mut object: DynamicObject,
    yaml_view_mode: YamlViewMode,
) -> Result<PreparedResourceDetails, AppError> {
    if is_core_v1_secret(resource_kind) {
        crate::commands::helpers::redact_secret_metadata(&mut object.metadata);
    }
    kubecove_kube::commands::flux_catalog::hide_notification_secrets(
        &resource_kind.group,
        &resource_kind.kind,
        &mut object.data,
    );
    let document = prepare_dynamic_resource_document(resource_kind, &object, yaml_view_mode)?;
    let metadata = serde_json::to_value(&object.metadata)
        .map_err(|e| AppError::new(e.to_string(), AppErrorKind::Serialization).with_source(e))?;
    let status = dynamic_status_value(&object.data);
    let summary = dynamic_resource_summary(cluster_context, resource_kind, &object);

    Ok(PreparedResourceDetails {
        summary,
        metadata,
        status,
        document,
    })
}

pub async fn get_dynamic_resource_details(
    cluster_context: String,
    resource_kind: DiscoveredResourceKind,
    name: String,
    namespace: Option<String>,
    kubeconfig_env_var: Option<String>,
    yaml_view_mode: Option<YamlViewMode>,
    yaml_encoding: Option<YamlEncoding>,
    request_id: Option<String>,
    cancel_scope: Option<String>,
    cancellations: State<'_, BackendCancellationRegistry>,
) -> Result<ResourceDetailsFull, AppError> {
    FiniteRead::new("get_dynamic_resource_details")
        .label("context", &cluster_context)
        .label("kind", &resource_kind.kind)
        .label("api_version", &resource_kind.api_version)
        .label("namespace", namespace.as_deref().unwrap_or("<cluster>"))
        .label("name", &name)
        .cancellable(&cancellations, cancel_scope, request_id)
        .run(
            {
                let resource_kind = resource_kind.clone();
                async move {
                    let access = ClusterAccess::resolve(kubeconfig_env_var.as_deref())?;
                    dynamic_resource_details_from(
                        &access,
                        cluster_context,
                        resource_kind,
                        name,
                        namespace,
                        yaml_view_mode,
                        yaml_encoding,
                    )
                    .await
                }
            },
            |details| {
                vec![
                    diagnostic_field("kind", &resource_kind.kind),
                    diagnostic_field("yamlBytes", details.yaml.len()),
                    diagnostic_field("hasStatus", details.status.is_some()),
                ]
            },
        )
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{HealthAssessmentState, ResourceHealth};
    use kube::api::ApiResource;
    use kubecove_kube::commands::dynamic_projection::dynamic_status_from_data;
    use serde_json::json;

    #[test]
    fn discovered_kind_cannot_redirect_the_resource_path() {
        for plural in ["secrets/token?ignored=", "../secrets", "%2e%2e", "pods/log"] {
            let mut kind = widget_kind();
            kind.plural = plural.into();
            assert!(api_resource_from_discovered(&kind).is_err());
        }
    }

    fn widget_kind() -> DiscoveredResourceKind {
        DiscoveredResourceKind {
            group: "example.com".to_string(),
            version: "v1".to_string(),
            api_version: "example.com/v1".to_string(),
            kind: "Widget".to_string(),
            plural: "widgets".to_string(),
            short_names: Vec::new(),
            namespaced: true,
        }
    }

    fn secret_kind() -> DiscoveredResourceKind {
        DiscoveredResourceKind {
            group: String::new(),
            version: "v1".to_string(),
            api_version: "v1".to_string(),
            kind: "Secret".to_string(),
            plural: "secrets".to_string(),
            short_names: Vec::new(),
            namespaced: true,
        }
    }

    #[test]
    fn rejects_invalid_discovered_kind() {
        let mut kind = widget_kind();
        kind.plural = String::new();

        let err = api_resource_from_discovered(&kind).unwrap_err();
        assert_eq!(err.kind, AppErrorKind::Cluster);
        assert_eq!(err.message, "invalid discovered resource kind");
    }

    #[test]
    fn extracts_dynamic_status_from_phase_or_conditions() {
        assert_eq!(
            dynamic_status_from_data(&json!({ "status": { "phase": "Running" } })),
            Some("Running".to_string())
        );
        assert_eq!(
            dynamic_status_from_data(&json!({
                "status": {
                    "conditions": [
                        { "type": "Available", "status": "False" },
                        { "type": "Ready", "status": "True" }
                    ]
                }
            })),
            Some("Ready: True".to_string())
        );
    }

    #[test]
    fn assesses_argocd_application_with_same_argo_contract() {
        let mut resource_kind = widget_kind();
        resource_kind.group = "argoproj.io".to_string();
        resource_kind.api_version = "argoproj.io/v1".to_string();
        resource_kind.plural = "applications".to_string();
        resource_kind.kind = "Application".to_string();
        let api_resource = api_resource_from_discovered(&resource_kind).unwrap();
        let object = DynamicObject::new("payments", &api_resource).data(json!({
            "status": { "health": { "status": "Missing" }, "sync": { "status": "OutOfSync" } }
        }));

        let summary = dynamic_resource_summary("kind-kind", &resource_kind, &object);

        assert_eq!(
            summary.health_assessment.state,
            HealthAssessmentState::Degraded
        );
        assert_eq!(summary.health, ResourceHealth::Degraded);
    }

    #[test]
    fn ignores_unrecognized_dynamic_conditions() {
        let resource_kind = widget_kind();
        let api_resource = api_resource_from_discovered(&resource_kind).unwrap();
        let object = DynamicObject::new("sample-widget", &api_resource).data(json!({
            "status": { "conditions": [{ "type": "ObservedGeneration", "status": "False" }] }
        }));

        assert_eq!(
            dynamic_resource_summary("kind-kind", &resource_kind, &object)
                .health_assessment
                .state,
            HealthAssessmentState::NotEvaluated
        );
    }

    #[test]
    fn redacts_core_v1_secret_dynamic_yaml() {
        const LAST_APPLIED: &str = "kubectl.kubernetes.io/last-applied-configuration";
        const SECRET_B64: &str = "c3VwZXItc2VjcmV0LXBhc3N3b3Jk";
        let resource_kind = secret_kind();
        let api_resource = api_resource_from_discovered(&resource_kind).unwrap();
        let mut object = DynamicObject::new("api-token", &api_resource)
            .within("default")
            .data(json!({
                "data": {
                    "password": SECRET_B64
                },
                "stringData": {
                    "token": "plain-secret"
                },
                "type": "Opaque",
                "extension": {"true": false, "quantity": "10", "count": 10, "optional": null}
            }));
        object.metadata.annotations = Some(std::collections::BTreeMap::from([(
            LAST_APPLIED.to_string(),
            format!(r#"{{"data":{{"password":"{SECRET_B64}"}}}}"#),
        )]));

        let details = dynamic_resource_details_from_object(
            "test".to_string(),
            resource_kind.clone(),
            object.clone(),
            YamlViewMode::Kubectl,
            YamlEncoding::Yaml,
        )
        .unwrap();
        let prepared =
            dynamic_details_from_fetched("test", &resource_kind, object, YamlViewMode::Kubectl)
                .unwrap();
        let parsed: Value = serde_yaml::from_str(&details.yaml).unwrap();
        assert_eq!(parsed, prepared.document);
        assert_eq!(prepared.document["data"]["password"], "REDACTED");
        assert_eq!(prepared.document["stringData"]["token"], "REDACTED");
        assert_eq!(
            prepared.document["metadata"]["annotations"][LAST_APPLIED],
            "REDACTED"
        );
        assert_eq!(
            prepared.document["extension"],
            json!({"true": false, "quantity": "10", "count": 10, "optional": null})
        );
        assert_eq!(prepared.metadata["annotations"][LAST_APPLIED], "REDACTED");
        assert!(!prepared.metadata.to_string().contains(SECRET_B64));
        assert!(!details.yaml.contains(SECRET_B64));
        assert!(!details.yaml.contains("plain-secret"));
    }

    #[test]
    fn audit_secret_endpoint_is_redacted_despite_forged_kind() {
        let mut resource_kind = secret_kind();
        resource_kind.kind = "Widget".into();
        resource_kind.api_version = "example.com/v1".into();
        let object = DynamicObject::new(
            "token",
            &ApiResource::erase::<k8s_openapi::api::core::v1::Secret>(&()),
        )
        .data(json!({"data":{"password":"sensitive"}}));
        let yaml = serialize_dynamic_resource_document(
            &resource_kind,
            &object,
            YamlViewMode::Kubectl,
            YamlEncoding::Yaml,
        )
        .unwrap();
        assert!(!yaml.contains("sensitive"));
    }
}
