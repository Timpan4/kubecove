//! Reviewed ephemeral debug containers (ADR 0048).
//!
//! `target` decides which Pods qualify, `container` builds the one container, `review` says what
//! it means and `write` sends it once. Attaching is a live session of the `live` crate.
mod access;
mod container;
mod review;
mod status;
mod target;
#[cfg(test)]
mod tests;
mod write;

use crate::commands::{ClusterAccess, ConnectionFingerprint, ReviewStore, ReviewedOperation};
use crate::models::{
    AppError, AppErrorKind, DebugContainerConfirmation, DebugContainerObservation,
    DebugContainerPreview, DebugContainerRequest, DebugContainerResult, DebugContainerState,
    DebugContainerStateRequest, DebugContainerStatusRequest, DebugPodPresence, DebugSubmission,
};
use crate::runtime::State;
use chrono::{SecondsFormat, Utc};
use k8s_openapi::api::core::v1::Pod;
use kube::api::Api;
use serde_json::Value;
use tokio::time::Instant;

/// Public only as the parameter of [`DebugContainerReviewStore`].
pub struct ReviewedDebugContainer {
    request: DebugContainerRequest,
    source_key: String,
    connection_fingerprint: ConnectionFingerprint,
    resource_version: String,
    container: String,
    patch: Value,
    /// The container as admission returned it for the reviewed dry run.
    admitted: Value,
}

impl ReviewedOperation for ReviewedDebugContainer {
    const LABEL: &'static str = "Debug container";
}

/// The one pending, single-use debug container review owned by a backend session.
pub type DebugContainerReviewStore = ReviewStore<ReviewedDebugContainer>;

pub async fn get_debug_container_state(
    request: DebugContainerStateRequest,
) -> Result<DebugContainerState, AppError> {
    let target = request.target;
    target::validate(&target)?;
    let client = ClusterAccess::resolve(request.kubeconfig_env_var.as_deref())?
        .preview_client(&target.cluster_context)
        .await?;
    let live = target::read(&Api::namespaced(client.clone(), &target.namespace), &target).await?;
    let permissions = access::permissions(&client, &target).await;
    let blocked_reason = target::blocked(&live.pod, &target);
    let processes = target::processes(&live.pod, None);
    Ok(DebugContainerState {
        available: blocked_reason.is_none()
            && permissions.iter().all(|permission| permission.allowed),
        blocked_reason,
        permissions,
        images: container::images(),
        target_containers: target::containers(&live.pod),
        default_target_container: target::default_container(&live.pod),
        shares_process_namespace: processes == target::Processes::Pod,
        host_processes: processes == target::Processes::Node,
        debug_containers: status::all(&live.pod),
        target,
    })
}

