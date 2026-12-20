mod normalize;
#[cfg(test)]
mod tests;

use self::normalize::normalized_document;
use super::resource_details_document_from;
use crate::commands::{
    BackendCancellationRegistry,
    builtin_kinds::builtin_kind,
    helpers::{validate_namespace, validate_path_segment},
};
use crate::commands::{ClusterAccess, FiniteRead, diagnostic_field};
use crate::models::{AppError, AppErrorKind, ResourceCompareSide};
use crate::runtime::State;
use chrono::{SecondsFormat, Utc};
use serde_json::Value;

/// Rejects Secrets before kubeconfig resolution or any API request (ADR 0014).
fn refuse_secret(kind: &str) -> Result<(), AppError> {
    if kind.eq_ignore_ascii_case("Secret") {
        return Err(AppError::new(
            "Secret values are not compared".to_string(),
            AppErrorKind::UnsupportedOperation,
        ));
    }
    Ok(())
}

/// Identity read from the fetched object, never from the request.
struct FetchedIdentity {
    api_version: String,
    kind: String,
    namespace: Option<String>,
    name: String,
    uid: String,
}

fn checked_identity(
    document: &Value,
    kind: &str,
    name: &str,
    namespace: Option<&str>,
) -> Result<FetchedIdentity, AppError> {
    let text = |pointer: &str| {
        document
            .pointer(pointer)
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .map(str::to_owned)
    };
    let missing = |field: &str| {
        AppError::new(
            format!("fetched object has no {field}"),
            AppErrorKind::Cluster,
        )
    };
    let identity = FetchedIdentity {
        api_version: text("/apiVersion").ok_or_else(|| missing("apiVersion"))?,
        kind: text("/kind").ok_or_else(|| missing("kind"))?,
        namespace: text("/metadata/namespace"),
        name: text("/metadata/name").ok_or_else(|| missing("name"))?,
        uid: text("/metadata/uid").ok_or_else(|| missing("uid"))?,
    };
    if identity.kind == kind
        && identity.name == name
        && identity.namespace.as_deref() == namespace
        && builtin_kind(kind).is_some_and(|entry| entry.api_version() == identity.api_version)
        && (namespace.is_some() || document.pointer("/metadata/namespace").is_none())
    {
        return Ok(identity);
    }
    Err(AppError::new(
        format!(
            "fetched object {}/{} does not match the requested resource {kind}/{name}",
            identity.kind, identity.name
        ),
        AppErrorKind::Cluster,
    ))
}

async fn resource_compare_side_from(
    access: &ClusterAccess,
    cluster_context: String,
    kind: String,
    name: String,
    namespace: Option<String>,
) -> Result<ResourceCompareSide, AppError> {
    refuse_secret(&kind)?;
    let entry = builtin_kind(&kind)
        .filter(|entry| entry.table)
        .ok_or_else(|| {
            AppError::new(
                "unsupported comparison kind",
                AppErrorKind::UnsupportedOperation,
            )
        })?;
    if cluster_context.trim().is_empty()
        || name.trim().is_empty()
        || entry.namespaced != namespace.is_some()
        || namespace.as_deref().is_some_and(|ns| ns.trim().is_empty())
    {
        return Err(AppError::new(
            "comparison requires an exact context, name and namespace scope",
            AppErrorKind::Validation,
        ));
    }
    validate_path_segment(&name, "resource name")?;
    validate_namespace(namespace.as_deref())?;
    let prepared = resource_details_document_from(
        access,
        &cluster_context,
        &kind,
        &name,
        namespace.as_deref(),
    )
    .await?;
    let identity = checked_identity(&prepared.document, &kind, &name, namespace.as_deref())?;
    let document = normalized_document(prepared.document)?;
    Ok(ResourceCompareSide {
        cluster: cluster_context,
        api_version: identity.api_version,
        kind: identity.kind,
        namespace: identity.namespace,
        name: identity.name,
        uid: identity.uid,
        read_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
        document,
    })
}

pub async fn get_resource_compare_side(
    cluster_context: String,
    kind: String,
    name: String,
    namespace: Option<String>,
    kubeconfig_env_var: Option<String>,
    request_id: Option<String>,
    cancel_scope: Option<String>,
    cancellations: State<'_, BackendCancellationRegistry>,
) -> Result<ResourceCompareSide, AppError> {
    refuse_secret(&kind)?;
    FiniteRead::new("get_resource_compare_side")
        .label("context", &cluster_context)
        .label("kind", &kind)
        .label("namespace", namespace.as_deref().unwrap_or("<cluster>"))
        .label("name", &name)
        .cancellable(&cancellations, cancel_scope, request_id)
        .run(
            async move {
                let access = ClusterAccess::resolve(kubeconfig_env_var.as_deref())?;
                resource_compare_side_from(&access, cluster_context, kind, name, namespace).await
            },
            |side| {
                vec![
                    diagnostic_field("kind", &side.kind),
                    diagnostic_field("documentBytes", side.document.len()),
                ]
            },
        )
        .await
}
