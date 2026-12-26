//! The runs of one backend session. A run lives here and not with the client that started it, so a
//! client that reconnects reads it again.

use super::{PlanReviewStore, ReviewedPlan, run};
use crate::models::{
    AppError, AppErrorKind, PlanConfirmation, PlanItemOutcome, PlanItemOutcomeState,
    PlanItemReviewState, PlanRun, PlanRunRequest, PlanRunState,
};
use crate::runtime::{self, State};
use chrono::{SecondsFormat, Utc};
use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use tokio_util::sync::CancellationToken;

const MAX_ACTIVE_RUNS: usize = 4;
/// Active and finished runs. The oldest finished run makes room for a new one.
const MAX_KEPT_RUNS: usize = 16;

#[derive(Default)]
pub struct PlanRunRegistry {
    inner: Arc<Registry>,
}

#[derive(Default)]
struct Registry {
    /// Oldest first.
    runs: Mutex<Vec<Entry>>,
    closed: CancellationToken,
}

struct Entry {
    run: PlanRun,
    stop: CancellationToken,
}

impl Registry {
    fn runs(&self) -> MutexGuard<'_, Vec<Entry>> {
        self.runs.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl PlanRunRegistry {
    /// Ends the session. A request in flight still finishes, and nothing is sent after it.
    pub fn close(&self) {
        // Under the lock, so that a start in progress sees either no close or all of it.
        let _runs = self.inner.runs();
        self.inner.closed.cancel();
    }

    fn get(&self, run_id: &str) -> Option<PlanRun> {
        self.inner
            .runs()
            .iter()
            .find(|entry| entry.run.run_id == run_id)
            .map(|entry| entry.run.clone())
    }

    fn check_room(&self) -> Result<(), AppError> {
        self.check_entries(&self.inner.runs())
    }

    fn check_entries(&self, runs: &[Entry]) -> Result<(), AppError> {
        if self.inner.closed.is_cancelled() {
            return Err(AppError::new(
                "The session has ended.",
                AppErrorKind::ConfirmationRequired,
            ));
        }
        let active = runs
            .iter()
            .filter(|entry| entry.run.finished_at.is_none())
            .count();
        if active >= MAX_ACTIVE_RUNS {
            return Err(AppError::new(
                format!("{MAX_ACTIVE_RUNS} Plans are running. Wait for one to finish."),
                AppErrorKind::Validation,
            ));
        }
        Ok(())
    }

    fn insert(
        &self,
        run_id: String,
        plan: &ReviewedPlan,
    ) -> Result<(PlanRun, RunHandle), AppError> {
        let mut runs = self.inner.runs();
        self.check_entries(&runs)?;
        if runs.len() >= MAX_KEPT_RUNS
            && let Some(oldest) = runs
                .iter()
                .position(|entry| entry.run.finished_at.is_some())
        {
            runs.remove(oldest);
        }
        let run = PlanRun {
            run_id: run_id.clone(),
            kind: plan.kind,
            cluster_context: plan.cluster_context.clone(),
            input_digest: plan.input_digest.clone(),
            state: PlanRunState::Running,
            items: plan
                .items
                .iter()
                .map(|item| PlanItemOutcome {
                    id: item.id.clone(),
                    operation: item.operation,
                    target: item.target.clone(),
                    state: match item.review {
                        PlanItemReviewState::Ready => PlanItemOutcomeState::Pending,
                        PlanItemReviewState::Unchanged => PlanItemOutcomeState::Unchanged,
                        _ => PlanItemOutcomeState::Excluded,
                    },
                    message: item.reason.clone(),
                    uid: None,
                    changed_at: None,
                })
                .collect(),
            started_at: now(),
            finished_at: None,
        };
        let stop = CancellationToken::new();
        runs.push(Entry {
            run: run.clone(),
            stop: stop.clone(),
        });
        let handle = RunHandle {
            registry: Arc::clone(&self.inner),
            run_id,
            stop,
        };
        Ok((run, handle))
    }
}

/// How one item ended.
pub(super) struct ItemResult {
    pub(super) state: PlanItemOutcomeState,
    pub(super) message: Option<String>,
    pub(super) uid: Option<String>,
    /// The cause concerns the whole Plan, so no later item may start.
    pub(super) stops_plan: bool,
}

/// The running side of one run. Dropping it finishes the run, also when its task was cut short.
pub(super) struct RunHandle {
    registry: Arc<Registry>,
    run_id: String,
    stop: CancellationToken,
}

impl RunHandle {
    /// Marks the item as running, unless a stop or the end of the session came first.
    pub(super) fn begin_item(&self, index: usize) -> bool {
        self.update(|run, stopped| {
            if stopped {
                return false;
            }
            set(run, index, PlanItemOutcomeState::Running, None);
            true
        })
        .unwrap_or(false)
    }

    /// Says what the running item waits for.
    pub(super) fn progress(&self, index: usize, message: String) {
        self.update(|run, _| set(run, index, PlanItemOutcomeState::Running, Some(message)));
    }

    pub(super) fn settle(&self, index: usize, result: ItemResult) {
        self.update(|run, _| {
            set(run, index, result.state, result.message);
            if let Some(item) = run.items.get_mut(index) {
                item.uid = result.uid;
            }
        });
    }

    pub(super) fn session_ended(&self) -> bool {
        self.registry.closed.is_cancelled()
    }

    /// Waits, and returns `false` early on a stop or the end of the session.
    pub(super) async fn pause(&self, duration: Duration) -> bool {
        tokio::select! {
            biased;
            () = self.registry.closed.cancelled() => false,
            () = self.stop.cancelled() => false,
            () = tokio::time::sleep(duration) => true,
        }
    }

