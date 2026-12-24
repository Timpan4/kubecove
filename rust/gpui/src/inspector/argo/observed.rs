//! Every operation that changes something: sync, rollback, recorded-sync retry, termination and
//! server-reported resource actions. Each is submitted once, right after a snapshot, and the shared
//! recovery panel shows what it did.
use super::super::controls::{Variant, button};
use super::super::recovery::{
    Details, RecoveryKey, StateRefresh, Subject, Submitted, recovery_workload, submission_time,
};
use super::super::{Inspector, detail::Detail};
use super::operations::{Evidence, Phase, REFUSED, Reviewed, Submission};
use super::outcomes::{operation_active, operation_running, started_at};
use super::{recorded_retry, tab::ArgoTab, terminate};
use crate::backend::ArgoInspection;
use crate::targets::TestSupportExt;
use crate::ui;
use gpui_kit::{Context, Div, SharedString, Window, div, prelude::*, px};
use kubecove_lib::models::{
    AppError, AppErrorKind, ArgoApplicationInspector, ArgoApplicationRef, ArgoManagedResource,
    ArgoOperationConfirmation, ArgoOperationRequest, DeliveryObjectRef, RecoveryAction,
    RecoverySnapshot, RecoveryTarget,
};
use std::rc::Rc;

/// The operations the recovery panel observes. A refresh changes nothing to recover.
fn recovery_action(action: &str) -> Option<RecoveryAction> {
    match action {
        "sync" => Some(RecoveryAction::ArgoSync),
        "rollback" => Some(RecoveryAction::ArgoRollback),
        "retry" => Some(RecoveryAction::ArgoRetry),
        "terminate" => Some(RecoveryAction::ArgoTerminate),
        "resourceAction" => Some(RecoveryAction::ArgoResourceAction),
        _ => None,
    }
}

pub(super) fn recovery_key(application: &ArgoApplicationRef) -> Option<RecoveryKey> {
    Some(RecoveryKey::new(
        application.context.as_deref()?,
        application.uid.as_deref()?,
    ))
}

/// What to observe after `request`, or `None` for an operation without a recovery report. `origin`
/// is the workload the user came from.
pub(super) fn subject(
    request: &ArgoOperationRequest,
    evidence: &Evidence,
    baseline: &ArgoApplicationInspector,
    origin: Option<DeliveryObjectRef>,
    epoch: u64,
) -> Result<Option<Subject>, String> {
    let Some(action) = recovery_action(&request.action) else {
        return Ok(None);
    };
    let application = &request.application;
    let (Some(context), Some(namespace), Some(uid)) = (
        application.context.clone(),
        application.namespace.clone(),
        application.uid.clone(),
    ) else {
        return Err("Application identity is incomplete. Reload before reviewing.".into());
    };
    let workload = match evidence {
        Evidence::ResourceAction => request
            .resources
            .first()
            .and_then(|resource| object(&context, resource)),
        Evidence::ActiveOperation(_) => None,
        Evidence::Settings | Evidence::RecordedSync(_) => origin,
    };
    Ok(Some(Subject {
        target: RecoveryTarget {
            api_version: application
                .api_version
                .clone()
                .unwrap_or_else(|| "argoproj.io/v1alpha1".into()),
            kind: "Application".into(),
            namespace,
            name: application.name.clone(),
            uid,
        },
        context,
        action,
        request_token: None,
        intended_revisions: intended_revisions(request, evidence, baseline),
        workload,
        epoch,
        refresh: state_refresh(request.clone(), baseline.clone()),
    }))
}

fn intended_revisions(
    request: &ArgoOperationRequest,
    evidence: &Evidence,
    baseline: &ArgoApplicationInspector,
) -> Vec<String> {
    match evidence {
        Evidence::RecordedSync(recorded) => {
            recorded_retry::resolved_revisions(recorded.revision.as_deref(), &recorded.revisions)
        }
        Evidence::Settings if request.action == "rollback" => {
            let entry = baseline
                .history
                .iter()
                .find(|entry| entry.id.is_some() && entry.id == request.history_id);
            entry.map_or_else(Vec::new, |entry| {
                recorded_retry::resolved_revisions(entry.revision.as_deref(), &entry.revisions)
            })
        }
        Evidence::Settings => recorded_retry::resolved_revisions(request.revision.as_deref(), &[]),
        Evidence::ActiveOperation(_) | Evidence::ResourceAction => Vec::new(),
    }
}

