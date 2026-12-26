//! What makes an item unfit for a Plan, and who can undo its change.

use super::write::{Change, Identity, Write};
use crate::commands::helpers::{
    extract_git_ops_owner, extract_owner_ref_summary, validate_api_resource, validate_path_segment,
    write_outcome::{plain_error, status_code},
};
use crate::models::{
    AppError, AppErrorKind, PlanItem, PlanItemReviewState, PlanObjectRef, kube_error_kind,
};
use kube::api::{ApiResource, DynamicObject, TypeMeta};
use serde_json::{Value, json};

pub(super) const MAX_PLAN_ITEMS: usize = 500;

pub(super) fn too_many_items() -> AppError {
    AppError::new(
        format!("A Plan can hold at most {MAX_PLAN_ITEMS} objects."),
        AppErrorKind::Validation,
    )
}

pub(super) fn types_of(resource: &ApiResource) -> TypeMeta {
    TypeMeta {
        api_version: resource.api_version.clone(),
        kind: resource.kind.clone(),
    }
}

pub(super) fn is_secret(resource: &ApiResource) -> bool {
    resource.group.is_empty() && (resource.kind == "Secret" || resource.plural == "secrets")
}

pub(super) fn validate_write(write: &Write) -> Result<(), AppError> {
    validate_api_resource(&write.resource)?;
    validate_path_segment(&write.name, "metadata.name")?;
    if let Some(namespace) = &write.namespace {
        validate_path_segment(namespace, "metadata.namespace")?;
    } else if matches!(write.change, Change::Evict { .. }) {
        return Err(AppError::new(
            "The Pod has no namespace.",
            AppErrorKind::Validation,
        ));
    }
    Ok(())
}

/// Why this manifest cannot name one new object (ADR 0041).
pub(super) fn create_refusal(object: &DynamicObject, namespaced: bool) -> Option<String> {
    let metadata = &object.metadata;
    let set = |value: Option<&String>| value.is_some_and(|value| !value.is_empty());
    let reason = if metadata.generate_name.is_some() {
        "metadata.generateName is not supported, because the review has to name the object."
    } else if !set(metadata.name.as_ref()) {
        "metadata.name is required."
    } else if metadata.uid.is_some() || metadata.resource_version.is_some() {
        "Remove metadata.uid and metadata.resourceVersion. They belong to another live object."
    } else if namespaced && !set(metadata.namespace.as_ref()) {
        "metadata.namespace is required."
    } else if !namespaced && metadata.namespace.is_some() {
        "This kind is cluster-scoped, so metadata.namespace must be left out."
    } else {
        return None;
    };
    Some(reason.into())
}

pub(super) fn uid(live: &DynamicObject) -> Result<String, AppError> {
    live.metadata
        .uid
        .clone()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| AppError::new("resource UID is missing", AppErrorKind::InvalidResource))
}

pub(super) fn identity(live: &DynamicObject) -> Result<Identity, AppError> {
    let resource_version = live
        .metadata
        .resource_version
        .clone()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            AppError::new("resourceVersion is missing", AppErrorKind::InvalidResource)
        })?;
    Ok(Identity {
        uid: uid(live)?,
        resource_version,
    })
}

/// Makes the API server refuse the write when the object is not the reviewed one.
pub(super) fn bind_identity(body: &mut Value, identity: &Identity) -> Result<(), AppError> {
    let metadata = body
        .as_object_mut()
        .map(|root| root.entry("metadata").or_insert_with(|| json!({})))
        .and_then(Value::as_object_mut)
        .ok_or_else(|| {
            AppError::new(
                "a Plan patch must be an object with object metadata",
                AppErrorKind::Internal,
            )
        })?;
    metadata.insert("uid".into(), json!(identity.uid));
    metadata.insert("resourceVersion".into(), json!(identity.resource_version));
    Ok(())
}

/// Names who can undo the change: Argo CD or Flux first, then the controlling owner.
pub(super) fn name_managers(item: &mut PlanItem, live: &DynamicObject) {
    if let Some(owner) = extract_git_ops_owner(&live.metadata) {
        let (tool, api_version) = match (owner.provider.as_str(), owner.kind.as_str()) {
            ("argo", _) => ("Argo CD", "argoproj.io/v1alpha1"),
            (_, "HelmRelease") => ("Flux", "helm.toolkit.fluxcd.io/v2"),
            _ => ("Flux", "kustomize.toolkit.fluxcd.io/v1"),
        };
        item.notices.push(format!(
            "{tool} {} {} manages this object and can overwrite this change. Change its source to keep it.",
            owner.kind, owner.name
        ));
        item.managed_by.get_or_insert(PlanObjectRef {
            api_version: api_version.into(),
            kind: owner.kind,
            namespace: owner.namespace,
            name: owner.name,
        });
    } else if item.managed_by.is_none() {
        item.managed_by = extract_owner_ref_summary(&live.metadata).map(|owner| PlanObjectRef {
            api_version: owner.api_version,
            kind: owner.kind,
            namespace: live.metadata.namespace.clone(),
            name: owner.name,
        });
    }
}

/// `Err` when the connection itself failed, which would fail every later item too.
pub(super) fn dry_run_refusal(
    error: kube::Error,
    change: &Change,
) -> Result<(PlanItemReviewState, String), AppError> {
    let code = status_code(&error).unwrap_or_default();
    let connection_failed = matches!(
        kube_error_kind(&error),
        AppErrorKind::Cancelled
            | AppErrorKind::CredentialUnavailable
            | AppErrorKind::Kubeconfig
            | AppErrorKind::Network
    );
    let error = plain_error(error);
    if connection_failed {
        return Err(error);
    }
    Ok(match (code, error.kind) {
        (_, AppErrorKind::FieldManagerConflict) => (
            PlanItemReviewState::Blocked,
            format!(
                "Another field manager owns fields that this change sets. {}",
                error.message
            ),
        ),
        (_, AppErrorKind::Forbidden | AppErrorKind::AdmissionDenied) => {
            (PlanItemReviewState::Denied, error.message)
        }
        (409, _) if change.creates() => (
            PlanItemReviewState::Blocked,
            "An object with this name already exists.".into(),
        ),
        (409, _) => (
            PlanItemReviewState::Blocked,
            "The object changed during the review. Review the Plan again.".into(),
        ),
        (408 | 429, _) => (PlanItemReviewState::Unavailable, error.message),
        // A webhook can refuse with any 4xx.
        (400..=499, _) if error.message.contains("admission webhook") => {
            (PlanItemReviewState::Denied, error.message)
        }
        (400..=499, _) => (PlanItemReviewState::Blocked, error.message),
        _ => (PlanItemReviewState::Unavailable, error.message),
    })
}
