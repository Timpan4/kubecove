//! The Helm runs of one backend session. They follow the Plan runs (ADR 0045): a run lives here and
//! not with the client that started it, and it never starts again.
use super::{ReviewedHelmOperation, record::RecordEnd};
use crate::models::{
    AppError, AppErrorKind, HelmCrdOutcome, HelmHookOutcome, HelmOperationKind, HelmOperationRun,
    HelmOperationTarget, HelmRecordOutcome, HelmReleaseCondition, PlanItemOutcome,
    PlanItemOutcomeState as Outcome, PlanItemReviewState, PlanRunState,
};
use chrono::{SecondsFormat, Utc};
use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use tokio::sync::watch;

const MAX_ACTIVE_RUNS: usize = 4;
/// Active and finished runs. The oldest finished run makes room for a new one.
const MAX_KEPT_RUNS: usize = 16;

#[derive(Default)]
pub struct HelmRunRegistry {
    inner: Arc<Registry>,
}

#[derive(Default)]
struct Registry {
    /// Oldest first.
    runs: Mutex<Vec<Entry>>,
    closed: Flag,
}

struct Entry {
    run: HelmOperationRun,
    stop: Arc<Flag>,
}

/// Raised once and never lowered.
#[derive(Default)]
struct Flag(watch::Sender<bool>);

impl Flag {
    fn raise(&self) {
        self.0.send_replace(true);
    }

    fn is_raised(&self) -> bool {
        *self.0.borrow()
    }

    async fn raised(&self) {
        let mut receiver = self.0.subscribe();
        // Fails only without a sender, and `self` holds it.
        let _ = receiver.wait_for(|raised| *raised).await;
    }
}

impl Registry {
    fn runs(&self) -> MutexGuard<'_, Vec<Entry>> {
        self.runs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn check_room(&self, runs: &[Entry]) -> Result<(), AppError> {
        if self.closed.is_raised() {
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
                format!("{MAX_ACTIVE_RUNS} Helm operations are running. Wait for one to finish."),
                AppErrorKind::Validation,
            ));
        }
        Ok(())
    }
}

impl HelmRunRegistry {
    /// Ends the session. A request in flight still finishes, and nothing is sent after it.
    pub fn close(&self) {
        // Under the lock, so that a start in progress sees either no close or all of it.
        let _runs = self.inner.runs();
        self.inner.closed.raise();
    }

    pub(super) fn get(&self, run_id: &str) -> Option<HelmOperationRun> {
        self.inner
            .runs()
            .iter()
            .find(|entry| entry.run.run_id == run_id)
            .map(|entry| entry.run.clone())
    }

    /// Newest first.
    pub(super) fn list(&self) -> Vec<HelmOperationRun> {
        self.inner
            .runs()
            .iter()
            .rev()
            .map(|entry| entry.run.clone())
            .collect()
    }

    /// Whether a run of this session has not ended on the release.
    pub(super) fn works_on(&self, target: &HelmOperationTarget) -> bool {
        works_on(&self.inner.runs(), target)
    }

    pub(super) fn stop(&self, run_id: &str) -> Result<HelmOperationRun, AppError> {
        let mut runs = self.inner.runs();
        let entry = runs
            .iter_mut()
            .find(|entry| entry.run.run_id == run_id)
            .ok_or_else(unknown_run)?;
        if entry.run.finished_at.is_none() {
            entry.stop.raise();
            entry.run.state = PlanRunState::Stopping;
        }
        Ok(entry.run.clone())
    }

    pub(super) fn check_room(&self) -> Result<(), AppError> {
        self.inner.check_room(&self.inner.runs())
    }

    pub(super) fn insert(
        &self,
        run_id: String,
        reviewed: &ReviewedHelmOperation,
    ) -> Result<(HelmOperationRun, RunHandle), AppError> {
        let mut runs = self.inner.runs();
        self.inner.check_room(&runs)?;
        if reviewed.operation == HelmOperationKind::Rollback && works_on(&runs, &reviewed.target) {
            return Err(AppError::new(
                "Another operation of this session still works on this release. Wait for it to end.",
                AppErrorKind::Validation,
            ));
        }
        if runs.len() >= MAX_KEPT_RUNS
            && let Some(oldest) = runs
                .iter()
                .position(|entry| entry.run.finished_at.is_some())
        {
            runs.remove(oldest);
        }
        let run = first_state(run_id.clone(), reviewed);
        let stop = Arc::<Flag>::default();
        runs.push(Entry {
            run: run.clone(),
            stop: Arc::clone(&stop),
        });
        let handle = RunHandle {
            registry: Arc::clone(&self.inner),
            run_id,
            stop,
            conclusion: None,
        };
        Ok((run, handle))
    }
}