pub async fn preview_debug_container(
    request: DebugContainerRequest,
    reviews: State<'_, DebugContainerReviewStore>,
) -> Result<DebugContainerPreview, AppError> {
    target::validate(&request.target)?;
    container::validate_image(&request.image, request.shell)?;
    let review_id = reviews.begin()?;
    match Box::pin(prepare(request, review_id.clone())).await {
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

pub async fn execute_debug_container(
    confirmation: DebugContainerConfirmation,
    reviews: State<'_, DebugContainerReviewStore>,
) -> Result<DebugContainerResult, AppError> {
    if reviews.was_consumed(&confirmation.review_id) {
        // Its first confirmation may have written, so this must not read as a refusal.
        return Err(AppError::new(
            "This review was already submitted, so its result is not known here. Check the Pod before you start a new review.",
            AppErrorKind::ConfirmationRequired,
        ));
    }
    let (reviewed, deadline) = reviews
        .consume(&confirmation.review_id)
        .map_err(nothing_written)?;
    let pods = recheck(&reviewed, &reviews, deadline)
        .await
        .map_err(nothing_written)?;
    let submitted_at = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    let submission = write::submit(&pods, &reviewed.request.target, &reviewed.patch)
        .await
        .map_err(nothing_written)?;
    Ok(DebugContainerResult {
        message: match submission {
            DebugSubmission::Accepted => {
                "Kubernetes added the container to the Pod. This does not show that it started."
            }
            DebugSubmission::Unconfirmed => {
                "The answer from Kubernetes was lost, so the container may or may not be in the Pod. KubeCove does not send it again. Check the Pod before you start a new review."
            }
        }
        .into(),
        submission,
        submitted_at,
        container: reviewed.container,
        target: reviewed.request.target,
    })
}

pub async fn get_debug_container_status(
    request: DebugContainerStatusRequest,
) -> Result<DebugContainerObservation, AppError> {
    let target = request.target;
    target::validate(&target)?;
    let client = ClusterAccess::resolve(request.kubeconfig_env_var.as_deref())?
        .preview_client(&target.cluster_context)
        .await?;
    let pod = Api::<Pod>::namespaced(client, &target.namespace)
        .get_opt(&target.pod_name)
        .await?;
    let (presence, container) = match &pod {
        None => (DebugPodPresence::Gone, None),
        Some(pod) if pod.metadata.uid.as_deref() != Some(target.pod_uid.as_str()) => {
            (DebugPodPresence::Replaced, None)
        }
        Some(pod) => (
            DebugPodPresence::Current,
            status::all(pod)
                .into_iter()
                .find(|status| status.name == request.container),
        ),
    };
    Ok(DebugContainerObservation {
        pod: presence,
        container,
        observed_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
    })
}

async fn prepare(
    request: DebugContainerRequest,
    review_id: String,
) -> Result<(DebugContainerPreview, ReviewedDebugContainer), AppError> {
    let target = &request.target;
    let access = ClusterAccess::resolve(request.kubeconfig_env_var.as_deref())?;
    let source_key = access.source_key().to_owned();
    let (client, connection_fingerprint) =
        access.preview_client_bound(&target.cluster_context).await?;
    let pods = Api::namespaced(client.clone(), &target.namespace);
    let live = target::read(&pods, target).await?;
    if let Some(reason) = target::blocked(&live.pod, target) {
        return Err(AppError::new(reason, AppErrorKind::Validation));
    }
    let requested = container::build(&request, &live.pod)?;
    let permissions = access::authorize(&client, target).await?;

    // Last, so that a Pod that changed during these reads is refused here.
    let patch = container::patch(&requested, target, &live.resource_version);
    let after = write::dry_run(&pods, target, &patch).await?;
    let admitted = container::admitted(&live.pod, &after, &requested)?;
    let admitted_value = container::value(&admitted)?;

    let preview = DebugContainerPreview {
        review_id,
        target: target.clone(),
        resource_version: live.resource_version.clone(),
        container: requested.name.clone(),
        image: admitted.image.clone().unwrap_or_default(),
        command: admitted.command.clone().unwrap_or_default(),
        profile: request.profile,
        target_container: admitted.target_container_name.clone(),
        process_namespace: target::processes(&live.pod, admitted.target_container_name.as_deref())
            .label(),
        effect: review::effect(&live.pod, target, &admitted),
        persistence: review::PERSISTENCE.into(),
        security: review::security(&admitted_value),
        admission_changes: review::admission_changes(
            &container::value(&requested)?,
            &admitted_value,
        ),
        warnings: review::warnings(&live.pod, &admitted),
        permissions,
    };
    let reviewed = ReviewedDebugContainer {
        source_key,
        connection_fingerprint,
        resource_version: live.resource_version,
        container: requested.name,
        patch,
        admitted: admitted_value,
        request,
    };
    Ok((preview, reviewed))
}

/// Everything that has to hold right before the write. An error here means zero writes.
async fn recheck(
    reviewed: &ReviewedDebugContainer,
    reviews: &DebugContainerReviewStore,
    deadline: Instant,
) -> Result<Api<Pod>, AppError> {
    let target = &reviewed.request.target;
    let access = ClusterAccess::resolve(reviewed.request.kubeconfig_env_var.as_deref())?;
    if access.source_key() != reviewed.source_key {
        return Err(AppError::new(
            "The kubeconfig source changed since the review. Review the debug container again.",
            AppErrorKind::Validation,
        ));
    }
    let client = access
        .confirmed_operation_client_bound(&target.cluster_context, &reviewed.connection_fingerprint)
        .await?;
    let pods = Api::namespaced(client.clone(), &target.namespace);
    let live = target::read(&pods, target).await?;
    if live.resource_version != reviewed.resource_version {
        return Err(write::changed(target));
    }
    // First, so that a lost permission reads as one instead of as a refused dry run.
    access::authorize(&client, target).await?;
    let requested = container::from_patch(&reviewed.patch)?;
    let after = write::dry_run(&pods, target, &reviewed.patch).await?;
    let admitted = container::admitted(&live.pod, &after, &requested)?;
    if container::value(&admitted)? != reviewed.admitted {
        return Err(AppError::new(
            "The server dry run changed since the review. Review the debug container again.",
            AppErrorKind::Validation,
        ));
    }
    access::authorize(&client, target).await?;
    reviews.ensure_active(deadline)?;
    Ok(pods)
}

/// Lets a client tell a refused write from one whose answer got lost on the way to it.
fn nothing_written(mut error: AppError) -> AppError {
    error.message.insert_str(0, "Nothing was written. ");
    error
}
