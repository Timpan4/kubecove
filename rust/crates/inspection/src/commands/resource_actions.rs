use crate::commands::builtin_kinds::{BuiltinKind, builtin_kind};
use crate::commands::{
    ClusterAccess,
    operations::{preview_patch_params, resource_identity},
};
use crate::models::{
    AppError, AppErrorKind, ClusterOperationResult, ClusterOperationTarget,
    ResourceActionConfirmation, ResourceActionKind, ResourceActionPreview, ResourceActionRequest,
    ResourceActionState, ResourceActionStateRequest,
};
use crate::runtime::State;
use futures_util::future::join_all;
use kube::api::{Api, ApiResource, DeleteParams, DynamicObject, Patch, PatchParams};
use reviews::{ReviewedResourceAction, ensure_dry_run_matches_review, validate_review_guard};
use serde_json::{Value, json};

const ACTION_KINDS: &[&str] = &["Deployment", "StatefulSet", "DaemonSet", "Pod", "ConfigMap"];
type PreviewEffect = (
    String,
    String,
    Option<Value>,
    Option<(String, String)>,
    Option<Value>,
);

pub async fn get_resource_action_state(
    request: ResourceActionStateRequest,
) -> Result<ResourceActionState, AppError> {
    validate_resource_action_target(&request.target)?;
    let client = ClusterAccess::resolve(request.kubeconfig_env_var.as_deref())?
        .preview_client(&request.target.cluster_context)
        .await?;
    let api = resource_api(client.clone(), &request.target)?;
    let current = api.get(&request.target.name).await?;
    let value = action_value(&current)?;
    ensure_action_resource_is_not_secret(&value)?;
    let (uid, resource_version) = resource_identity(&current)?;

    let is_deployment = request.target.kind == "Deployment";
    let actions = permissions_for_kind(&request.target.kind);
    // Most actions need the same permission, so each distinct one is reviewed once.
    let mut wanted: Vec<_> = actions
        .iter()
        .map(|(_, verb, resource)| (*verb, *resource))
        .collect();
    if is_deployment {
        wanted.push(("list", "replicasets"));
    }
    wanted.sort_unstable();
    wanted.dedup();
    let reviews: Vec<_> = wanted
        .iter()
        .map(|(verb, resource)| access_review(client.clone(), &request.target, verb, resource))
        .collect();
    let revisions = async {
        if is_deployment {
            Some(owned_revisions(client.clone(), &request.target, &uid).await)
        } else {
            None
        }
    };
    let (reviews, revisions) = futures_util::join!(join_all(reviews), revisions);
    let reviewed = |verb: &str, resource: &str| {
        let index = wanted
            .iter()
            .position(|wanted| *wanted == (verb, resource))
            .expect("every needed permission was reviewed");
        &reviews[index]
    };
    let mut permissions: Vec<_> = actions
        .into_iter()
        .map(|(action, verb, resource)| match reviewed(verb, resource) {
            Ok(allowed) => permission_from_review(action, verb, resource, Some(*allowed), None),
            Err(error) => {
                permission_from_review(action, verb, resource, None, Some(&error.message))
            }
        })
        .collect();

    let (revisions, revision_error) = match revisions {
        Some(Ok(revisions)) => (revisions, None),
        Some(Err(error)) => (Vec::new(), Some(error)),
        None => (Vec::new(), None),
    };
    if let Some(error) = revision_error {
        set_rollback_unavailable(
            &mut permissions,
            &format!("Revision lookup failed: {}", error.message),
        );
    }
    if is_deployment {
        match reviewed("list", "replicasets") {
            Ok(true) => set_rollback_permission_text(
                &mut permissions,
                "patch deployments and list replicasets",
            ),
            Ok(false) => {
                set_rollback_unavailable(&mut permissions, "Kubernetes denied list replicasets");
            }
            Err(error) => set_rollback_unavailable(
                &mut permissions,
                &format!("Revision permission check failed: {}", error.message),
            ),
        }
    }

    Ok(state_from_value(
        request.target,
        uid,
        resource_version,
        value,
        permissions,
        revisions,
    ))
}

pub async fn preview_resource_action(
    request: ResourceActionRequest,
    reviews: State<'_, ResourceActionReviewStore>,
) -> Result<ResourceActionPreview, AppError> {
    validate_resource_action_request(&request)?;
    let review_id = reviews.begin()?;
    let result = prepare_resource_action_review(request, review_id.clone()).await;
    match result {
        Ok((preview, reviewed)) => {
            reviews.complete(&review_id, reviewed)?;
            Ok(preview)
        }
        Err(error) => {
            reviews.discard(&review_id);
            Err(error)
        }
    }
}