fn works_on(runs: &[Entry], target: &HelmOperationTarget) -> bool {
    runs.iter()
        .any(|entry| entry.run.finished_at.is_none() && entry.run.target == *target)
}

pub(super) fn unknown_run() -> AppError {
    AppError::new("This session has no such Helm run.", AppErrorKind::NotFound)
}

fn first_state(run_id: String, reviewed: &ReviewedHelmOperation) -> HelmOperationRun {
    let record = &reviewed.record;
    HelmOperationRun {
        run_id,
        target: reviewed.target.clone(),
        operation: reviewed.operation,
        state: PlanRunState::Running,
        message: "Writing the release record.".into(),
        record: HelmRecordOutcome {
            revision: Some(record.revision),
            // An uninstall changes a record that exists. Another one is not stored yet.
            status: record
                .reviewed
                .iter()
                .find(|stored| record.end != RecordEnd::Deployed && stored.name == record.name)
                .map_or(HelmReleaseCondition::Unknown, |stored| stored.status),
            state: Outcome::Pending,
            message: None,
        },
        items: reviewed
            .items
            .iter()
            .map(|item| PlanItemOutcome {
                id: item.id.clone(),
                operation: item.operation,
                target: item.target.clone(),
                state: match item.review {
                    PlanItemReviewState::Ready => Outcome::Pending,
                    PlanItemReviewState::Unchanged => Outcome::Unchanged,
                    _ => Outcome::Excluded,
                },
                message: item.reason.clone(),
                uid: None,
                changed_at: None,
            })
            .collect(),
        hooks: reviewed
            .hooks
            .iter()
            .map(|hook| HelmHookOutcome {
                id: hook.id.clone(),
                event: hook.event,
                target: hook.write.target.reference(),
                state: Outcome::Pending,
                message: None,
            })
            .collect(),
        crds: reviewed
            .crds
            .iter()
            .map(|crd| HelmCrdOutcome {
                id: crd.id.clone(),
                name: crd.name.clone(),
                state: if crd.write.is_some() {
                    Outcome::Pending
                } else {
                    Outcome::Excluded
                },
                message: None,
            })
            .collect(),
        started_at: now(),
        finished_at: None,
    }
}

/// One line of a run, by its place in the review.
#[derive(Clone, Copy)]
pub(super) enum Step {
    Crd(usize),
    Hook(usize),
    Item(usize),
}

/// Why nothing more may start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Ending {
    Failed,
    HookFailed,
    Unconfirmed,
    Stopped,
    SessionEnded,
}

/// How one step ended.
pub(super) struct StepResult {
    pub(super) state: Outcome,
    pub(super) message: Option<String>,
    pub(super) uid: Option<String>,
}

impl StepResult {
    pub(super) fn new(state: Outcome, message: impl Into<String>) -> Self {
        Self {
            state,
            message: Some(message.into()),
            uid: None,
        }
    }

    pub(super) fn applied(uid: Option<String>) -> Self {
        Self {
            state: Outcome::Applied,
            message: None,
            uid,
        }
    }

    pub(super) fn failed(message: impl Into<String>) -> Self {
        Self::new(Outcome::Failed, message)
    }
}

/// The running side of one run. Dropping it finishes the run, also when its task was cut short.
pub(super) struct RunHandle {
    registry: Arc<Registry>,
    run_id: String,
    stop: Arc<Flag>,
    conclusion: Option<String>,
}

impl RunHandle {
    /// Whether another write may start.
    pub(super) fn may_start(&self) -> Result<(), Ending> {
        if self.session_ended() {
            Err(Ending::SessionEnded)
        } else if self.stop.is_raised() {
            Err(Ending::Stopped)
        } else {
            Ok(())
        }
    }

    pub(super) fn begin(&self, step: Step) -> Result<(), Ending> {
        // Under the lock of `stop` and `close`, so that they never miss a step that starts.
        self.update(|run| {
            self.may_start()?;
            set(
                run,
                step,
                StepResult {
                    state: Outcome::Running,
                    message: None,
                    uid: None,
                },
            );
            Ok(())
        })
        .unwrap_or(Err(Ending::SessionEnded))
    }

    /// Says what the running step waits for.
    pub(super) fn progress(&self, step: Step, message: &str) {
        self.settle(step, StepResult::new(Outcome::Running, message));
    }

