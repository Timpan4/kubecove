//! One vetted action on each selected object (ADR 0024 rules, ADR 0045 Plan).

use crate::commands::MAX_LIST_CONCURRENCY;
use crate::commands::helpers::{extract_owner_ref_summary, git_ops_claims};
use crate::commands::resource_actions::{
    action_patch, kind_api_resource, validate_resource_action_request,
};
use crate::models::{
    AppError, AppErrorKind, ClusterOperationTarget, PlanItemReviewState, PlanObjectRef,
    PlanOperation, PlanSelectedObject, ResourceActionEdits, ResourceActionKind,
    ResourceActionRequest,
};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use kube::api::{Api, DynamicObject};
use kubecove_kube::commands::list_projection::bounded_join_all;
use kubecove_kube::commands::plan::{PlanItemMeta, PlanReviewer};
use serde_json::Value;
use std::collections::HashSet;

const MAX_TARGETS: usize = 100;
/// The actions a selection supports, and what the Plan calls them.
const OPERATIONS: [(ResourceActionKind, PlanOperation); 5] = [
    (ResourceActionKind::Edit, PlanOperation::Edit),
    (ResourceActionKind::Restart, PlanOperation::Restart),
    (ResourceActionKind::Pause, PlanOperation::Pause),
    (ResourceActionKind::Resume, PlanOperation::Resume),
    (ResourceActionKind::Delete, PlanOperation::Delete),
];

/// Every kind rule of a selection. Edit only scales here, so no taint, data or container change can
/// reach several objects at once. Rollback picks a revision per object, so it stays single.
/// Can read `resource_actions::state::actions_for_kind` when that table is on main.
fn actions_for_selection(kind: &str) -> &'static [ResourceActionKind] {
    use ResourceActionKind::{Delete, Edit, Pause, Restart, Resume};
    match kind {
        "Deployment" => &[Edit, Restart, Pause, Resume, Delete],
        "StatefulSet" => &[Edit, Restart, Delete],
        "DaemonSet" => &[Restart, Delete],
        "Pod" | "ConfigMap" => &[Delete],
        _ => &[],
    }
}

pub(super) async fn review(
    reviewer: &mut PlanReviewer,
    action: ResourceActionKind,
    targets: &[PlanSelectedObject],
    edits: Option<&ResourceActionEdits>,
) -> Result<(), AppError> {
    let operation = OPERATIONS
        .iter()
        .find(|(supported, _)| *supported == action)
        .map(|(_, operation)| *operation)
        .ok_or_else(|| {
            AppError::new(
                format!("{} is not available for a selection", action.as_str()),
                AppErrorKind::UnsupportedOperation,
            )
        })?;
    validate_edits(action, edits)?;
    validate_selection(targets)?;
    let requests = targets
        .iter()
        .map(|target| vet(reviewer.cluster_context(), action, target, edits))
        .collect::<Result<Vec<_>, _>>()?;
    let client = reviewer.client();
    let reads: Vec<_> = requests
        .iter()
        .map(|request| read(client.clone(), request.as_ref().ok().cloned()))
        .collect();
    let objects = bounded_join_all(reads, MAX_LIST_CONCURRENCY).await;

    if action == ResourceActionKind::Delete
        && requests
            .iter()
            .flatten()
            .any(|request| request.target.kind == "Pod")
    {
        reviewer.notice(
            "Deleting a Pod does not check PodDisruptionBudgets. Only an eviction does.".into(),
        );
    }
    for ((target, request), object) in targets.iter().zip(requests).zip(objects) {
        let effect = effect(action, &target.object, edits);
        let mut meta = PlanItemMeta::new(operation, effect);
        let request = match request {
            Ok(request) => request,
            Err(reason) => {
                reviewer.note(
                    target.object.clone(),
                    PlanItemReviewState::Excluded,
                    reason,
                    meta,
                );
                continue;
            }
        };
        let live = match object {
            Some(Ok(live)) => live,
            Some(Err(error)) => {
                let (state, reason) = read_failure(error)?;
                reviewer.note(target.object.clone(), state, reason, meta);
                continue;
            }
            None => {
                return Err(AppError::new(
                    "a selected object was not read",
                    AppErrorKind::Internal,
                ));
            }
        };
        let resource = kind_api_resource(&target.object.kind)?;
        describe_managers(&mut meta, &live.metadata, &resource.group, &target.object);
        if let Some((state, reason)) = not_actionable(&live.metadata, &target.uid) {
            reviewer.note(target.object.clone(), state, reason, meta);
            continue;
        }
        if action == ResourceActionKind::Delete {
            reviewer.delete(&resource, &live, None, meta).await?;
            continue;
        }
        let (uid, resource_version) = crate::commands::operations::resource_identity(&live)?;
        let current: Value = serde_json::to_value(&live)
            .map_err(|error| AppError::new(error.to_string(), AppErrorKind::Serialization))?;
        let (patch, _) =
            action_patch(&request, &current, &uid, &resource_version, client.clone()).await?;
        reviewer.patch(&resource, &live, patch, meta).await?;
    }
    Ok(())
}

