use super::super::ArgoConnectionStore;
use super::super::applications::application_api_resource;
use super::super::connected::{ConnectedArgo, api_get};
use super::super::scope::scoped_connection;
use super::super::transport::safe_message;
use super::evidence::{active_operation, ensure_no_operation, recorded_sync};
use super::payload::{application_path, sync_payload};
use super::source::{
    application_sync_options, refuse_automated_override, refuse_ignored_revision,
    verify_recorded_sources,
};
use crate::commands::ClusterAccess;
use crate::models::AppErrorKind;
use crate::models::{
    AppError, ArgoActiveOperation, ArgoApplicationRef, ArgoOperationRequest, ArgoRecordedSync,
};
use kube::{Client, api::Api, core::DynamicObject};
use serde_json::{Value, json};
use std::sync::Arc;

pub(super) fn required_cluster_context(request: &ArgoOperationRequest) -> Result<&str, AppError> {
    request.cluster_context.as_deref().ok_or_else(|| {
        AppError::new(
            "clusterContext required",
            AppErrorKind::ArgoOperationUnavailable,
        )
    })
}

/// The live connection an operation names, checked against the request's cluster and the
/// given workspace.
pub(super) fn request_connection(
    store: &ArgoConnectionStore,
    access: &ClusterAccess,
    request: &ArgoOperationRequest,
    workspace_id: Option<&str>,
) -> Result<Arc<ConnectedArgo>, AppError> {
    scoped_connection(
        store,
        request.connection_id.as_deref().ok_or_else(|| {
            AppError::new("Argo CD connection required", AppErrorKind::ArgoConnection)
        })?,
        required_cluster_context(request)?,
        workspace_id,
        access.source_key(),
    )
}

/// A request bound to the live Application, with the evidence its review shows.
pub(super) struct ResolvedOperation {
    pub(super) request: ArgoOperationRequest,
    pub(super) connection_generation: Option<String>,
    pub(super) connection_instance_id: Option<String>,
    /// Every option the sync runs with, for the review to show.
    pub(super) sync_options: Option<Vec<String>>,
    pub(super) recorded_sync: Option<ArgoRecordedSync>,
    pub(super) active_operation: Option<ArgoActiveOperation>,
}

pub(super) async fn resolve_request(
    store: &ArgoConnectionStore,
    access: &ClusterAccess,
    kubernetes: Option<&Client>,
    request: &ArgoOperationRequest,
) -> Result<ResolvedOperation, AppError> {
    let mut resolved = ResolvedOperation {
        request: request.clone(),
        connection_generation: None,
        connection_instance_id: None,
        sync_options: None,
        recorded_sync: None,
        active_operation: None,
    };
    // Only the live Application names the operation a review is about.
    resolved.request.expected_operation_started_at = None;
    let application = if request.transport == "connected" {
        let connection = request_connection(
            store,
            access,
            request,
            request.application.workspace_id.as_deref(),
        )?;
        let value = api_get(
            &connection,
            &application_path(&request.application, &[], None),
        )
        .await?;
        resolved.request.application = connected_application(request, &value, &connection);
        resolved
            .request
            .cluster_context
            .clone_from(&connection.profile.cluster_context);
        resolved.connection_generation = Some(connection.generation.clone());
        resolved.connection_instance_id = Some(connection.instance_id.clone());
        Some(value)
    } else if let Some(client) = kubernetes
        && matches!(request.action.as_str(), "sync" | "retry")
    {
        Some(kubernetes_application(client, request).await?)
    } else {
        None
    };
    match (request.action.as_str(), application) {
        ("sync", Some(application)) => {
            ensure_no_operation(&application)?;
            resolved.sync_options = Some(resolve_sync(&mut resolved.request, &application)?);
        }
        ("retry", Some(application)) => {
            let (recorded, sync) = recorded_sync(&application)?;
            refuse_forced_retry(&recorded)?;
            resolved.request = recorded_retry(&resolved.request, &application, sync)?;
            resolved.request.expected_operation_started_at = Some(recorded.started_at.clone());
            resolved.recorded_sync = Some(recorded);
            resolved.sync_options = Some(payload_options(&resolved.request));
        }
        ("rollback", Some(application)) => {
            ensure_no_operation(&application)?;
            // The server runs a rollback with the Application's own options.
            resolved.sync_options = Some(application_sync_options(&application));
        }
        ("terminate", Some(application)) => {
            let active = active_operation(&application)?;
            resolved.request.expected_operation_started_at = Some(active.started_at.clone());
            resolved.active_operation = Some(active);
        }
        _ => {}
    }
    Ok(resolved)
}