pub async fn execute_resource_action(
    confirmation: ResourceActionConfirmation,
    reviews: State<'_, ResourceActionReviewStore>,
) -> Result<ClusterOperationResult, AppError> {
    let (reviewed, deadline) = reviews.consume(&confirmation.review_id)?;
    let request = reviewed.request;
    validate_resource_action_request(&request)?;
    let access = ClusterAccess::resolve(request.kubeconfig_env_var.as_deref())?;
    if access.source_key() != reviewed.source_key {
        return Err(AppError::new(
            "kubeconfig source changed since the action was reviewed",
            AppErrorKind::Validation,
        ));
    }
    let client = access
        .confirmed_operation_client_bound(
            &request.target.cluster_context,
            &reviewed.connection_fingerprint,
        )
        .await?;
    let api = resource_api(client.clone(), &request.target)?;
    let current = api.get(&request.target.name).await?;
    let current_value = action_value(&current)?;
    ensure_action_resource_is_not_secret(&current_value)?;
    let (uid, resource_version) = resource_identity(&current)?;
    validate_review_guard(
        &reviewed.uid,
        &reviewed.resource_version,
        &uid,
        &resource_version,
    )?;

    if request.action == ResourceActionKind::Rollback {
        let expected = reviewed.revision_identity.as_ref().ok_or_else(|| {
            AppError::new(
                "reviewed rollback revision identity is missing",
                AppErrorKind::Validation,
            )
        })?;
        let revision = request.revision.ok_or_else(|| {
            AppError::new(
                "reviewed rollback revision is missing",
                AppErrorKind::Validation,
            )
        })?;
        let current_revision =
            owned_revision_by_number(client.clone(), &request.target, &uid, revision).await?;
        let current_identity = revision_source_identity(&current_revision)?;
        validate_revision_review_guard(expected, &current_identity)?;
    }

    if request.action == ResourceActionKind::Delete {
        api.delete(
            &request.target.name,
            &preview_exact_delete_params(&reviewed.uid, &reviewed.resource_version),
        )
        .await?;
        reviews::authorize_write(&reviews, client, &request, deadline).await?;
        api.delete(
            &request.target.name,
            &exact_delete_params(&reviewed.uid, &reviewed.resource_version),
        )
        .await?;
    } else {
        let patch = Patch::Merge(reviewed.patch.as_ref().ok_or_else(|| {
            AppError::new("reviewed resource patch is missing", AppErrorKind::Internal)
        })?);
        let dry_run = api
            .patch(&request.target.name, &preview_patch_params(), &patch)
            .await?;
        ensure_dry_run_matches_review(
            reviews::require_reviewed_after(reviewed.reviewed_after.as_ref())?,
            &dry_run,
        )?;
        reviews::authorize_write(&reviews, client, &request, deadline).await?;
        api.patch(&request.target.name, &PatchParams::default(), &patch)
            .await?;
    }
    let verb = action_verb(request.action);
    let target = target_label(&request.target);
    Ok(ClusterOperationResult {
        effect: format!("{verb} {target}"),
        target: request.target,
    })
}

async fn prepare_resource_action_review(
    request: ResourceActionRequest,
    review_id: String,
) -> Result<(ResourceActionPreview, ReviewedResourceAction), AppError> {
    let access = ClusterAccess::resolve(request.kubeconfig_env_var.as_deref())?;
    let source_key = access.source_key().to_owned();
    let (client, connection_fingerprint) = access
        .preview_client_bound(&request.target.cluster_context)
        .await?;
    let api = resource_api(client.clone(), &request.target)?;
    let current = api.get(&request.target.name).await?;
    let current_value = action_value(&current)?;
    ensure_action_resource_is_not_secret(&current_value)?;
    let (uid, resource_version) = resource_identity(&current)?;
    let before_yaml = action_yaml(&current_value)?;
    let (effect, after_yaml, reviewed_after, revision_identity, patch) = preview_effect(
        &request,
        api,
        client,
        &current_value,
        &uid,
        &resource_version,
    )
    .await?;
    let controller = (request.action == ResourceActionKind::Delete)
        .then(|| controller::action_controller(&current_value))
        .flatten();
    let preview = ResourceActionPreview {
        review_id,
        target: request.target.clone(),
        effect,
        before_yaml,
        after_yaml: after_yaml.clone(),
        uid: uid.clone(),
        resource_version: resource_version.clone(),
        revision_uid: revision_identity.as_ref().map(|(uid, _)| uid.clone()),
        revision_resource_version: revision_identity
            .as_ref()
            .map(|(_, version)| version.clone()),
        controller,
    };
    let reviewed = ReviewedResourceAction {
        request,
        source_key,
        connection_fingerprint,
        uid,
        resource_version,
        revision_identity,
        patch,
        reviewed_after,
    };
    Ok((preview, reviewed))
}