fn validate_edits(
    action: ResourceActionKind,
    edits: Option<&ResourceActionEdits>,
) -> Result<(), AppError> {
    let Some(edits) = edits else {
        return if action == ResourceActionKind::Edit {
            Err(invalid("replicas are required to scale a selection"))
        } else {
            Ok(())
        };
    };
    if action != ResourceActionKind::Edit {
        return Err(invalid(format!("{} takes no edits", action.as_str())));
    }
    // Compared as a whole, so an edit field added later is refused here and not dropped.
    let replicas_only = ResourceActionEdits {
        replicas: edits.replicas,
        ..Default::default()
    };
    let value = |edits: &ResourceActionEdits| {
        serde_json::to_value(edits)
            .map_err(|error| AppError::new(error.to_string(), AppErrorKind::Serialization))
    };
    if edits.replicas.is_none() || value(edits)? != value(&replicas_only)? {
        return Err(invalid("a selection can only change replicas"));
    }
    Ok(())
}

fn validate_selection(targets: &[PlanSelectedObject]) -> Result<(), AppError> {
    if targets.is_empty() {
        return Err(invalid("select at least one object"));
    }
    if targets.len() > MAX_TARGETS {
        return Err(invalid(format!(
            "{} objects are selected, and one Plan takes at most {MAX_TARGETS}",
            targets.len()
        )));
    }
    let mut identities = HashSet::new();
    let mut uids = HashSet::new();
    for target in targets {
        let object = &target.object;
        if target.uid.trim().is_empty() {
            return Err(invalid(format!("{} has no UID", label(object))));
        }
        let identity = (
            object.api_version.as_str(),
            object.kind.as_str(),
            object.namespace.as_deref(),
            object.name.as_str(),
        );
        if !identities.insert(identity) || !uids.insert(target.uid.as_str()) {
            return Err(invalid(format!(
                "{} is selected more than once",
                label(object)
            )));
        }
    }
    Ok(())
}

/// The single-object request, or why this object is left out. `Err` means the input is malformed.
fn vet(
    context: &str,
    action: ResourceActionKind,
    target: &PlanSelectedObject,
    edits: Option<&ResourceActionEdits>,
) -> Result<Result<ResourceActionRequest, String>, AppError> {
    let object = &target.object;
    if object.kind == "Secret" {
        return Ok(Err("Secrets are not part of bulk actions.".into()));
    }
    let actions = actions_for_selection(&object.kind);
    if actions.is_empty() {
        return Ok(Err(format!("Bulk actions do not support {}.", object.kind)));
    }
    if !actions.contains(&action) {
        return Ok(Err(if action == ResourceActionKind::Edit {
            format!("A {} has no replicas to change.", object.kind)
        } else {
            format!(
                "{} is not supported for {}.",
                capitalized(action.as_str()),
                object.kind
            )
        }));
    }
    let request = ResourceActionRequest {
        target: ClusterOperationTarget {
            cluster_context: context.to_owned(),
            kind: object.kind.clone(),
            name: object.name.clone(),
            api_version: Some(object.api_version.clone()),
            namespace: object.namespace.clone(),
        },
        action,
        edits: edits.cloned(),
        revision: None,
        kubeconfig_env_var: None,
    };
    match validate_resource_action_request(&request) {
        Ok(()) => Ok(Ok(request)),
        Err(error) if error.kind == AppErrorKind::UnsupportedOperation => {
            Ok(Err(format!("{}.", capitalized(&error.message))))
        }
        Err(error) => Err(error),
    }
}

async fn read(
    client: kube::Client,
    request: Option<ResourceActionRequest>,
) -> Option<Result<DynamicObject, AppError>> {
    let target = request?.target;
    let resource = match kind_api_resource(&target.kind) {
        Ok(resource) => resource,
        Err(error) => return Some(Err(error)),
    };
    let api: Api<DynamicObject> = match &target.namespace {
        Some(namespace) => Api::namespaced_with(client, namespace, &resource),
        None => Api::all_with(client, &resource),
    };
    Some(api.get(&target.name).await.map_err(AppError::from))
}

