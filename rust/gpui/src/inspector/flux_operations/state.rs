//! The state machine of one Flux operation: check, review, submit once, then hand the result to
//! `recovery`. The open detail owns the check and the review, so closing it, opening another
//! object or changing the workspace or context drops them. A submission is a write that may have
//! reached the cluster, so the inspector owns it until it ends.

use super::super::Inspector;
use super::super::delivery_trace::opened_uid;
use super::super::detail::{Detail, DetailTab, ResourceDetail};
use super::super::recovery::{self, RecoveryKey, StateRefresh, Subject, Submitted};
use super::super::request::{InFlight, Query};
use super::model;
use gpui_kit::Context;
use kubecove_lib::models::{
    AppError, FluxOperationConfirmation, FluxOperationKind, FluxOperationObservation,
    FluxOperationPreview, FluxOperationRequest, FluxOperationResult, FluxOperationState,
    FluxOperationStateRequest, FluxOperationTarget, FluxSubmission, RecoverySnapshot,
    WatchResourceTarget,
};
use std::{collections::HashMap, rc::Rc};

/// The Flux operations of one open detail.
pub(in crate::inspector) struct FluxOperations {
    pub(super) target: FluxOperationTarget,
    pub(super) state: Query<FluxOperationState>,
    pub(super) step: Step,
}

/// One review's lifecycle. A step that waits for a read owns it, so leaving the step cancels it.
#[derive(Default)]
pub(super) enum Step {
    #[default]
    Idle,
    /// Rust checks the object, its permission and a server dry run.
    Checking {
        _read: InFlight,
    },
    Review(Box<Review>),
    /// Nothing was written. The user can review the operation again.
    Refused(Refusal),
}

pub(super) struct Refusal {
    pub(super) operation: FluxOperationKind,
    pub(super) message: String,
}

pub(super) struct Review {
    pub(super) preview: FluxOperationPreview,
    /// Why the result cannot be followed. The next confirmation goes ahead without it.
    pub(super) unobserved: Option<AppError>,
    subject: Subject,
}

/// A confirmed review whose only attempt runs. Dropping it could abort the write.
struct Submission {
    id: Rc<()>,
    key: RecoveryKey,
    operation: FluxOperationKind,
    _call: InFlight,
}

/// What Kubernetes answered to the last request. It never says that Flux did anything.
pub(super) struct Answer {
    pub(super) unconfirmed: bool,
    pub(super) message: String,
    /// Why a lost request cannot be followed. The recovery panel says it for an accepted one.
    pub(super) unobserved: Option<String>,
}

/// Submissions, their answers, and refusals whose detail closed before they arrived. Each one
/// belongs to the visit with its epoch.
#[derive(Default)]
pub(in crate::inspector) struct FluxSubmissions {
    running: Vec<Submission>,
    answered: HashMap<RecoveryKey, (u64, Answer)>,
    refused: HashMap<RecoveryKey, (u64, Refusal)>,
}

/// What a submission needs once its answer arrives.
struct Submitting {
    id: Rc<()>,
    operation: FluxOperationKind,
    subject: Subject,
    snapshot: Result<RecoverySnapshot, AppError>,
    submitted_at: String,
}

impl FluxOperations {
    /// The operations of a loaded detail, or `None` for a kind without any. Without a UID there is
    /// no exact object to act on.
    pub(in crate::inspector) fn new(detail: &ResourceDetail) -> Option<Self> {
        Some(Self {
            target: model::target(&detail.data.summary, opened_uid(detail)?)?,
            state: Query::default(),
            step: Step::Idle,
        })
    }

    pub(super) fn key(&self) -> RecoveryKey {
        RecoveryKey::new(&self.target.cluster_context, &self.target.uid)
    }

    pub(super) fn checking(&self) -> bool {
        matches!(self.step, Step::Checking { .. })
    }

    pub(super) fn available(&self, operation: FluxOperationKind) -> bool {
        self.state.data().is_some_and(|state| {
            state
                .operations
                .iter()
                .any(|item| item.operation == operation && item.available)
        })
    }
}

fn open(detail: &mut Detail) -> Option<&mut FluxOperations> {
    match detail {
        Detail::Ready(detail) => detail.flux_operations.as_mut(),
        _ => None,
    }
}