/// A forced sync deletes and recreates resources, and with `Replace=true` every one of them.
/// `KubeCove` never starts one.
fn refuse_forced_retry(recorded: &ArgoRecordedSync) -> Result<(), AppError> {
    if recorded.force && !recorded.dry_run {
        return Err(AppError::new(
            "the recorded sync was forced, which can delete and recreate its resources. Review a new sync instead",
            AppErrorKind::ArgoOperationUnavailable,
        ));
    }
    Ok(())
}

const REPLACE: &str = "Replace=true";

/// Resolves what a sync submits, and returns every option it runs with.
pub(super) fn resolve_sync(
    request: &mut ArgoOperationRequest,
    application: &Value,
) -> Result<Vec<String>, AppError> {
    refuse_ignored_revision(application, request.revision.as_deref())?;
    let mut options = application_sync_options(application);
    if request.replace == Some(true) && !options.iter().any(|option| option == REPLACE) {
        options.push(REPLACE.into());
    }
    // The server fills in the Application's options. A patched operation has only its own.
    let explicit = request.transport == "kubernetes" || request.replace == Some(true);
    request.sync_payload = Some(sync_payload(request, explicit.then_some(&options[..])));
    Ok(options)
}

fn payload_options(request: &ArgoOperationRequest) -> Vec<String> {
    request
        .sync_payload
        .as_ref()
        .and_then(|payload| payload.pointer("/syncOptions/items"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

fn connected_application(
    request: &ArgoOperationRequest,
    value: &Value,
    connection: &ConnectedArgo,
) -> ArgoApplicationRef {
    let metadata = value.get("metadata").unwrap_or(value);
    let text = |field: &str| {
        metadata
            .get(field)
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    let mut application = request.application.clone();
    if let Some(name) = text("name") {
        application.name = name;
    }
    application.namespace = text("namespace");
    application.project = value
        .pointer("/spec/project")
        .and_then(Value::as_str)
        .map(str::to_owned);
    application.uid = text("uid");
    application.resource_version = text("resourceVersion");
    application
        .workspace_id
        .clone_from(&connection.profile.workspace_id);
    application
}

async fn kubernetes_application(
    client: &Client,
    request: &ArgoOperationRequest,
) -> Result<Value, AppError> {
    let resource = application_api_resource(client).await?;
    let namespace = request.application.namespace.as_deref().ok_or_else(|| {
        AppError::new(
            "application namespace required",
            AppErrorKind::ArgoOperationUnavailable,
        )
    })?;
    let application = Api::<DynamicObject>::namespaced_with(client.clone(), namespace, &resource)
        .get(&request.application.name)
        .await?;
    Ok(application.data)
}

pub(super) fn recorded_retry(
    request: &ArgoOperationRequest,
    application: &Value,
    sync: &Value,
) -> Result<ArgoOperationRequest, AppError> {
    let mut resolved = request.clone();
    resolved.revision = sync
        .get("revision")
        .and_then(Value::as_str)
        .map(str::to_owned);
    resolved.prune = sync.get("prune").and_then(Value::as_bool);
    resolved.dry_run = sync.get("dryRun").and_then(Value::as_bool);
    resolved.resources = sync
        .get("resources")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|item| crate::models::ArgoManagedResource {
            group: item.get("group").and_then(Value::as_str).map(str::to_owned),
            kind: item.get("kind").and_then(Value::as_str).map(str::to_owned),
            namespace: item
                .get("namespace")
                .and_then(Value::as_str)
                .map(str::to_owned),
            name: item.get("name").and_then(Value::as_str).map(str::to_owned),
            ..Default::default()
        })
        .collect();
    let payload = recorded_sync_payload(application, sync)?;
    if request.transport == "connected" {
        refuse_automated_override(application, &payload)?;
    }
    resolved.sync_payload = Some(payload);
    let options = payload_options(&resolved);
    resolved.replace = Some(options.iter().any(|option| option == REPLACE));
    Ok(resolved)
}

pub(super) fn recorded_sync_payload(application: &Value, sync: &Value) -> Result<Value, AppError> {
    let mut payload = sync.as_object().cloned().ok_or_else(|| {
        AppError::new(
            "recorded sync operation is invalid",
            AppErrorKind::ArgoOperationUnavailable,
        )
    })?;
    let unsupported: Vec<&str> = payload
        .keys()
        .map(String::as_str)
        .filter(|key| {
            !matches!(
                *key,
                "revision"
                    | "revisions"
                    | "source"
                    | "sources"
                    | "prune"
                    | "dryRun"
                    | "syncOptions"
                    | "resources"
                    | "syncStrategy"
                    | "strategy"
            )
        })
        .collect();
    if !unsupported.is_empty() {
        return Err(AppError::new(
            format!(
                "recorded sync operation has unsupported fields: {}",
                safe_message(&unsupported.join(", "))
            ),
            AppErrorKind::ArgoOperationUnavailable,
        ));
    }
    verify_recorded_sources(application, sync)?;
    // The current spec has the same sources, and neither transport's sync needs them named.
    payload.remove("source");
    payload.remove("sources");
    if payload
        .get("revisions")
        .and_then(Value::as_array)
        .is_none_or(Vec::is_empty)
    {
        payload.remove("revisions");
    }
    let resources = match payload.remove("resources") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(resources)) => resources,
        Some(_) => {
            return Err(AppError::new(
                "recorded sync resources are invalid",
                AppErrorKind::ArgoOperationUnavailable,
            ));
        }
    }
    .into_iter()
    .map(|resource| {
        let resource = resource.as_object().ok_or_else(|| {
            AppError::new(
                "recorded sync resource is invalid",
                AppErrorKind::ArgoOperationUnavailable,
            )
        })?;
        if resource.keys().any(|key| {
            !matches!(
                key.as_str(),
                "group" | "version" | "kind" | "namespace" | "name"
            )
        }) {
            return Err(AppError::new(
                "recorded sync resource has unsupported fields",
                AppErrorKind::ArgoOperationUnavailable,
            ));
        }
        if resource.values().any(|value| !value.is_string()) {
            return Err(AppError::new(
                "recorded sync resource fields are invalid",
                AppErrorKind::ArgoOperationUnavailable,
            ));
        }
        let mut selector = serde_json::Map::new();
        for key in ["group", "kind", "namespace", "name"] {
            if let Some(value) = resource.get(key) {
                selector.insert(key.into(), value.clone());
            }
        }
        Ok(Value::Object(selector))
    })
    .collect::<Result<Vec<_>, AppError>>()?;
    let options = match payload.remove("syncOptions") {
        None => Vec::new(),
        Some(Value::Array(options)) => options,
        Some(Value::Object(mut options)) if options.len() == 1 && options.contains_key("items") => {
            options
                .remove("items")
                .and_then(|items| items.as_array().cloned())
                .ok_or_else(|| {
                    AppError::new(
                        "recorded sync options are invalid",
                        AppErrorKind::ArgoOperationUnavailable,
                    )
                })?
        }
        Some(_) => {
            return Err(AppError::new(
                "recorded sync options are invalid",
                AppErrorKind::ArgoOperationUnavailable,
            ));
        }
    };
    if options.iter().any(|option| !option.is_string()) {
        return Err(AppError::new(
            "recorded sync option is invalid",
            AppErrorKind::ArgoOperationUnavailable,
        ));
    }
    let strategy = payload
        .remove("syncStrategy")
        .or_else(|| payload.remove("strategy"));
    payload.insert("resources".into(), Value::Array(resources));
    payload.insert("syncOptions".into(), json!({"items": options}));
    if let Some(strategy) = strategy {
        payload.insert("strategy".into(), strategy);
    }
    Ok(Value::Object(payload))
}