    /// Like [`Self::pause`] for a write that was sent: a stop does not cut it short.
    pub(super) async fn pause_in_flight(&self, duration: Duration) -> bool {
        tokio::select! {
            biased;
            () = self.registry.closed.cancelled() => false,
            () = tokio::time::sleep(duration) => true,
        }
    }

    /// `change` also gets whether nothing more may start.
    fn update<T>(&self, change: impl FnOnce(&mut PlanRun, bool) -> T) -> Option<T> {
        let mut runs = self.registry.runs();
        let stopped = self.stop.is_cancelled() || self.registry.closed.is_cancelled();
        runs.iter_mut()
            .find(|entry| entry.run.run_id == self.run_id)
            .map(|entry| change(&mut entry.run, stopped))
    }
}

impl Drop for RunHandle {
    fn drop(&mut self) {
        let asked_to_stop = self.stop.is_cancelled();
        let not_started = if self.session_ended() {
            "The session ended before this item."
        } else if asked_to_stop {
            "The Plan was stopped before this item."
        } else {
            "An earlier item stopped the Plan."
        };
        self.update(|run, _| finish(run, asked_to_stop, not_started));
    }
}

fn finish(run: &mut PlanRun, asked_to_stop: bool, not_started: &str) {
    for index in 0..run.items.len() {
        match run.items[index].state {
            PlanItemOutcomeState::Pending => set(
                run,
                index,
                PlanItemOutcomeState::NotStarted,
                Some(not_started.into()),
            ),
            // Only when the task was cut short. Its request may have been sent.
            PlanItemOutcomeState::Running => set(
                run,
                index,
                PlanItemOutcomeState::Unconfirmed,
                Some("The run ended before this item had a result. Check the object.".into()),
            ),
            _ => {}
        }
    }
    let any = |state: PlanItemOutcomeState| run.items.iter().any(|item| item.state == state);
    let left_out = any(PlanItemOutcomeState::NotStarted);
    run.state = if asked_to_stop && left_out {
        PlanRunState::Stopped
    } else if left_out
        || any(PlanItemOutcomeState::Failed)
        || any(PlanItemOutcomeState::Unconfirmed)
    {
        PlanRunState::Partial
    } else {
        PlanRunState::Completed
    };
    run.finished_at = Some(now());
}

fn set(run: &mut PlanRun, index: usize, state: PlanItemOutcomeState, message: Option<String>) {
    if let Some(item) = run.items.get_mut(index) {
        item.state = state;
        item.message = message;
        item.changed_at = Some(now());
    }
}

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// Takes the review, checks the connection and the guard, and returns while the run goes on. The
/// run has the ID of its review, so a client that lost this answer can still read the run and
/// never has to confirm again.
pub async fn start_plan(
    confirmation: PlanConfirmation,
    reviews: State<'_, PlanReviewStore>,
    runs: State<'_, PlanRunRegistry>,
) -> Result<PlanRun, AppError> {
    let review_id = confirmation.review_id;
    if reviews.was_consumed(&review_id) || runs.get(&review_id).is_some() {
        return Err(AppError::new(
            "This review was already used. Look at the Plan runs before you start a new review.",
            AppErrorKind::ConfirmationRequired,
        ));
    }
    // Before the review is used up, so that it can still be confirmed later.
    runs.check_room().map_err(nothing_written)?;
    let (plan, deadline) = reviews.consume(&review_id).map_err(nothing_written)?;
    let client = Box::pin(run::bound_client(&plan))
        .await
        .map_err(nothing_written)?;
    if let Some(guard) = &plan.guard {
        guard(client).await.map_err(nothing_written)?;
    }
    // Expiry and the end of the session can both happen during those calls.
    reviews.ensure_active(deadline).map_err(nothing_written)?;
    let (started, handle) = runs.insert(review_id, &plan).map_err(nothing_written)?;
    runtime::spawn(run::execute(plan, handle));
    Ok(started)
}

pub fn get_plan_run(
    request: PlanRunRequest,
    runs: State<'_, PlanRunRegistry>,
) -> Result<PlanRun, AppError> {
    runs.get(&request.run_id).ok_or_else(unknown_run)
}

/// The runs that this session still keeps, newest first.
pub fn list_plan_runs(runs: State<'_, PlanRunRegistry>) -> Result<Vec<PlanRun>, AppError> {
    Ok(runs
        .inner
        .runs()
        .iter()
        .rev()
        .map(|entry| entry.run.clone())
        .collect())
}

/// Starts nothing after the item in flight. A finished run stays as it is.
pub fn stop_plan_run(
    request: PlanRunRequest,
    runs: State<'_, PlanRunRegistry>,
) -> Result<PlanRun, AppError> {
    let mut entries = runs.inner.runs();
    let entry = entries
        .iter_mut()
        .find(|entry| entry.run.run_id == request.run_id)
        .ok_or_else(unknown_run)?;
    if entry.run.finished_at.is_none() {
        entry.stop.cancel();
        entry.run.state = PlanRunState::Stopping;
    }
    Ok(entry.run.clone())
}

fn unknown_run() -> AppError {
    AppError::new("This session has no such Plan run.", AppErrorKind::NotFound)
}

/// Lets a client tell a refused start from one whose answer got lost.
fn nothing_written(mut error: AppError) -> AppError {
    error.message.insert_str(0, "Nothing was written. ");
    error
}