fn object(context: &str, resource: &ArgoManagedResource) -> Option<DeliveryObjectRef> {
    let version = resource.version.as_deref()?;
    recovery_workload(DeliveryObjectRef {
        cluster: context.to_owned(),
        api_version: Some(match resource.group.as_deref() {
            None | Some("") => version.to_owned(),
            Some(group) => format!("{group}/{version}"),
        }),
        kind: resource.kind.clone()?,
        namespace: resource.namespace.clone().filter(|name| !name.is_empty()),
        name: resource.name.clone()?,
        uid: None,
    })
}

/// What tells the confirmed operation from another one.
fn details(request: &ArgoOperationRequest) -> Details {
    Details {
        name: request
            .resource_action
            .clone()
            .filter(|_| request.action == "resourceAction"),
        reviewed_sync: request
            .sync_payload
            .clone()
            .filter(|_| matches!(request.action.as_str(), "sync" | "retry")),
    }
}

/// Whether the write may have arrived without an answer. The backend answers every refusal, which
/// changed nothing, with another kind. `Serialization` is a successful answer nobody could decode.
pub(super) fn unconfirmed(error: &AppError) -> bool {
    matches!(
        error.kind,
        AppErrorKind::Transport
            | AppErrorKind::Network
            | AppErrorKind::Session
            | AppErrorKind::Internal
            | AppErrorKind::Serialization
            | AppErrorKind::Cancelled
    )
}

/// Reads the Application once after a lost answer. It follows the operation once a report found it,
/// and otherwise says what the Application shows. A new operation can be someone else's.
fn state_refresh(
    request: ArgoOperationRequest,
    baseline: ArgoApplicationInspector,
) -> StateRefresh {
    Rc::new(move |this: &mut Inspector, cx: &mut Context<Inspector>| {
        let read = this.backend.inspect_argo(ArgoInspection {
            application: request.application.clone(),
            connection_id: request.connection_id.clone(),
            source: request.kubeconfig_env_var.clone(),
        });
        let (request, baseline) = (request.clone(), baseline.clone());
        cx.spawn(async move |this, cx| {
            let read = read.await;
            let _ = this.update(cx, |this, cx| {
                let Some(key) = recovery_key(&request.application) else {
                    return;
                };
                match read {
                    Err(error) => this.refreshed_recovery(&key, Some(error.message)),
                    Ok(snapshot) => {
                        this.recovery_state_read(&key);
                        this.adopt_argo_operation(&snapshot, cx);
                        this.settle_lost_argo_answer(&key, request, baseline, &snapshot, cx);
                    }
                }
                cx.notify();
            });
        })
    })
}

/// What the Application says about an operation that no report found.
fn unconfirmed_result(action: &str, same_operation: bool) -> &'static str {
    match action {
        "terminate" => "Argo CD still runs the operation. Review again before you submit another.",
        "resourceAction" => {
            "Argo CD records no operation for a resource action. Check the resource before you run it again."
        }
        _ if same_operation => super::outcomes::NO_NEW_OPERATION,
        _ => {
            "Argo CD reports a new operation, but KubeCove cannot tell whether it is this one. Check its result before you submit another."
        }
    }
}

impl Inspector {
    /// Applies the Application read after a lost answer.
    fn settle_lost_argo_answer(
        &mut self,
        key: &RecoveryKey,
        request: ArgoOperationRequest,
        baseline: ArgoApplicationInspector,
        snapshot: &ArgoApplicationInspector,
        cx: &mut Context<Self>,
    ) {
        if baseline.application.uid != snapshot.application.uid {
            self.forget_recovery(key);
            self.record_replaced_argo(request, baseline);
            return;
        }
        if self.recovery_stored(key) {
            self.accept_argo_operation(request, baseline, cx);
            return;
        }
        let same = started_at(snapshot) == started_at(&baseline);
        if request.action == "terminate" && !(same && operation_running(snapshot)) {
            // The operation ends the same way whoever asked for it.
            self.unblock_recovery(key);
            self.observe_argo_operation(request, baseline, cx);
            return;
        }
        if !matches!(request.action.as_str(), "terminate" | "resourceAction")
            && operation_active(snapshot)
        {
            // It can be this one, so the wait goes on and an earlier answer no longer holds.
            self.forget_finished_argo_outcome(&request.application);
            return;
        }
        self.refreshed_recovery(key, None);
        if !self.recovery_unconfirmed(key) {
            let message = unconfirmed_result(&request.action, same);
            self.record_argo_outcome(request, baseline, message.into());
        }
    }