fn read_failure(error: AppError) -> Result<(PlanItemReviewState, String), AppError> {
    Ok(match error.kind {
        AppErrorKind::Cancelled | AppErrorKind::CredentialUnavailable => return Err(error),
        AppErrorKind::NotFound => (
            PlanItemReviewState::Blocked,
            "It no longer exists in this context.".into(),
        ),
        AppErrorKind::Forbidden => (
            PlanItemReviewState::Denied,
            format!("Kubernetes denied reading it: {}", error.message),
        ),
        _ => (
            PlanItemReviewState::Unavailable,
            format!("It could not be read: {}", error.message),
        ),
    })
}

fn not_actionable(
    metadata: &ObjectMeta,
    selected_uid: &str,
) -> Option<(PlanItemReviewState, String)> {
    if metadata.uid.as_deref() != Some(selected_uid) {
        return Some((
            PlanItemReviewState::Blocked,
            "Another object has this name now. Select it again to include it.".into(),
        ));
    }
    metadata.deletion_timestamp.is_some().then(|| {
        (
            PlanItemReviewState::Excluded,
            "It is already being deleted.".into(),
        )
    })
}

/// Names what can undo the change. The engine adds the notice for the strongest `GitOps` claim, so only
/// the controlling owner and competing claims are described here.
fn describe_managers(
    meta: &mut PlanItemMeta,
    metadata: &ObjectMeta,
    group: &str,
    object: &PlanObjectRef,
) {
    if let Some(owner) = controlling_owner(metadata) {
        meta.notices
            .push(if meta.operation == PlanOperation::Delete {
                format!(
                    "{} {} controls it and may create a replacement.",
                    owner.kind, owner.name
                )
            } else {
                format!(
                    "{} {} controls it and can overwrite this change.",
                    owner.kind, owner.name
                )
            });
        meta.managed_by = Some(owner);
    }
    let claims = git_ops_claims(metadata, group, &object.kind).claims;
    for claim in claims.iter().skip(1) {
        let provider = if claim.provider == "argo" {
            "Argo CD"
        } else {
            "Flux"
        };
        let consequence = if meta.operation == PlanOperation::Delete {
            "can create it again"
        } else {
            "can overwrite this change"
        };
        meta.notices.push(format!(
            "{provider} {} {} manages it and {consequence}. For a lasting change, edit the source of that {}.",
            claim.kind, claim.name, claim.kind
        ));
    }
    if let Some(claim) = claims.into_iter().next() {
        meta.managed_by = Some(PlanObjectRef {
            api_version: match claim.kind {
                "Application" => "argoproj.io/v1alpha1",
                "Kustomization" => "kustomize.toolkit.fluxcd.io/v1",
                _ => "helm.toolkit.fluxcd.io/v2",
            }
            .into(),
            kind: claim.kind.into(),
            namespace: claim.namespace,
            name: claim.name,
        });
    }
}

/// The owner reference marked `controller: true`.
pub(super) fn controlling_owner(metadata: &ObjectMeta) -> Option<PlanObjectRef> {
    extract_owner_ref_summary(metadata).map(|owner| PlanObjectRef {
        // A static Pod is controlled by its Node, the one cluster-scoped owner.
        namespace: metadata.namespace.clone().filter(|_| owner.kind != "Node"),
        api_version: owner.api_version,
        kind: owner.kind,
        name: owner.name,
    })
}

fn effect(
    action: ResourceActionKind,
    object: &PlanObjectRef,
    edits: Option<&ResourceActionEdits>,
) -> String {
    let label = label(object);
    match (action, edits.and_then(|edits| edits.replicas)) {
        (ResourceActionKind::Edit, Some(1)) => format!("Scale {label} to 1 replica"),
        (ResourceActionKind::Edit, Some(replicas)) => {
            format!("Scale {label} to {replicas} replicas")
        }
        (ResourceActionKind::Restart, _) => format!("Replace the Pods of {label} in a new rollout"),
        (ResourceActionKind::Pause, _) => format!("Pause rollouts of {label}"),
        (ResourceActionKind::Resume, _) => format!("Resume rollouts of {label}"),
        _ => format!("Delete {label}"),
    }
}

fn label(object: &PlanObjectRef) -> String {
    match &object.namespace {
        Some(namespace) => format!("{} {namespace}/{}", object.kind, object.name),
        None => format!("{} {}", object.kind, object.name),
    }
}

fn capitalized(text: &str) -> String {
    let mut characters = text.chars();
    characters.next().map_or_else(String::new, |first| {
        format!("{}{}", first.to_uppercase(), characters.as_str())
    })
}

fn invalid(message: impl Into<String>) -> AppError {
    AppError::new(message, AppErrorKind::Validation)
}

#[cfg(test)]
#[path = "bulk_tests.rs"]
pub(super) mod tests;
