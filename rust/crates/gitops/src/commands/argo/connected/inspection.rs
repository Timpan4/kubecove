use super::super::transport::redact_secret_fields;
use crate::commands::helpers::{YamlBudget, check_yaml, normalize_k8s_yaml_value};
use crate::models::AppErrorKind;
use crate::models::{
    AppError, ArgoApplicationHistory, ArgoApplicationInspector, ArgoApplicationRef,
    ArgoManagedResource, ArgoResourceComparison, YamlViewMode,
};
use kube::core::DynamicObject;
use serde_json::Value;

fn text(object: &Value, field: &str) -> Option<String> {
    object.get(field).and_then(Value::as_str).map(str::to_owned)
}
pub(crate) fn managed_resource(value: &Value) -> ArgoManagedResource {
    ArgoManagedResource {
        group: text(value, "group"),
        version: text(value, "version"),
        kind: text(value, "kind"),
        namespace: text(value, "namespace"),
        name: text(value, "name"),
        status: text(value, "status"),
        health: value.get("health").and_then(|v| text(v, "status")),
        hook: value.get("hook").and_then(Value::as_bool),
        requires_pruning: value.get("requiresPruning").and_then(Value::as_bool),
        target_state: None,
        live_state: None,
    }
}
fn redacted_state(value: Value) -> Value {
    let mut state = match value {
        Value::String(text) => {
            serde_json::from_str::<Value>(&text)
                .ok()
                // A JSON string literal is still unstructured text, so it takes the text path below.
                .filter(|parsed| !parsed.is_string())
                .or_else(|| {
                    // Aliases can make a small text expand to gigabytes. Text without a `*` has none,
                    // so it is read only once.
                    if text.contains('*') {
                        check_yaml(&text, &mut YamlBudget::default()).ok()?;
                    }
                    serde_yaml::from_str::<Value>(&text)
                        .ok()
                        .filter(|parsed| parsed.is_object() || parsed.is_array())
                })
                .unwrap_or_else(|| {
                    // Unparseable text cannot be redacted structurally; withhold it if it may be a Secret.
                    if text.contains("Secret") {
                        Value::String("[REDACTED]".into())
                    } else {
                        Value::String(text)
                    }
                })
        }
        value => value,
    };
    redact_secret_fields(&mut state);
    state
}
/// Desired and normalized live documents feed the Argo diff, which always uses apply-clean
/// YAML regardless of the YAML view setting. Raw live state keeps server fields for the Live view.
fn apply_clean_state(mut state: Value) -> Value {
    normalize_k8s_yaml_value(&mut state, YamlViewMode::ApplyClean);
    state
}
fn history(value: &Value) -> ArgoApplicationHistory {
    ArgoApplicationHistory {
        id: value.get("id").and_then(Value::as_i64),
        revision: text(value, "revision"),
        revisions: value
            .get("revisions")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        deployed_at: text(value, "deployedAt"),
        initiated_by: value.get("initiatedBy").and_then(|v| text(v, "username")),
        source: value.get("source").cloned(),
        sources: value
            .get("sources")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
    }
}

