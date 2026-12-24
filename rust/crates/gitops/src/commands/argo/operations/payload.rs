use super::super::transport::{application_api_path, resource_actions_path};
use crate::models::{AppError, AppErrorKind, ArgoApplicationRef, ArgoOperationRequest};
use serde_json::{Map, Value, json};

pub(super) fn application_path(
    app: &ArgoApplicationRef,
    segments: &[&str],
    refresh: Option<&str>,
) -> String {
    application_api_path(
        &app.name,
        segments,
        &[
            ("appNamespace", app.namespace.as_deref()),
            ("project", app.project.as_deref()),
            ("refresh", refresh),
        ],
    )
}
fn identity(resource: &crate::models::ArgoManagedResource) -> Value {
    json!({"group": resource.group, "kind": resource.kind, "namespace": resource.namespace, "name": resource.name})
}
/// The sync a review resolved, in the Argo CD API's field names and without the Application it is
/// for. Building one here instead would submit options nobody reviewed.
fn reviewed_sync(request: &ArgoOperationRequest) -> Result<Map<String, Value>, AppError> {
    request
        .sync_payload
        .as_ref()
        .and_then(Value::as_object)
        .cloned()
        .ok_or_else(|| {
            AppError::new(
                "operation review has no sync settings",
                AppErrorKind::ArgoOperationUnavailable,
            )
        })
}
/// Argo CD reads a sync only from its body. Without the namespace there, it looks for the
/// Application in its own namespace.
fn connected_sync_payload(request: &ArgoOperationRequest) -> Result<Value, AppError> {
    let mut body = reviewed_sync(request)?;
    body.insert("appNamespace".into(), json!(request.application.namespace));
    body.insert("project".into(), json!(request.application.project));
    if let Some(revisions) = body.get("revisions").and_then(Value::as_array) {
        // Argo CD ignores revisions that name no source position, and positions start at 1.
        let positions = (1..=revisions.len()).collect::<Vec<_>>();
        body.insert("sourcePositions".into(), json!(positions));
    }
    Ok(Value::Object(body))
}
pub(super) fn connected_payload(request: &ArgoOperationRequest) -> Result<Value, AppError> {
    if matches!(request.action.as_str(), "sync" | "retry") {
        return connected_sync_payload(request);
    }
    Ok(match request.action.as_str() {
        "rollback" => {
            json!({"name":request.application.name,"appNamespace":request.application.namespace,"project":request.application.project,"id":request.history_id,"prune":request.prune,"dryRun":request.dry_run})
        }
        "resourceAction" => {
            let mut parameters = request
                .resource_action_parameters
                .as_ref()
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
                .filter_map(|(name, value)| value.as_str().map(|value| (name, value)))
                .collect::<Vec<_>>();
            parameters.sort_unstable_by_key(|(name, _)| *name);
            let parameters = parameters
                .into_iter()
                .map(|(name, value)| json!({"name":name,"value":value}))
                .collect::<Vec<_>>();
            json!({"appNamespace":request.application.namespace,"project":request.application.project,"group":request.resources[0].group,"version":request.resources[0].version,"kind":request.resources[0].kind,"namespace":request.resources[0].namespace,"resourceName":request.resources[0].name,"action":request.resource_action,"resourceActionParameters":parameters})
        }
        _ => json!({}),
    })
}
/// The same sync as `operation.sync` of the Application itself.
pub(super) fn kubernetes_sync_payload(request: &ArgoOperationRequest) -> Result<Value, AppError> {
    let mut value = reviewed_sync(request)?;
    let options = value
        .remove("syncOptions")
        .and_then(|value| value.get("items").and_then(Value::as_array).cloned())
        .unwrap_or_default();
    if let Some(strategy) = value.remove("strategy") {
        value.insert("syncStrategy".into(), strategy);
    }
    value.insert("syncOptions".into(), Value::Array(options));
    Ok(Value::Object(value))
}
pub(super) fn resource_action_path(request: &ArgoOperationRequest) -> String {
    resource_actions_path(&request.application, &request.resources[0])
}
/// `sync_options` replaces the Application's own options in Argo CD, even when empty, so `None`
/// leaves the field out.
pub(super) fn sync_payload(
    request: &ArgoOperationRequest,
    sync_options: Option<&[String]>,
) -> Value {
    let mut payload = json!({"revision":request.revision,"resources":request.resources.iter().map(identity).collect::<Vec<_>>(),"prune":request.prune,"dryRun":request.dry_run});
    if let Some(options) = sync_options {
        payload["syncOptions"] = json!({ "items": options });
    }
    payload
}
