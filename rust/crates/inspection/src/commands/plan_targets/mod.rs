//! Turns a Plan request into reviewed items (ADR 0045). Each source of targets has its own file.
//! The Plan engine in `kubecove_kube::commands::plan` checks, stores and runs the items.

mod bulk;
mod drain;
mod manifests;

use crate::commands::BackendCancellationRegistry;
use crate::models::{AppError, AppErrorKind, PlanIntent, PlanKind, PlanPreview, PlanRequest};
use crate::runtime::State;
use kubecove_kube::commands::{PlanReviewStore, plan::PlanReviewer};

/// Checks every object and writes nothing. Leaving the workspace cancels it, because the preview
/// client belongs to the workspace's client generation. The request has no cancellation ID.
pub async fn preview_plan(
    request: PlanRequest,
    reviews: State<'_, PlanReviewStore>,
    _cancellations: State<'_, BackendCancellationRegistry>,
) -> Result<PlanPreview, AppError> {
    let input = serde_json::to_vec(&(&request.intent, request.on_failure))
        .map_err(|error| AppError::new(error.to_string(), AppErrorKind::Serialization))?;
    let kind = match &request.intent {
        PlanIntent::Manifests { .. } => PlanKind::Manifests,
        PlanIntent::BulkAction { .. } => PlanKind::BulkAction,
        PlanIntent::NodeDrain { .. } => PlanKind::NodeDrain,
    };
    let mut reviewer = Box::pin(PlanReviewer::begin(
        reviews.inner(),
        &request.cluster_context,
        request.kubeconfig_env_var.as_deref(),
        kind,
        request.on_failure,
        request.yaml_encoding,
    ))
    .await?;
    match &request.intent {
        PlanIntent::Manifests {
            files,
            kustomize_entry,
            default_namespace,
        } => {
            Box::pin(manifests::review(
                &mut reviewer,
                files,
                kustomize_entry.as_deref(),
                default_namespace.as_deref(),
            ))
            .await?;
        }
        PlanIntent::BulkAction {
            action,
            targets,
            edits,
        } => {
            Box::pin(bulk::review(
                &mut reviewer,
                *action,
                targets,
                edits.as_ref(),
            ))
            .await?;
        }
        PlanIntent::NodeDrain { node, uid, options } => {
            Box::pin(drain::review(&mut reviewer, node, uid, options)).await?;
        }
    }
    reviewer.complete(reviews.inner(), &input)
}