fn state_request(target: &FluxOperationTarget) -> FluxOperationStateRequest {
    FluxOperationStateRequest {
        target: target.clone(),
        kubeconfig_env_var: None,
    }
}

/// Reads the object again after an unconfirmed submission. It submits nothing.
fn refresh(target: FluxOperationTarget, key: RecoveryKey) -> StateRefresh {
    Rc::new(move |this: &mut Inspector, cx: &mut Context<Inspector>| {
        let read = this.backend.flux_operation_state(state_request(&target));
        let key = key.clone();
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                let failure = result.as_ref().err().map(|error| error.message.clone());
                this.refreshed_recovery(&key, failure);
                if let Some(flux) = open(&mut this.detail)
                    && flux.key() == key
                {
                    if flux.state.fetching() {
                        // Which of the two reads started first is unknown, so a third one decides.
                        this.load_flux_operations(cx);
                    } else {
                        flux.state.settle(result);
                    }
                }
                cx.notify();
            });
        })
    })
}

fn subject(
    target: &FluxOperationTarget,
    observation: &FluxOperationObservation,
    epoch: u64,
) -> Subject {
    let key = RecoveryKey::new(&target.cluster_context, &observation.target.uid);
    Subject {
        context: target.cluster_context.clone(),
        target: observation.target.clone(),
        action: observation.action,
        request_token: observation.request_token.clone(),
        intended_revisions: observation.intended_revisions.clone(),
        workload: None,
        epoch,
        refresh: refresh(target.clone(), key),
    }
}

impl Inspector {
    /// Reads which operations the object has when its Actions tab opens, and shows a refusal that
    /// arrived while its detail was closed.
    pub(in crate::inspector) fn open_flux_operations(&mut self, cx: &mut Context<Self>) {
        let epoch = self.recovery_epoch();
        let Some(flux) = open(&mut self.detail) else {
            return;
        };
        if let Some((reviewed_in, refusal)) = self.flux.refused.remove(&flux.key())
            && reviewed_in == epoch
        {
            flux.step = Step::Refused(refusal);
        }
        self.load_flux_operations(cx);
    }