async fn preview_effect(
    request: &ResourceActionRequest,
    api: Api<DynamicObject>,
    client: kube::Client,
    current: &Value,
    uid: &str,
    resource_version: &str,
) -> Result<PreviewEffect, AppError> {
    if request.action == ResourceActionKind::Delete {
        let response = api
            .delete(
                &request.target.name,
                &preview_exact_delete_params(uid, resource_version),
            )
            .await?;
        let value = if response.is_left() {
            let object = response.left().ok_or_else(|| {
                AppError::new(
                    "delete preview returned no resource",
                    AppErrorKind::Serialization,
                )
            })?;
            action_value(&object)?
        } else {
            let status = response.right().ok_or_else(|| {
                AppError::new(
                    "delete preview returned no status",
                    AppErrorKind::Serialization,
                )
            })?;
            serde_json::to_value(status)
                .map_err(|error| AppError::new(error.to_string(), AppErrorKind::Serialization))?
        };
        let yaml = action_yaml(&value)?;
        return Ok((
            format!("Delete {}", target_label(&request.target)),
            yaml,
            None,
            None,
            None,
        ));
    }
    let (patch, revision_identity) =
        action_patch(request, current, uid, resource_version, client).await?;
    let result = api
        .patch(
            &request.target.name,
            &preview_patch_params(),
            &Patch::Merge(patch.clone()),
        )
        .await?;
    let after = action_value(&result)?;
    let reviewed_after = state::action_review_value(&after);
    let verb = action_verb(request.action);
    Ok((
        format!("{verb} {}", target_label(&request.target)),
        action_yaml(&after)?,
        Some(reviewed_after),
        revision_identity,
        Some(patch),
    ))
}

pub(crate) async fn action_patch(
    request: &ResourceActionRequest,
    current: &Value,
    uid: &str,
    resource_version: &str,
    client: kube::Client,
) -> Result<(Value, Option<(String, String)>), AppError> {
    let mut revision_identity = None;
    let mut patch = match request.action {
        ResourceActionKind::Edit => build_resource_action_patch(
            request,
            request
                .edits
                .as_ref()
                .ok_or_else(|| AppError::new("edits are required", AppErrorKind::Validation))?,
            current,
        )?,
        ResourceActionKind::Restart => json!({ "spec": { "template": { "metadata": {
            "annotations": { "kubecove.io/restartedAt": chrono::Utc::now().to_rfc3339() }
        } } } }),
        ResourceActionKind::Pause | ResourceActionKind::Resume => {
            json!({ "spec": { "paused": request.action == ResourceActionKind::Pause } })
        }
        ResourceActionKind::Rollback => {
            let revision = request
                .revision
                .ok_or_else(|| AppError::new("revision is required", AppErrorKind::Validation))?;
            let replica_set =
                owned_revision_by_number(client, &request.target, uid, revision).await?;
            let source_identity = revision_source_identity(&replica_set)?;
            revision_identity = Some(source_identity);
            let template = owned_revision_template(&replica_set, &request.target.name, uid)?;
            let current_template = current.pointer("/spec/template").ok_or_else(|| {
                AppError::new("Deployment has no pod template", AppErrorKind::Validation)
            })?;
            json!({ "spec": { "template": complete_template_merge_patch(current_template, &template) } })
        }
        ResourceActionKind::Delete => unreachable!("delete uses DeleteParams"),
    };
    if let Some(root) = patch.as_object_mut() {
        let metadata = root.entry("metadata").or_insert_with(|| json!({}));
        metadata["uid"] = json!(uid);
        metadata["resourceVersion"] = json!(resource_version);
    }
    Ok((patch, revision_identity))
}

