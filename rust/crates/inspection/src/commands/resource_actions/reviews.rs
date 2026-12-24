use super::state::{action_review_value, action_value};
use crate::commands::{ConnectionFingerprint, ReviewStore, ReviewedOperation};
use crate::models::{AppError, AppErrorKind, ResourceActionRequest};
use kube::api::DynamicObject;
use serde_json::Value;
use tokio::time::Instant;

/// Public only as the parameter of [`ResourceActionReviewStore`].
pub struct ReviewedResourceAction {
    pub(super) request: ResourceActionRequest,
    pub(super) source_key: String,
    pub(super) connection_fingerprint: ConnectionFingerprint,
    pub(super) uid: String,
    pub(super) resource_version: String,
    pub(super) revision_identity: Option<(String, String)>,
    pub(super) patch: Option<Value>,
    pub(super) reviewed_after: Option<Value>,
}

pub(super) fn require_reviewed_after(reviewed_after: Option<&Value>) -> Result<&Value, AppError> {
    reviewed_after.ok_or_else(|| {
        AppError::new(
            "reviewed resource dry-run result is missing",
            AppErrorKind::Internal,
        )
    })
}

pub(super) fn ensure_dry_run_matches_review(
    reviewed_after: &Value,
    dry_run: &DynamicObject,
) -> Result<(), AppError> {
    let after = action_review_value(&action_value(dry_run)?);
    if reviewed_after != &after {
        return Err(AppError::new(
            "server dry-run result changed since the action was reviewed; review the action again",
            AppErrorKind::Validation,
        ));
    }
    Ok(())
}

pub(super) fn validate_review_guard(
    expected_uid: &str,
    expected_resource_version: &str,
    uid: &str,
    resource_version: &str,
) -> Result<(), AppError> {
    if expected_uid != uid || expected_resource_version != resource_version {
        return Err(AppError::new(
            "resource changed since the action was reviewed",
            AppErrorKind::Validation,
        ));
    }
    Ok(())
}

impl ReviewedOperation for ReviewedResourceAction {
    const LABEL: &'static str = "resource action";
}

/// The one pending, single-use resource-action review owned by a backend session.
pub type ResourceActionReviewStore = ReviewStore<ReviewedResourceAction>;

pub(super) async fn authorize_write(
    reviews: &ResourceActionReviewStore,
    client: kube::Client,
    request: &ResourceActionRequest,
    deadline: Instant,
) -> Result<(), AppError> {
    let (_, verb, resource) = super::state::permissions_for_kind(&request.target.kind)
        .into_iter()
        .find(|(action, _, _)| *action == request.action)
        .ok_or_else(|| AppError::new("unsupported resource action", AppErrorKind::Forbidden))?;
    match super::state::access_review(client, &request.target, verb, resource).await {
        Ok(true) => reviews.ensure_active(deadline),
        Ok(false) => Err(AppError::new(
            format!("Kubernetes denied {verb} {resource}"),
            AppErrorKind::Forbidden,
        )),
        Err(_) => Err(AppError::new(
            format!("could not verify permission to {verb} {resource}, review the action again"),
            AppErrorKind::Forbidden,
        )),
    }
}