    /// Reads the operations again, and replaces a read that may have started before a change.
    pub(super) fn load_flux_operations(&mut self, cx: &mut Context<Self>) {
        let Some(flux) = open(&mut self.detail) else {
            return;
        };
        let read = self.timings.measure(
            "get_flux_operation_state",
            self.backend
                .flux_operation_state(state_request(&flux.target)),
        );
        flux.state.clear_failure();
        // The detail owns this read, so it only settles the detail that started it.
        flux.state.start(cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(flux) = open(&mut this.detail) {
                    flux.state.settle(result);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Reads the shown operations again after a change to the open object.
    pub(in crate::inspector) fn refresh_flux_operations(&mut self, cx: &mut Context<Self>) {
        let shown =
            matches!(&self.detail, Detail::Ready(detail) if detail.tab == DetailTab::Actions);
        if shown {
            self.load_flux_operations(cx);
        }
    }

    /// The same after a notice of the GitOps page's own watches. `None` is a watch that reconnected
    /// and can have missed a change. So can a notice without a namespace or name.
    pub(in crate::inspector) fn flux_object_changed(
        &mut self,
        changed: Option<&WatchResourceTarget>,
        cx: &mut Context<Self>,
    ) {
        let Some(flux) = open(&mut self.detail) else {
            return;
        };
        let target = &flux.target;
        let affected = changed.is_none_or(|changed| {
            changed.cluster == target.cluster_context
                && changed.kind == target.kind
                && changed
                    .namespace
                    .as_ref()
                    .is_none_or(|namespace| *namespace == target.namespace)
                && changed
                    .name
                    .as_ref()
                    .is_none_or(|name| *name == target.name)
        });
        if affected {
            self.refresh_flux_operations(cx);
        }
    }

    /// The operation whose only attempt has not ended, also after its detail was reopened.
    pub(super) fn flux_submitting(&self, key: &RecoveryKey) -> Option<FluxOperationKind> {
        self.flux
            .running
            .iter()
            .find(|submission| submission.key == *key)
            .map(|submission| submission.operation)
    }

    /// The answer to the last request in this visit, also after its detail was reopened.
    pub(super) fn flux_answer(&self, key: &RecoveryKey) -> Option<&Answer> {
        let (epoch, answer) = self.flux.answered.get(key)?;
        (*epoch == self.recovery_epoch()).then_some(answer)
    }

    /// Starts a review, which replaces the open one here and in Rust.
    pub(super) fn review_flux_operation(
        &mut self,
        operation: FluxOperationKind,
        cx: &mut Context<Self>,
    ) {
        let epoch = self.recovery_epoch();
        let Some(key) = open(&mut self.detail).map(|flux| flux.key()) else {
            return;
        };
        if self.flux_submitting(&key).is_some() || self.recovery_unconfirmed(&key) {
            return;
        }
        let Some(flux) = open(&mut self.detail).filter(|flux| flux.available(operation)) else {
            return;
        };
        let read = self.timings.measure(
            "preview_flux_operation",
            self.backend.preview_flux_operation(FluxOperationRequest {
                target: flux.target.clone(),
                operation,
                kubeconfig_env_var: None,
            }),
        );
        let check = cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                this.show_flux_review(operation, epoch, result, cx);
            });
        });
        flux.step = Step::Checking {
            _read: check.into(),
        };
        cx.notify();
    }

    /// Shows the review, or why Rust refused it.
    fn show_flux_review(
        &mut self,
        operation: FluxOperationKind,
        epoch: u64,
        result: Result<FluxOperationPreview, AppError>,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        let Some(flux) = open(&mut self.detail) else {
            return;
        };
        let preview = match result {
            Ok(preview) => preview,
            Err(error) => {
                flux.step = Step::Refused(Refusal {
                    operation,
                    message: error.message,
                });
                // The listed operations can be older than the reason of this refusal.
                self.load_flux_operations(cx);
                return;
            }
        };
        let subject = subject(&flux.target, &preview.observation, epoch);
        flux.step = Step::Review(Box::new(Review {
            preview,
            unobserved: None,
            subject,
        }));
        self.show_flux_section_top();
    }

    /// The review and the operation list replace each other, so the scroll position of one means
    /// nothing in the other.
    fn show_flux_section_top(&self) {
        if let Detail::Ready(detail) = &self.detail {
            detail.scroll.set_offset(Default::default());
        }
    }

    /// Drops the check, the review or the refusal. Nothing was written.
    pub(super) fn cancel_flux_review(&mut self, cx: &mut Context<Self>) {
        if let Some(flux) = open(&mut self.detail) {
            flux.step = Step::Idle;
            cx.notify();
        }
    }

    /// Reads the state the result is compared with, then submits the review once. The review is
    /// taken first, so a second click finds none.
    pub(super) fn confirm_flux_review(&mut self, cx: &mut Context<Self>) {
        let epoch = self.recovery_epoch();
        let Some(flux) = open(&mut self.detail).filter(|flux| matches!(flux.step, Step::Review(_)))
        else {
            return;
        };
        let Step::Review(mut review) = std::mem::take(&mut flux.step) else {
            return;
        };
        cx.notify();
        let operation = review.preview.operation;
        if review.subject.epoch != epoch {
            flux.step = Step::Refused(Refusal {
                operation,
                message: model::WORKSPACE_CHANGED.into(),
            });
            return;
        }
        // Read right before the write. A change since the review opened is no result of this operation.
        let baseline = match review.unobserved.take() {
            // The review already said that there is no baseline, and the user confirmed again.
            Some(error) => Err(error),
            None => Ok(self.recovery_snapshot(&review.subject)),
        };
        let id = Rc::new(());
        let key = review.subject.key();
        let current = id.clone();
        let call = cx.spawn(async move |this, cx| {
            let snapshot = match baseline {
                Err(error) => Err(error),
                Ok(read) => match read.await {
                    Ok(snapshot) => Ok(snapshot),
                    Err(error) => {
                        let _ = this.update(cx, |this, cx| {
                            this.end_flux_submission(&current);
                            this.return_flux_review(review, error);
                            cx.notify();
                        });
                        return;
                    }
                },
            };
            let Review {
                preview, subject, ..
            } = *review;
            let submitted_at = recovery::submission_time();
            // Leaving the workspace during the snapshot read withdraws the confirmation.
            let write = this
                .update(cx, |this, cx| {
                    if this.recovery_epoch() == subject.epoch {
                        let confirmation = FluxOperationConfirmation {
                            review_id: preview.review_id,
                        };
                        let write = this.backend.execute_flux_operation(confirmation);
                        return Some(this.timings.measure("execute_flux_operation", write));
                    }
                    this.end_flux_submission(&current);
                    cx.notify();
                    None
                })
                .ok()
                .flatten();
            let Some(write) = write else {
                return;
            };
            let result = write.await;
            let submitting = Submitting {
                id: current,
                operation,
                subject,
                snapshot,
                submitted_at,
            };
            let _ = this.update(cx, |this, cx| {
                this.finish_flux_submission(submitting, result, cx);
            });
        });
        self.flux.running.push(Submission {
            id,
            key,
            operation,
            _call: call.into(),
        });
        self.show_flux_section_top();
    }

    fn end_flux_submission(&mut self, id: &Rc<()>) {
        self.flux
            .running
            .retain(|submission| !Rc::ptr_eq(&submission.id, id));
    }

    /// Without a baseline the result cannot be shown, so the user decides again before the write.
    fn return_flux_review(&mut self, mut review: Box<Review>, error: AppError) {
        let key = review.subject.key();
        let current = review.subject.epoch == self.recovery_epoch();
        if current && let Some(flux) = open(&mut self.detail).filter(|flux| flux.key() == key) {
            review.unobserved = Some(error);
            flux.step = Step::Review(review);
            self.show_flux_section_top();
            return;
        }
        let refusal = Refusal {
            operation: review.preview.operation,
            message: format!(
                "Nothing was written. The state before this operation could not be read. {}",
                error.message
            ),
        };
        self.refuse_flux_operation(&review.subject, refusal);
    }

    /// Hands an accepted or unconfirmed request to `recovery`, and shows a refusal. A lost answer
    /// is unconfirmed: the write may have happened, so nothing sends it again.
    fn finish_flux_submission(
        &mut self,
        submitting: Submitting,
        result: Result<FluxOperationResult, AppError>,
        cx: &mut Context<Self>,
    ) {
        let Submitting {
            id,
            operation,
            subject: reviewed,
            snapshot,
            submitted_at,
        } = submitting;
        self.end_flux_submission(&id);
        let key = reviewed.key();
        let (subject, submitted_at, unconfirmed, message) = match result {
            Ok(result) => (
                subject(&result.target, &result.observation, reviewed.epoch),
                result.submitted_at,
                result.submission == FluxSubmission::Unconfirmed,
                result.message,
            ),
            Err(error) if model::nothing_written(&error) => {
                let message = error.message;
                self.refuse_flux_operation(&reviewed, Refusal { operation, message });
                self.reload_written_flux_object(&key, cx);
                return;
            }
            Err(_) => (reviewed, submitted_at, true, model::UNCONFIRMED.to_owned()),
        };
        let submitted = if unconfirmed {
            Submitted::Unconfirmed(message.clone())
        } else {
            Submitted::Accepted
        };
        let unobserved = snapshot.as_ref().err().map(|error| error.message.clone());
        let answer = Answer {
            unconfirmed,
            message,
            unobserved: unobserved.filter(|_| unconfirmed),
        };
        self.flux
            .answered
            .insert(key.clone(), (subject.epoch, answer));
        self.record_recovery(
            subject,
            recovery::Details::default(),
            snapshot,
            submitted_at,
            submitted,
            cx,
        );
        self.reload_written_flux_object(&key, cx);
    }

    /// Reads the object again if it is still open. A refusal also changes what it allows.
    fn reload_written_flux_object(&mut self, key: &RecoveryKey, cx: &mut Context<Self>) {
        if open(&mut self.detail).is_some_and(|flux| flux.key() == *key) {
            self.load_flux_operations(cx);
            self.mark_summary_stale();
            self.refresh_stale_summary(cx);
            self.refresh_delivery(cx);
        }
        cx.notify();
    }

    fn refuse_flux_operation(&mut self, reviewed: &Subject, refusal: Refusal) {
        if reviewed.epoch != self.recovery_epoch() {
            return;
        }
        let key = reviewed.key();
        match open(&mut self.detail).filter(|flux| flux.key() == key) {
            Some(flux) => flux.step = Step::Refused(refusal),
            None => {
                self.flux.refused.insert(key, (reviewed.epoch, refusal));
            }
        }
    }
}