fn inspector_from_application(
    application: &mut DynamicObject,
) -> Result<ArgoApplicationInspector, AppError> {
    let data = application
        .data
        .as_object_mut()
        .ok_or_else(|| AppError::new("invalid Application data", AppErrorKind::Serialization))?;
    let status = data.remove("status");
    let source = status.as_ref();
    let resources: Vec<_> = source
        .and_then(|value| value.get("resources"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(managed_resource)
        .collect();
    Ok(ArgoApplicationInspector {
        refresh_requested: application
            .metadata
            .annotations
            .as_ref()
            .and_then(|annotations| annotations.get("argocd.argoproj.io/refresh"))
            .cloned(),
        operation_requested: data.get("operation").is_some_and(|value| !value.is_null()),
        application: ArgoApplicationRef {
            name: application.metadata.name.clone().unwrap_or_default(),
            namespace: application.metadata.namespace.clone(),
            project: data.get("spec").and_then(|value| text(value, "project")),
            resource_version: application.metadata.resource_version.clone(),
            uid: application.metadata.uid.clone(),
            api_version: application
                .types
                .as_ref()
                .map(|types| types.api_version.clone()),
            context: None,
            workspace_id: None,
        },
        history: source
            .and_then(|value| value.get("history"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(history)
            .collect(),
        comparisons: resources
            .iter()
            .cloned()
            .map(kubernetes_comparison)
            .collect(),
        resources,
        conditions: source
            .and_then(|value| value.get("conditions"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
        operation_state: source
            .and_then(|value| value.get("operationState"))
            .cloned(),
        status,
        connected: false,
        transport: "kubernetes".into(),
        provenance: "kubernetes-status-no-diff".into(),
        connected_fallback: None,
    })
}

pub(crate) fn kubernetes_selected_comparison(
    application: &DynamicObject,
    requested: &ArgoManagedResource,
) -> Result<ArgoResourceComparison, AppError> {
    let data = application
        .data
        .as_object()
        .ok_or_else(|| AppError::new("invalid Application data", AppErrorKind::Serialization))?;
    let resource = data
        .get("status")
        .and_then(|status| status.get("resources"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|candidate| {
            let field = |key| candidate.get(key).and_then(Value::as_str);
            field("group") == requested.group.as_deref()
                && field("version") == requested.version.as_deref()
                && field("kind") == requested.kind.as_deref()
                && field("namespace") == requested.namespace.as_deref()
                && field("name") == requested.name.as_deref()
        })
        .ok_or_else(|| AppError::new("managed resource not found", AppErrorKind::NotFound))?;
    Ok(kubernetes_comparison(managed_resource(resource)))
}

fn kubernetes_comparison(resource: ArgoManagedResource) -> ArgoResourceComparison {
    ArgoResourceComparison {
        resource,
        exact: Some(false),
        provenance: Some("kubernetes-status-no-diff".into()),
        ..Default::default()
    }
}

pub(crate) fn connected_comparison(value: &mut Value) -> ArgoResourceComparison {
    let resource = managed_resource(value);
    let modified = value.get("modified").and_then(Value::as_bool);
    let is_secret = resource.kind.as_deref() == Some("Secret");
    // Unstructured Secret state cannot be redacted field by field, so it is withheld whole.
    let mut take_state = |key: &str| match value.get_mut(key).map(Value::take).map(redacted_state) {
        Some(Value::String(_)) if is_secret => Some(Value::String("[REDACTED]".into())),
        other => other,
    };
    let live_state = take_state("liveState");
    ArgoResourceComparison {
        resource,
        target_state: take_state("targetState").map(apply_clean_state),
        // Without Argo's normalized live state, the diff falls back to cleaned raw live state.
        normalized_live_state: take_state("normalizedLiveState")
            .filter(|state| !state.is_null())
            .or_else(|| live_state.clone())
            .map(apply_clean_state),
        live_state,
        predicted_live_state: take_state("predictedLiveState"),
        modified,
        exact: Some(true),
        provenance: Some("argocd-managed-resource".into()),
        ..Default::default()
    }
}

/// Without `managed`, resources come from the Application status and each comparison
/// is read when its resource is selected.
pub(super) fn connected_inspector(
    application: ArgoApplicationRef,
    mut response: Value,
    managed: Option<Value>,
) -> ArgoApplicationInspector {
    redact_secret_fields(&mut response);
    let status = response
        .as_object_mut()
        .and_then(|data| data.remove("status"));
    let (resources, comparisons) = match managed {
        Some(mut managed) => {
            redact_secret_fields(&mut managed);
            let field = if managed.get("items").is_some() {
                "items"
            } else {
                "managedResources"
            };
            let comparisons: Vec<_> = managed
                .get_mut(field)
                .and_then(Value::as_array_mut)
                .into_iter()
                .flatten()
                .map(connected_comparison)
                .collect();
            let resources = comparisons
                .iter()
                .map(|comparison| comparison.resource.clone())
                .collect();
            (resources, comparisons)
        }
        None => (
            status
                .as_ref()
                .and_then(|value| value.get("resources"))
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(managed_resource)
                .collect(),
            Vec::new(),
        ),
    };
    ArgoApplicationInspector {
        refresh_requested: response
            .pointer("/metadata/annotations/argocd.argoproj.io~1refresh")
            .and_then(Value::as_str)
            .map(str::to_owned),
        operation_requested: response
            .get("operation")
            .is_some_and(|value| !value.is_null()),
        application: ArgoApplicationRef {
            resource_version: response
                .pointer("/metadata/resourceVersion")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or(application.resource_version),
            uid: response
                .pointer("/metadata/uid")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or(application.uid),
            api_version: response
                .get("apiVersion")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or(application.api_version),
            context: application.context,
            workspace_id: application.workspace_id,
            ..application
        },
        history: status
            .as_ref()
            .and_then(|value| value.get("history"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(history)
            .collect(),
        resources,
        comparisons,
        conditions: status
            .as_ref()
            .and_then(|value| value.get("conditions"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
        operation_state: status
            .as_ref()
            .and_then(|value| value.get("operationState"))
            .cloned(),
        status,
        connected: true,
        transport: "connected".into(),
        provenance: "argocd-api".into(),
        connected_fallback: None,
    }
}

#[cfg(feature = "bench-support")]
pub fn benchmark_connected_inspector(
    application: ArgoApplicationRef,
    response: Value,
    managed: Value,
) -> ArgoApplicationInspector {
    connected_inspector(application, response, Some(managed))
}

#[cfg(feature = "bench-support")]
pub fn benchmark_kubernetes_inspector(
    object: DynamicObject,
    cluster_context: &str,
    application: &ArgoApplicationRef,
) -> Result<ArgoApplicationInspector, AppError> {
    kubernetes_inspector_from_object(object, cluster_context, application.workspace_id.clone())
}

/// Builds the Kubernetes-only inspector after removing Secret fields from the Application.
pub(crate) fn kubernetes_inspector_from_object(
    mut object: DynamicObject,
    cluster_context: &str,
    workspace_id: Option<String>,
) -> Result<ArgoApplicationInspector, AppError> {
    redact_secret_fields(&mut object.data);
    let mut inspector = inspector_from_application(&mut object)?;
    inspector.application.context = Some(cluster_context.to_string());
    inspector.application.workspace_id = workspace_id;
    Ok(inspector)
}

#[cfg(test)]
mod tests;
