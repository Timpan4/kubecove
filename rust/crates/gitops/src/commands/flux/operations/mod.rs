//! Reviewed Flux operations (ADRs 0039 and 0044).
//!
//! `target` holds the allowlist, `plan` the exact fields, `details` what the review shows and
//! `write` the single write. What happened afterwards is the recovery report's to say.
mod access;
mod details;
mod plan;
mod release;
mod target;
#[cfg(test)]
mod tests;
mod write;

use crate::commands::delivery::flux_operation::{self, SourceArtifact};
use crate::commands::{BackendCancellationRegistry, ClusterAccess};
use crate::models::{
    AppError, AppErrorKind, FluxOperationAvailability, FluxOperationConfirmation,
    FluxOperationObservation, FluxOperationPreview, FluxOperationRequest, FluxOperationResult,
    FluxOperationState, FluxOperationStateRequest, FluxOperationTarget, FluxSubmission,
    RecoveryTarget,
};
use crate::runtime::State;
use chrono::{SecondsFormat, Utc};
use kube::Client;
use kube::api::{Api, ApiResource, DynamicObject};
use kubecove_kube::commands::{
    ClusterLiveStore, ConnectionFingerprint, ReviewStore, ReviewedOperation,
};
use plan::Plan;
use serde_json::Value;
use target::Unsupported;
use tokio::time::Instant;

/// Public only as the parameter of [`FluxOperationReviewStore`].
pub struct ReviewedFluxOperation {
    request: FluxOperationRequest,
    source_key: String,
    connection_fingerprint: ConnectionFingerprint,
    resource: ApiResource,
    resource_version: String,
    patch: Value,
    reviewed_after: Value,
    /// Set when the operation makes Flux apply what a source offers.
    artifact: Option<SourceArtifact>,
    observation: FluxOperationObservation,
}

impl ReviewedOperation for ReviewedFluxOperation {
    const LABEL: &'static str = "Flux operation";
}

/// The one pending, single-use Flux review owned by a backend session.
pub type FluxOperationReviewStore = ReviewStore<ReviewedFluxOperation>;

pub async fn get_flux_operation_state(
    request: FluxOperationStateRequest,
) -> Result<FluxOperationState, AppError> {
    let target = request.target;
    if let Err(unsupported) = target::validate(&target)? {
        return Ok(without_operations(target, unsupported));
    }
    let client = ClusterAccess::resolve(request.kubeconfig_env_var.as_deref())?
        .preview_client(&target.cluster_context)
        .await?;
    let resource = match target::discover(&client, &target).await? {
        Ok(resource) => resource,
        Err(unsupported) => return Ok(without_operations(target, unsupported)),
    };
    let live = target::read(&client, &resource, &target).await?;
    let permission = access::permission(&client, &resource, &target).await;
    let operations = plan::OPERATIONS
        .into_iter()
        .map(|operation| {
            let blocked_reason = plan::blocked(operation, &live);
            FluxOperationAvailability {
                operation,
                available: blocked_reason.is_none() && permission.allowed,
                blocked_reason,
                permission: permission.clone(),
            }
        })
        .collect();
    Ok(FluxOperationState {
        suspended: live.suspended(),
        resource_version: Some(live.resource_version),
        unsupported_reason: None,
        operations,
        target,
    })
}