pub(crate) fn validate_resource_action_request(
    request: &ResourceActionRequest,
) -> Result<(), AppError> {
    let target = &request.target;
    validate_resource_action_target(target)?;
    let allowed_action = match request.action {
        ResourceActionKind::Edit => true,
        ResourceActionKind::Restart => matches!(
            target.kind.as_str(),
            "Deployment" | "StatefulSet" | "DaemonSet"
        ),
        ResourceActionKind::Pause | ResourceActionKind::Resume => target.kind == "Deployment",
        ResourceActionKind::Rollback => target.kind == "Deployment",
        ResourceActionKind::Delete => true,
    };
    if !allowed_action {
        return Err(AppError::new(
            format!(
                "{} is not supported for {}",
                request.action.as_str(),
                target.kind
            ),
            AppErrorKind::UnsupportedOperation,
        ));
    }
    if request.action == ResourceActionKind::Rollback
        && request.revision.is_none_or(|revision| revision < 1)
    {
        return Err(AppError::new(
            "a positive revision is required",
            AppErrorKind::Validation,
        ));
    }
    if let Some(edits) = request.edits.as_ref() {
        validate_edits(target, edits)?;
    }
    Ok(())
}

fn validate_resource_action_target(target: &ClusterOperationTarget) -> Result<(), AppError> {
    crate::commands::helpers::validate_namespace(target.namespace.as_deref())?;
    crate::commands::helpers::validate_path_segment(&target.name, "name")?;
    if target.cluster_context.trim().is_empty()
        || target.name.trim().is_empty()
        || target.namespace.as_deref().is_none_or(str::is_empty)
    {
        return Err(AppError::new(
            "context, namespace, and name are required",
            AppErrorKind::Validation,
        ));
    }
    if !ACTION_KINDS.contains(&target.kind.as_str()) {
        return Err(AppError::new(
            format!("{} is not supported for resource actions", target.kind),
            AppErrorKind::UnsupportedOperation,
        ));
    }
    let kind = builtin_kind(&target.kind).ok_or_else(|| {
        AppError::new(
            "unsupported action target",
            AppErrorKind::UnsupportedOperation,
        )
    })?;
    if target
        .api_version
        .as_deref()
        .is_some_and(|version| version != kind.api_version())
    {
        return Err(AppError::new(
            format!(
                "{} is not the built-in {} resource",
                target.api_version.as_deref().unwrap_or_default(),
                target.kind
            ),
            AppErrorKind::UnsupportedOperation,
        ));
    }
    Ok(())
}

mod controller;
mod patch;
mod reviews;
use patch::{
    build_resource_action_patch, complete_template_merge_patch, owned_revision_template,
    validate_edits,
};
mod state;
pub use reviews::ResourceActionReviewStore;
use state::{
    access_review, action_value, action_yaml, ensure_action_resource_is_not_secret,
    owned_revision_by_number, owned_revisions, permission_from_review, permissions_for_kind,
    revision_source_identity, set_rollback_permission_text, set_rollback_unavailable,
    state_from_value, validate_revision_review_guard,
};

fn resource_api(
    client: kube::Client,
    target: &ClusterOperationTarget,
) -> Result<Api<DynamicObject>, AppError> {
    Ok(Api::namespaced_with(
        client,
        target
            .namespace
            .as_deref()
            .ok_or_else(|| AppError::new("namespace is required", AppErrorKind::Validation))?,
        &kind_api_resource(&target.kind)?,
    ))
}

pub(super) fn kind_api_resource(kind: &str) -> Result<ApiResource, AppError> {
    builtin_kind(kind)
        .map(BuiltinKind::api_resource)
        .ok_or_else(|| {
            AppError::new(
                "unsupported action target",
                AppErrorKind::UnsupportedOperation,
            )
        })
}

fn exact_delete_params(uid: &str, resource_version: &str) -> DeleteParams {
    DeleteParams {
        dry_run: false,
        grace_period_seconds: None,
        propagation_policy: None,
        preconditions: Some(kube::api::Preconditions {
            uid: Some(uid.to_string()),
            resource_version: Some(resource_version.to_string()),
        }),
    }
}

fn preview_exact_delete_params(uid: &str, resource_version: &str) -> DeleteParams {
    DeleteParams {
        dry_run: true,
        ..exact_delete_params(uid, resource_version)
    }
}

fn target_label(target: &ClusterOperationTarget) -> String {
    format!(
        "{}/{}/{} in context {}",
        target.kind,
        target.namespace.as_deref().unwrap_or("-"),
        target.name,
        target.cluster_context
    )
}
fn action_verb(action: ResourceActionKind) -> &'static str {
    match action {
        ResourceActionKind::Edit => "Update",
        ResourceActionKind::Restart => "Restart",
        ResourceActionKind::Pause => "Pause",
        ResourceActionKind::Resume => "Resume",
        ResourceActionKind::Rollback => "Roll back",
        ResourceActionKind::Delete => "Delete",
    }
}

#[cfg(test)]
#[path = "resource_actions_tests.rs"]
mod tests;