    pub(super) fn settle(&self, step: Step, result: StepResult) {
        self.update(|run| set(run, step, result));
    }

    /// Adds a sentence to a step that has its result.
    pub(super) fn amend(&self, step: Step, state: Outcome, sentence: &str) {
        self.update(|run| {
            let before = match step {
                Step::Hook(index) => run.hooks.get(index).and_then(|hook| hook.message.clone()),
                Step::Item(index) => run.items.get(index).and_then(|item| item.message.clone()),
                Step::Crd(index) => run.crds.get(index).and_then(|crd| crd.message.clone()),
            };
            let message = match before {
                Some(before) => format!("{before} {sentence}"),
                None => sentence.to_owned(),
            };
            set(run, step, StepResult::new(state, message));
        });
    }

    pub(super) fn say(&self, message: &str) {
        self.update(|run| message.clone_into(&mut run.message));
    }

    pub(super) fn record(&self, change: impl FnOnce(&mut HelmRecordOutcome)) {
        self.update(|run| change(&mut run.record));
    }

    /// Finishes the run.
    pub(super) fn conclude(mut self, message: String) {
        self.conclusion = Some(message);
    }

    pub(super) fn session_ended(&self) -> bool {
        self.registry.closed.is_raised()
    }

    /// Waits for something that was already sent, so a stop does not cut it short. `false` when the
    /// session ends.
    pub(super) async fn pause(&self, duration: Duration) -> bool {
        tokio::select! {
            biased;
            () = self.registry.closed.raised() => false,
            () = tokio::time::sleep(duration) => true,
        }
    }

    fn update<T>(&self, change: impl FnOnce(&mut HelmOperationRun) -> T) -> Option<T> {
        self.registry
            .runs()
            .iter_mut()
            .find(|entry| entry.run.run_id == self.run_id)
            .map(|entry| change(&mut entry.run))
    }
}

impl Drop for RunHandle {
    fn drop(&mut self) {
        let not_started = match self.may_start() {
            Err(Ending::SessionEnded) => "The session ended before this step.",
            Err(_) => "The operation was stopped before this step.",
            Ok(()) => "An earlier step ended the operation.",
        };
        let asked_to_stop = self.stop.is_raised();
        let conclusion = self.conclusion.take();
        self.update(|run| finish(run, asked_to_stop, not_started, conclusion));
    }
}

fn finish(
    run: &mut HelmOperationRun,
    asked_to_stop: bool,
    not_started: &str,
    conclusion: Option<String>,
) {
    let record = (&mut run.record.state, &mut run.record.message);
    let steps = run
        .items
        .iter_mut()
        .map(|item| (&mut item.state, &mut item.message))
        .chain(
            run.hooks
                .iter_mut()
                .map(|hook| (&mut hook.state, &mut hook.message)),
        )
        .chain(
            run.crds
                .iter_mut()
                .map(|crd| (&mut crd.state, &mut crd.message)),
        )
        .chain([record]);
    let mut left_out = false;
    let mut trouble = false;
    for (state, message) in steps {
        match state {
            Outcome::Pending => {
                *state = Outcome::NotStarted;
                message.get_or_insert_with(|| not_started.to_owned());
            }
            // Only when the task was cut short. Its request may have been sent.
            Outcome::Running => {
                *state = Outcome::Unconfirmed;
                *message = Some("The run ended before this step had a result.".into());
            }
            _ => {}
        }
        left_out |= *state == Outcome::NotStarted;
        trouble |= matches!(state, Outcome::Failed | Outcome::Unconfirmed);
    }
    run.state = if asked_to_stop && left_out {
        PlanRunState::Stopped
    } else if left_out || trouble {
        PlanRunState::Partial
    } else {
        PlanRunState::Completed
    };
    run.message = conclusion.unwrap_or_else(|| {
        "The run ended without a result. Check the release before you start a new review.".into()
    });
    run.finished_at = Some(now());
}

fn set(run: &mut HelmOperationRun, step: Step, result: StepResult) {
    match step {
        Step::Item(index) => {
            if let Some(item) = run.items.get_mut(index) {
                item.state = result.state;
                item.message = result.message;
                item.uid = result.uid;
                item.changed_at = Some(now());
            }
        }
        Step::Hook(index) => {
            if let Some(hook) = run.hooks.get_mut(index) {
                hook.state = result.state;
                hook.message = result.message;
            }
        }
        Step::Crd(index) => {
            if let Some(crd) = run.crds.get_mut(index) {
                crd.state = result.state;
                crd.message = result.message;
            }
        }
    }
}

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}