pub async fn preview_flux_operation(
    request: FluxOperationRequest,
    reviews: State<'_, FluxOperationReviewStore>,
    live_store: State<'_, ClusterLiveStore>,
    cancellations: State<'_, BackendCancellationRegistry>,
) -> Result<FluxOperationPreview, AppError> {
    target::validate(&request.target)??;
    let review_id = reviews.begin()?;
    match Box::pin(prepare(
        request,
        review_id.clone(),
        live_store,
        cancellations,
    ))
    .await
    {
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

pub async fn execute_flux_operation(
    confirmation: FluxOperationConfirmation,
    reviews: State<'_, FluxOperationReviewStore>,
) -> Result<FluxOperationResult, AppError> {
    let (reviewed, deadline) = reviews
        .consume(&confirmation.review_id)
        .map_err(|error| {
            // Asked after the attempt, so two confirmations at once cannot both miss it.
            if reviews.was_consumed(&confirmation.review_id) {
                // Its first confirmation may have written, so this must not read as a refusal.
                AppError::new(
                    "This review was already submitted, so its result is not known here. Check the object before you start a new review.",
                    AppErrorKind::ConfirmationRequired,
                )
            } else {
                nothing_written(error)
            }
        })?;
    let target = &reviewed.request.target;
    let title = target::title(target);
    let api = recheck(&reviewed, &title, &reviews, deadline)
        .await
        .map_err(nothing_written)?;
    let submitted_at = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    let submission = write::submit(&api, &target.name, &title, &reviewed.patch)
        .await
        .map_err(nothing_written)?;
    Ok(FluxOperationResult {
        message: match submission {
            FluxSubmission::Accepted => {
                "Kubernetes stored the request. This does not show that Flux acted on it."
            }
            FluxSubmission::Unconfirmed => {
                "The answer from Kubernetes was lost, so the request may or may not be stored. KubeCove does not send it again. Check the object before you start a new review."
            }
        }
        .into(),
        submission,
        submitted_at,
        operation: reviewed.request.operation,
        target: reviewed.request.target,
        observation: reviewed.observation,
    })
}

async fn prepare(
    request: FluxOperationRequest,
    review_id: String,
    live_store: State<'_, ClusterLiveStore>,
    cancellations: State<'_, BackendCancellationRegistry>,
) -> Result<(FluxOperationPreview, ReviewedFluxOperation), AppError> {
    let target = &request.target;
    let operation = request.operation;
    let access = ClusterAccess::resolve(request.kubeconfig_env_var.as_deref())?;
    let source_key = access.source_key().to_owned();
    let (client, connection_fingerprint) =
        access.preview_client_bound(&target.cluster_context).await?;
    let resource = target::discover(&client, target).await??;
    let live = target::read(&client, &resource, target).await?;
    if let Some(reason) = plan::blocked(operation, &live) {
        return Err(AppError::new(reason, AppErrorKind::Validation));
    }
    access::authorize(&client, &resource, target).await?;
    let artifact = details::artifact(&client, &live, &request).await;
    let details = details::read(&client, &live, &request, live_store, cancellations).await?;

    // Last, so that an object that changed during these reads is refused here.
    let plan = Plan::new(operation, &live, &target.uid);
    let after = write::dry_run(
        &api(&client, &resource, target),
        &target.name,
        &live.title,
        &plan.patch,
    )
    .await?;
    let changes = plan.changes(&live, &after)?;
    let reviewed_after = plan::reviewed_value(&after)?;
    let side_effects = plan.side_effects(&live, &reviewed_after)?;
    let owners = flux_operation::owners(&target::reference(target), &live.object);

    let observation = FluxOperationObservation {
        target: RecoveryTarget {
            api_version: target.api_version.clone(),
            kind: target.kind.clone(),
            namespace: target.namespace.clone(),
            name: target.name.clone(),
            uid: target.uid.clone(),
        },
        action: plan::action(operation),
        request_token: plan.token,
        intended_revisions: details::intended_revisions(operation, &details),
    };
    let preview = FluxOperationPreview {
        review_id,
        target: target.clone(),
        operation,
        resource_version: live.resource_version.clone(),
        effect: plan::effect(operation, &live),
        changes,
        warnings: details::warnings(operation, &live, &owners, &side_effects),
        owners,
        dependencies: details::dependencies(&live, &request),
        queued_change: details::queued_change(&live, &details),
        release: release::settings(&live),
        sources: details.sources,
        revisions: details.revisions,
        blockers: details.blockers,
        consumers: details.consumers,
        gaps: details.gaps,
        observation: observation.clone(),
    };
    let reviewed = ReviewedFluxOperation {
        source_key,
        connection_fingerprint,
        resource,
        resource_version: live.resource_version,
        patch: plan.patch,
        reviewed_after,
        artifact,
        observation,
        request,
    };
    Ok((preview, reviewed))
}

/// Everything that has to hold right before the write. An error here means zero writes.
async fn recheck(
    reviewed: &ReviewedFluxOperation,
    title: &str,
    reviews: &FluxOperationReviewStore,
    deadline: Instant,
) -> Result<Api<DynamicObject>, AppError> {
    let target = &reviewed.request.target;
    let access = ClusterAccess::resolve(reviewed.request.kubeconfig_env_var.as_deref())?;
    if access.source_key() != reviewed.source_key {
        return Err(AppError::new(
            "The kubeconfig source changed since the review. Review the operation again.",
            AppErrorKind::Validation,
        ));
    }
    let client = access
        .confirmed_operation_client_bound(&target.cluster_context, &reviewed.connection_fingerprint)
        .await?;
    let live = target::read(&client, &reviewed.resource, target).await?;
    if live.resource_version != reviewed.resource_version {
        return Err(write::changed(title));
    }
    // First, so that a lost permission reads as one instead of as a refused dry run.
    access::authorize(&client, &reviewed.resource, target).await?;
    let api = api(&client, &reviewed.resource, target);
    let after = write::dry_run(&api, &target.name, title, &reviewed.patch).await?;
    if plan::reviewed_value(&after)? != reviewed.reviewed_after {
        return Err(AppError::new(
            "The server dry run changed since the review. Review the operation again.",
            AppErrorKind::Validation,
        ));
    }
    if let Some(artifact) = &reviewed.artifact {
        let object = target::reference(target);
        let now = Box::pin(flux_operation::artifact(&client, &object, &live.object)).await?;
        if now.as_ref() != Some(artifact) {
            return Err(AppError::new(
                format!(
                    "{} no longer offers the artifact you reviewed. Review the operation again.",
                    artifact.title
                ),
                AppErrorKind::Validation,
            ));
        }
    }
    access::authorize(&client, &reviewed.resource, target).await?;
    reviews.ensure_active(deadline)?;
    Ok(api)
}

fn api(
    client: &Client,
    resource: &ApiResource,
    target: &FluxOperationTarget,
) -> Api<DynamicObject> {
    Api::namespaced_with(client.clone(), &target.namespace, resource)
}

fn without_operations(target: FluxOperationTarget, unsupported: Unsupported) -> FluxOperationState {
    FluxOperationState {
        target,
        resource_version: None,
        suspended: false,
        unsupported_reason: Some(unsupported.0),
        operations: Vec::new(),
    }
}

/// Lets a client tell a refused write from one whose answer got lost on the way to it.
fn nothing_written(mut error: AppError) -> AppError {
    error.message.insert_str(0, "Nothing was written. ");
    error
}
