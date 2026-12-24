//! Accepted submissions remain owned by the workspace after their detail closes.
use super::super::{Inspector, controls, detail::ResourceDetail, recovery, request::InFlight};
use crate::targets::TestSupportExt;
use crate::{backend::ArgoInspection, ui};
use gpui_kit::{Context, Div, div, prelude::*};
use kubecove_lib::models::{
    AppError, ArgoApplicationInspector, ArgoApplicationRef, ArgoOperationRequest, RecoveryAction,
};
use std::time::{Duration, Instant};

pub(super) const TERMINATED: &str =
    "Argo CD ended the operation. Resources it already applied may remain.";
const FINISHED_FIRST: &str =
    "The operation succeeded before it was terminated, so what it applied remains.";
pub(super) const NO_NEW_OPERATION: &str =
    "Argo CD reports no new operation. Review again before you submit another.";

/// One accepted operation, observed until Argo CD reports its end. Replacing or
/// dropping the outcome cancels its observation.
pub(super) struct Outcome {
    observation: Observation,
    /// `None` for a submission that ended unaccepted after its detail closed.
    _observer: Option<InFlight>,
    request: ArgoOperationRequest,
    baseline: ArgoApplicationInspector,
}
/// What the observer knows about an accepted operation.
enum Observation {
    /// Argo CD has not finished it. `read_error` holds the last failed read, which
    /// offers a manual retry beside the automatic one.
    Waiting {
        saw_pending: bool,
        read_error: Option<String>,
        /// Set while nobody knows whether Argo CD stored the operation.
        lost: Option<LostAnswer>,
    },
    Finished(String),
    /// Another Application took the name, which the user has to learn there.
    Replaced,
}
/// A refresh that was sent and got no answer. Every other operation has a recovery panel for it.
#[derive(Clone)]
struct LostAnswer {
    message: String,
    /// A read that starts from here on can show that Argo CD did not store it.
    arrives_by: Instant,
}
impl Observation {
    fn message(&self) -> String {
        match self {
            Observation::Waiting {
                read_error,
                lost: Some(lost),
                ..
            } => {
                let waiting = recovery::waiting(RecoveryAction::ArgoSync);
                let unread = read_error
                    .as_ref()
                    .map(|error| format!(" The current state could not be read. {error}"));
                format!("{waiting} {}{}", lost.message, unread.unwrap_or_default())
            }
            Observation::Waiting {
                read_error: Some(error),
                ..
            } => format!(
                "Operation accepted; current status unavailable. Retrying observation. {error}"
            ),
            Observation::Waiting { .. } => "Accepted; waiting for Argo CD to complete".into(),
            Observation::Finished(message) => message.clone(),
            Observation::Replaced => {
                "Application was replaced. The previous operation's outcome is unknown.".into()
            }
        }
    }
    fn waiting(&self) -> bool {
        matches!(self, Observation::Waiting { .. })
    }
    /// Whether the user may want to read the state before the next read does.
    fn refreshable(&self) -> bool {
        matches!(
            self,
            Observation::Waiting {
                read_error: Some(_),
                ..
            } | Observation::Waiting { lost: Some(_), .. }
        )
    }
    /// What a new read shows. An unanswered operation that Argo CD does not show stays unanswered
    /// until a read that `started` late enough does not show it either.
    fn after(self, next: Observation, started: Instant) -> Observation {
        match (self, next) {
            (
                Observation::Waiting {
                    lost: Some(lost), ..
                },
                Observation::Waiting {
                    saw_pending: false,
                    read_error,
                    ..
                },
            ) => {
                if read_error.is_none() && started >= lost.arrives_by {
                    Observation::Finished(NO_NEW_OPERATION.into())
                } else {
                    Observation::Waiting {
                        saw_pending: false,
                        read_error,
                        lost: Some(lost),
                    }
                }
            }
            (_, next) => next,
        }
    }
}
/// One observation read. `saw_pending` records whether Argo CD has reported the
/// operation as pending since it was accepted.
fn observe(
    saw_pending: bool,
    request: &ArgoOperationRequest,
    baseline: &ArgoApplicationInspector,
    read: Result<ArgoApplicationInspector, AppError>,
) -> Observation {
    let snapshot = match read {
        Ok(snapshot) => snapshot,
        Err(error) => {
            return Observation::Waiting {
                saw_pending,
                read_error: Some(error.message),
                lost: None,
            };
        }
    };
    if baseline.application.uid.is_some() && baseline.application.uid != snapshot.application.uid {
        return Observation::Replaced;
    }
    let refresh = matches!(request.action.as_str(), "refresh" | "hardRefresh");
    let phase = text(&snapshot.operation_state, "phase");
    let active = operation_active(&snapshot);
    if request.action == "terminate" {
        // Argo CD records a terminated operation as failed, which is what was asked for.
        if active && started_at(&snapshot) == started_at(baseline) {
            return Observation::Waiting {
                saw_pending: true,
                read_error: None,
                lost: None,
            };
        }
        let finished_first =
            phase == Some("Succeeded") && started_at(&snapshot) == started_at(baseline);
        let result = if finished_first {
            FINISHED_FIRST
        } else {
            TERMINATED
        };
        return Observation::Finished(result.into());
    }
    let pending = if refresh {
        snapshot.refresh_requested.is_some()
    } else {
        active
    };
    let changed = if refresh {
        text(&snapshot.status, "reconciledAt").is_some()
            && text(&snapshot.status, "reconciledAt") != text(&baseline.status, "reconciledAt")
    } else {
        started_at(&snapshot) != started_at(baseline)
    };
    if !pending && (saw_pending || changed) {
        if refresh || phase == Some("Succeeded") {
            return Observation::Finished("Argo CD confirmed completion".into());
        }
        if matches!(phase, Some("Failed" | "Error")) {
            return Observation::Finished(format!(
                "Argo CD reported failure. {}",
                text(&snapshot.operation_state, "message").unwrap_or_default()
            ));
        }
    }
    // A successful read replaces an earlier read error, as the web tracker does on each read.
    Observation::Waiting {
        saw_pending: saw_pending || pending,
        read_error: None,
        lost: None,
    }
}
/// Whether Argo CD reports an operation or refresh that has not finished, as the web
/// tracker checks before a review.
pub(super) fn operation_pending(snapshot: &ArgoApplicationInspector) -> bool {
    operation_active(snapshot) || snapshot.refresh_requested.is_some()
}
/// Whether Argo CD runs an operation or has one waiting. A refresh is no operation.
pub(super) fn operation_active(snapshot: &ArgoApplicationInspector) -> bool {
    snapshot.operation_requested
        || matches!(
            text(&snapshot.operation_state, "phase"),
            Some("Running" | "Terminating")
        )
}
/// Whether Argo CD runs an operation that can be terminated. One that waits or already terminates
/// cannot.
pub(super) fn operation_running(snapshot: &ArgoApplicationInspector) -> bool {
    text(&snapshot.operation_state, "phase") == Some("Running")
}
/// When the last operation started, which tells one operation from the next.
pub(super) fn started_at(snapshot: &ArgoApplicationInspector) -> Option<&str> {
    text(&snapshot.operation_state, "startedAt")
}
pub(super) fn key(app: &ArgoApplicationRef) -> String {
    serde_json::to_string(&(&app.context, &app.workspace_id, &app.namespace, &app.name))
        .expect("Application identity")
}
fn text<'a>(v: &'a Option<serde_json::Value>, field: &str) -> Option<&'a str> {
    v.as_ref()?.get(field)?.as_str()
}
impl Inspector {
    pub(super) fn argo_operation_busy(&self, app: &ArgoApplicationRef) -> bool {
        self.argo_submission_unsettled(app) || self.argo_outcome_waiting(app)
    }
    /// Termination is for an operation in progress, which can be one whose answer was lost. Only
    /// another termination or a submission without an answer yet holds it.
    pub(super) fn argo_terminate_busy(&self, app: &ArgoApplicationRef) -> bool {
        self.argo_submitting(app)
            || super::observed::recovery_key(app)
                .and_then(|key| self.recovery_blocked_by(&key))
                .is_some_and(|action| action == RecoveryAction::ArgoTerminate)
            || self
                .argo
                .outcomes
                .get(&key(app))
                .is_some_and(|o| o.observation.waiting() && o.request.action == "terminate")
    }
    fn argo_submitting(&self, app: &ArgoApplicationRef) -> bool {
        let id = key(app);
        self.argo.submissions.iter().any(|s| s.application == id)
    }
    fn argo_submission_unsettled(&self, app: &ArgoApplicationRef) -> bool {
        self.argo_submitting(app)
            || super::observed::recovery_key(app).is_some_and(|key| self.recovery_unconfirmed(&key))
    }
    pub(super) fn argo_outcome_waiting(&self, app: &ArgoApplicationRef) -> bool {
        self.argo
            .outcomes
            .get(&key(app))
            .is_some_and(|o| o.observation.waiting())
    }
    /// Drops an earlier operation's result, which would read as the result of a new submission.
    pub(super) fn forget_finished_argo_outcome(&mut self, app: &ArgoApplicationRef) {
        if !self.argo_outcome_waiting(app) {
            self.argo.outcomes.remove(&key(app));
        }
    }
    /// Shows how a submission ended after its detail closed, so reopening the
    /// Application does not lose a refused or unconfirmed result.
    pub(super) fn record_argo_outcome(
        &mut self,
        request: ArgoOperationRequest,
        baseline: ArgoApplicationInspector,
        message: String,
    ) {
        self.end_argo_outcome(request, baseline, Observation::Finished(message));
    }
    pub(super) fn record_replaced_argo(
        &mut self,
        request: ArgoOperationRequest,
        baseline: ArgoApplicationInspector,
    ) {
        self.end_argo_outcome(request, baseline, Observation::Replaced);
    }
    fn end_argo_outcome(
        &mut self,
        request: ArgoOperationRequest,
        baseline: ArgoApplicationInspector,
        observation: Observation,
    ) {
        self.argo.outcomes.insert(
            key(&request.application),
            Outcome {
                observation,
                _observer: None,
                request,
                baseline,
            },
        );
    }
    pub(super) fn argo_outcome_panel(
        &self,
        detail: &ResourceDetail,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let snapshot = detail.argo.as_ref()?.inspector.as_ref()?;
        let outcome = self.argo.outcomes.get(&key(&snapshot.application))?;
        let uid = &snapshot.application.uid;
        if matches!(outcome.observation, Observation::Finished(_))
            && uid.is_some()
            && *uid != outcome.baseline.application.uid
        {
            // The result of an earlier Application with this name.
            return None;
        }
        let message = outcome.observation.message();
        Some(
            div()
                .child(
                    ui::xs(message.clone())
                        .id("argo-outcome")
                        .test_support()
                        .aria_label(message),
                )
                .when(outcome.observation.refreshable(), |panel| {
                    let id = key(&snapshot.application);
                    panel.child(
                        controls::button(controls::Variant::Outline, 24., false)
                            .id("argo-state-retry")
                            .test_support()
                            .child("Retry state refresh")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.reread_argo_operation(&id, cx);
                            })),
                    )
                }),
        )
    }
    /// Reads the Application until it shows a refresh that got no answer, or shows that Argo CD
    /// never stored it. Until then no other operation may be submitted.
    pub(super) fn observe_lost_refresh(
        &mut self,
        request: ArgoOperationRequest,
        baseline: ArgoApplicationInspector,
        message: String,
        cx: &mut Context<Self>,
    ) {
        let lost = LostAnswer {
            message,
            arrives_by: cx.background_executor().now() + recovery::ARRIVAL_WAIT,
        };
        self.watch_argo_operation(request, baseline, false, Some(lost), cx);
    }
    pub(super) fn observe_argo_operation(
        &mut self,
        request: ArgoOperationRequest,
        baseline: ArgoApplicationInspector,
        cx: &mut Context<Self>,
    ) {
        self.watch_argo_operation(request, baseline, false, None, cx);
    }
    /// Reads the operation that a recovery report is about, so that the rest of the tab agrees with
    /// the report.
    pub(in crate::inspector) fn reread_recovering_argo(
        &mut self,
        recovering: &recovery::RecoveryKey,
        cx: &mut Context<Self>,
    ) {
        let id = self.argo.outcomes.iter().find_map(|(id, outcome)| {
            let key = super::observed::recovery_key(&outcome.request.application)?;
            (key == *recovering).then(|| id.clone())
        });
        if let Some(id) = id {
            self.reread_argo_operation(&id, cx);
        }
    }
    /// Reads now, and keeps what the replaced observer already saw.
    fn reread_argo_operation(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(job) = self.argo.outcomes.get(id) else {
            return;
        };
        let Observation::Waiting {
            saw_pending, lost, ..
        } = &job.observation
        else {
            return;
        };
        let (saw_pending, lost) = (*saw_pending, lost.clone());
        let (request, baseline) = (job.request.clone(), job.baseline.clone());
        self.watch_argo_operation(request, baseline, saw_pending, lost, cx);
    }
    fn watch_argo_operation(
        &mut self,
        request: ArgoOperationRequest,
        baseline: ArgoApplicationInspector,
        saw_pending: bool,
        lost: Option<LostAnswer>,
        cx: &mut Context<Self>,
    ) {
        let id = key(&request.application);
        let job_id = id.clone();
        let backend = self.backend.clone();
        let saved_request = request.clone();
        let saved_baseline = baseline.clone();
        // Inserting this outcome drops the one it replaces, which cancels that
        // observer, so the entry under `job_id` is always this observer's own.
        let observer = cx.spawn(async move |this, cx| {
            loop {
                let started = cx.background_executor().now();
                let read = backend
                    .inspect_argo(ArgoInspection {
                        application: request.application.clone(),
                        connection_id: request.connection_id.clone(),
                        source: request.kubeconfig_env_var.clone(),
                    })
                    .await;
                let keep = this
                    .update(cx, |this, cx| {
                        if let Ok(snapshot) = &read {
                            this.adopt_argo_operation(snapshot, cx);
                        }
                        let Some(job) = this.argo.outcomes.get_mut(&job_id) else {
                            return false;
                        };
                        let Observation::Waiting { saw_pending, .. } = job.observation else {
                            return false;
                        };
                        let next = observe(saw_pending, &request, &baseline, read);
                        let known = std::mem::replace(&mut job.observation, Observation::Replaced);
                        job.observation = known.after(next, started);
                        cx.notify();
                        job.observation.waiting()
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
                // Same recovery interval as resource-watch.ts and the web operation tracker.
                cx.background_executor()
                    .timer(Duration::from_millis(15_000))
                    .await;
            }
        });
        self.argo.outcomes.insert(
            id,
            Outcome {
                observation: Observation::Waiting {
                    saw_pending,
                    read_error: None,
                    lost,
                },
                _observer: Some(observer.into()),
                request: saved_request,
                baseline: saved_baseline,
            },
        );
    }
}