    /// The operation is known to be stored, so its end is observed.
    fn accept_argo_operation(
        &mut self,
        request: ArgoOperationRequest,
        baseline: ArgoApplicationInspector,
        cx: &mut Context<Self>,
    ) {
        if request.action == "resourceAction" {
            // Argo CD records no operation for it, so acceptance is all it ever reports.
            let message = "Argo CD accepted the resource action.".to_owned();
            self.record_argo_outcome(request, baseline, message);
        } else {
            self.observe_argo_operation(request, baseline, cx);
        }
    }

    /// Takes the submission that `id` names out of the detail or the kept list. Returns whether
    /// the open detail showed it.
    fn end_argo_submission(&mut self, id: &Rc<()>) -> bool {
        self.argo
            .submissions
            .retain(|submission| !Rc::ptr_eq(&submission.id, id));
        if let Some(state) = self.argo_tab_state()
            && matches!(&state.operation, Phase::Submitting(s) if Rc::ptr_eq(&s.id, id))
        {
            state.operation = Phase::Idle;
            return true;
        }
        false
    }

    /// Reads the snapshot, submits the review once and hands the result to the recovery panel.
    pub(super) fn submit_observed_argo(
        &mut self,
        mut review: Box<Reviewed>,
        subject: Subject,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = Rc::new(());
        let current = id.clone();
        let action = review.action.clone();
        let application = super::outcomes::key(&review.request.application);
        let baseline = match review.unobserved.take() {
            // The review already said that there is no baseline, and the user confirmed again.
            Some(error) => Err(error),
            None => Ok(self.recovery_snapshot(&subject)),
        };
        let task = cx.spawn_in(window, async move |this, cx| {
            let snapshot: Result<RecoverySnapshot, AppError> = match baseline {
                Err(error) => Err(error),
                Ok(read) => match read.await {
                    Ok(snapshot) => Ok(snapshot),
                    Err(error) => {
                        let _ = this.update(cx, |this, cx| {
                            review.subject = Some(subject);
                            this.return_argo_review(&current, review, error);
                            cx.notify();
                        });
                        return;
                    }
                },
            };
            let submitted_at = submission_time();
            let confirmation = ArgoOperationConfirmation {
                confirmation: review.session_id.clone(),
                session_id: review.session_id.clone(),
            };
            // Leaving the workspace during the snapshot read withdraws the confirmation.
            let run = this
                .update(cx, |this, _| {
                    (this.recovery_epoch() == subject.epoch)
                        .then(|| this.backend.run_argo(confirmation))
                })
                .ok()
                .flatten();
            let result = match run {
                Some(run) => run.await,
                None => {
                    let _ = this.update(cx, |this, _| this.end_argo_submission(&current));
                    return;
                }
            };
            let _ = this.update(cx, |this, cx| {
                let shown = this.end_argo_submission(&current);
                cx.notify();
                if this.recovery_epoch() != subject.epoch {
                    return;
                }
                let Reviewed {
                    request,
                    baseline,
                    asked,
                    ..
                } = *review;
                let (submitted, message) = match result {
                    Ok(result) if result.accepted => (Some(Submitted::Accepted), String::new()),
                    Err(error) if unconfirmed(&error) => {
                        (Some(Submitted::Unconfirmed(error.message)), String::new())
                    }
                    Ok(result) => (None, result.message),
                    Err(error) => (None, error.message),
                };
                if let Some(submitted) = submitted {
                    let details = details(&request);
                    if matches!(submitted, Submitted::Accepted) {
                        this.accept_argo_operation(request, baseline, cx);
                    } else {
                        this.forget_finished_argo_outcome(&request.application);
                    }
                    this.record_recovery(subject, details, snapshot, submitted_at, submitted, cx);
                    return;
                }
                if let Some(state) = this.argo_tab_state().filter(|_| shown) {
                    state.operation = Phase::Failed {
                        outcome: REFUSED,
                        message,
                        retry: Box::new(asked),
                    };
                } else if !this.argo_outcome_waiting(&request.application) {
                    this.record_argo_outcome(request, baseline, format!("{REFUSED} {message}"));
                }
            });
        });
        if let Some(state) = self.argo_tab_state() {
            state.operation = Phase::Submitting(Submission::new(id, application, action, task));
        }
        cx.notify();
    }

