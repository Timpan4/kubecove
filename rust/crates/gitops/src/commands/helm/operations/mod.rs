//! Reviewed Helm install, upgrade, rollback and uninstall (ADR 0050).
//!
//! `KubeCove` owns the release record, the order, the permissions and every write. The engine only
//! renders. `state` says what is possible, `prepare` builds the review out of `items`, `hooks` and
//! `crds`, `recheck` repeats every check before the first write and `run` sends the writes.
mod access;
mod crds;
mod digest;
mod hooks;
mod items;
mod live;
mod material;
mod objects;
mod owners;
mod prepare;
mod recheck;
mod record;
mod renderer;
mod run;
mod run_hooks;
mod run_record;
mod state;
mod store;
#[cfg(test)]
mod tests;
mod write;

pub use store::HelmRunRegistry;

use super::charts::HelmChartStore;
use super::sensitive::Sensitive;
use crate::models::{
    AppError, AppErrorKind, HelmOperationConfirmation, HelmOperationKind, HelmOperationPreview,
    HelmOperationRequest, HelmOperationRun, HelmOperationRunRequest, HelmOperationState,
    HelmOperationStateRequest, HelmOperationTarget, HelmStorageKind, PlanItemReviewState,
    PlanObjectRef, PlanOperation,
};
use crate::runtime::{self, State};
use hooks::ReviewedHook;
use kubecove_kube::commands::{ConnectionFingerprint, ReviewStore, ReviewedOperation};
use objects::Release;
use record::RecordPlan;
use renderer::{Bundled, Renderer};
use write::{Expected, Write};

/// What Rust reviewed. Public only as the parameter of [`HelmOperationReviewStore`].
pub struct ReviewedHelmOperation {
    target: HelmOperationTarget,
    operation: HelmOperationKind,
    kubeconfig_env_var: Option<String>,
    source_key: String,
    connection_fingerprint: ConnectionFingerprint,
    storage: HelmStorageKind,
    record: RecordPlan,
    /// Every object the review looked at, as it was then.
    expected: Vec<Expected>,
    items: Vec<ReviewedItem>,
    hooks: Vec<ReviewedHook>,
    crds: Vec<ReviewedCrd>,
    /// Hides values in what Kubernetes answers during the run.
    sensitive: Sensitive,
}

struct ReviewedItem {
    id: String,
    operation: PlanOperation,
    target: PlanObjectRef,
    review: PlanItemReviewState,
    reason: Option<String>,
    /// The namespace of a new release, which has to exist before its record.
    before_record: bool,
    /// Present only when the item is ready.
    write: Option<Write>,
}

struct ReviewedCrd {
    id: String,
    name: String,
    write: Option<Write>,
}

impl ReviewedHelmOperation {
    fn release(&self) -> Release<'_> {
        Release {
            name: &self.target.name,
            namespace: &self.target.namespace,
        }
    }
}

impl ReviewedOperation for ReviewedHelmOperation {
    const LABEL: &'static str = "Helm operation";
}

/// The one pending, single-use Helm review owned by a backend session.
pub type HelmOperationReviewStore = ReviewStore<ReviewedHelmOperation>;

pub async fn get_helm_operation_state(
    request: HelmOperationStateRequest,
    runs: State<'_, HelmRunRegistry>,
) -> Result<HelmOperationState, AppError> {
    let renderer = Bundled { charts: None };
    Box::pin(state::read(request, &renderer, runs.inner())).await
}

pub async fn preview_helm_operation(
    request: HelmOperationRequest,
    reviews: State<'_, HelmOperationReviewStore>,
    charts: State<'_, HelmChartStore>,
    runs: State<'_, HelmRunRegistry>,
) -> Result<HelmOperationPreview, AppError> {
    let renderer = Bundled {
        charts: Some(charts.inner()),
    };
    preview_with(request, reviews.inner(), &renderer, runs.inner()).await
}

async fn preview_with(
    request: HelmOperationRequest,
    reviews: &HelmOperationReviewStore,
    renderer: &dyn Renderer,
    runs: &HelmRunRegistry,
) -> Result<HelmOperationPreview, AppError> {
    state::validate(&request.target)?;
    let review_id = reviews.begin()?;
    let prepared = Box::pin(prepare::prepare(request, renderer, runs)).await;
    match prepared {
        Ok((mut preview, Some(reviewed))) => {
            reviews.complete(&review_id, reviewed)?;
            preview.review_id = Some(review_id);
            Ok(preview)
        }
        Ok((preview, None)) => {
            reviews.discard(&review_id);
            Ok(preview)
        }
        Err(error) => {
            reviews.discard(&review_id);
            Err(error)
        }
    }
}

/// Takes the review, checks everything in it again and returns while the run goes on. The run has
/// the ID of its review, so a client that lost this answer can still read the run and never has to
/// confirm again.
pub async fn start_helm_operation(
    confirmation: HelmOperationConfirmation,
    reviews: State<'_, HelmOperationReviewStore>,
    runs: State<'_, HelmRunRegistry>,
) -> Result<HelmOperationRun, AppError> {
    let review_id = confirmation.review_id;
    if reviews.was_consumed(&review_id) || runs.get(&review_id).is_some() {
        // Its first confirmation may have written, so this must not read as a refusal.
        return Err(AppError::new(
            "This review was already used. Look at the Helm runs before you start a new review.",
            AppErrorKind::ConfirmationRequired,
        ));
    }
    // Before the review is used up, so that it can still be confirmed later.
    runs.check_room().map_err(nothing_written)?;
    let (reviewed, deadline) = reviews.consume(&review_id).map_err(nothing_written)?;
    Box::pin(recheck::recheck(&reviewed))
        .await
        .map_err(nothing_written)?;
    // Expiry and the end of the session can both happen during those calls.
    reviews.ensure_active(deadline).map_err(nothing_written)?;
    let (started, handle) = runs.insert(review_id, &reviewed).map_err(nothing_written)?;
    runtime::spawn(run::execute(reviewed, handle));
    Ok(started)
}

pub fn get_helm_operation_run(
    request: HelmOperationRunRequest,
    runs: State<'_, HelmRunRegistry>,
) -> Result<HelmOperationRun, AppError> {
    runs.get(&request.run_id).ok_or_else(store::unknown_run)
}

/// The runs that this session still keeps, newest first.
pub fn list_helm_operation_runs(
    runs: State<'_, HelmRunRegistry>,
) -> Result<Vec<HelmOperationRun>, AppError> {
    Ok(runs.list())
}

/// Starts nothing after the step in flight. A finished run stays as it is.
pub fn stop_helm_operation_run(
    request: HelmOperationRunRequest,
    runs: State<'_, HelmRunRegistry>,
) -> Result<HelmOperationRun, AppError> {
    runs.stop(&request.run_id)
}

/// Lets a client tell a refused start from one whose answer got lost.
fn nothing_written(mut error: AppError) -> AppError {
    error.message.insert_str(0, "Nothing was written. ");
    error
}