    /// Without a baseline the result cannot be shown, so the user decides again before the write.
    fn return_argo_review(&mut self, id: &Rc<()>, mut review: Box<Reviewed>, error: AppError) {
        if self.end_argo_submission(id)
            && let Some(state) = self.argo_tab_state()
        {
            review.unobserved = Some(error);
            state.operation = Phase::Review(review);
        } else if !self.argo_outcome_waiting(&review.request.application) {
            let message = format!(
                "Nothing was submitted. The state before the operation could not be read. {}",
                error.message
            );
            self.record_argo_outcome(review.request, review.baseline, message);
        }
    }

    /// Starts the review of `action`, whose settings come from the live Application.
    fn review_observed_argo(&mut self, action: &str, window: &mut Window, cx: &mut Context<Self>) {
        let blocked = match &self.detail {
            Detail::Ready(detail) => detail.argo.as_ref().is_none_or(|state| {
                state.operation.in_flight().is_some()
                    || state.inspector.as_ref().is_none_or(|snapshot| {
                        if action == "terminate" {
                            self.argo_terminate_busy(&snapshot.application)
                        } else {
                            self.argo_operation_busy(&snapshot.application)
                        }
                    })
            }),
            _ => true,
        };
        if blocked {
            return;
        }
        if let Some(request) = self.argo_request(action) {
            self.start_argo_review(request, window, cx);
        }
    }
}

/// Whether an operation is offered, and why not.
pub(super) enum Availability {
    Hidden,
    /// The reason is `None` when the tab already shows what the user waits for.
    Disabled(Option<String>),
    Enabled,
}

/// The two operations that act on what Argo CD recorded or runs now.
pub(super) fn controls(
    state: &ArgoTab,
    busy: bool,
    terminate_busy: bool,
    unavailable: Option<&str>,
    cx: &mut Context<Inspector>,
) -> Option<Div> {
    let snapshot = state.inspector.as_ref()?;
    let in_flight = state.operation.in_flight();
    let retry = recorded_retry::availability(snapshot, busy || in_flight.is_some(), unavailable);
    let terminate =
        terminate::availability(snapshot, terminate_busy || in_flight.is_some(), unavailable);
    let mut buttons = div().flex().flex_wrap().gap(px(6.));
    let mut reasons = Vec::new();
    let mut shown = false;
    for (label, action, availability) in [
        ("Retry recorded sync", "retry", retry),
        ("Terminate operation", "terminate", terminate),
    ] {
        let reason = match availability {
            Availability::Hidden => continue,
            Availability::Disabled(reason) => Some(reason),
            Availability::Enabled => None,
        };
        shown = true;
        let disabled = reason.is_some();
        buttons = buttons.child(
            button(Variant::Outline, 24., disabled)
                .id(SharedString::from(format!("argo-operation:{label}")))
                .test_support()
                .aria_label(label)
                .aria_description(if disabled { "disabled" } else { "enabled" })
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    if !disabled {
                        this.review_observed_argo(action, window, cx);
                    }
                })),
        );
        if let Some(reason) = reason.flatten() {
            reasons.push(
                ui::muted(ui::xs(reason.clone()))
                    .id(SharedString::from(format!("argo-operation-reason:{label}")))
                    .test_support()
                    .aria_label(reason),
            );
        }
    }
    shown.then(|| {
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(buttons)
            .children(reasons)
    })
}
