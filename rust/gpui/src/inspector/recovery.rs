//! What a reviewed Argo CD or Flux operation did, for both providers.
//!
//! The provider reads a snapshot before its write, submits once, and hands the result here. The
//! open workspace owns the observation, so closing the detail keeps it and leaving the workspace
//! drops it. Nothing here submits or repeats an operation.

mod model;
mod origin;
#[cfg(test)]
mod tests;

use super::Inspector;
use super::controls::{Variant, button};
use super::request::InFlight;
use crate::backend::Read;
use crate::targets::TestSupportExt;
use crate::theme::{Palette, Tokens};
use crate::ui;
use gpui_kit::{AnyElement, Context, Div, SharedString, Task, div, prelude::*, px};
use kubecove_lib::models::{
    AppError, DeliveryObjectRef, RecoveryAction, RecoveryReport, RecoveryRequest, RecoverySnapshot,
    RecoveryStage, RecoveryStageState, RecoveryTarget,
};
use model::Observation;
pub(super) use model::waiting;
pub(super) use origin::recovery_workload;
use std::{
    collections::HashMap,
    rc::Rc,
    time::{Duration, Instant},
};

/// The interval of `resource-watch.ts` and the web's operation tracker.
const REPORT_INTERVAL: Duration = Duration::from_secs(15);

/// Automatic reads stop after 30 minutes. The last report stays and can be checked by hand.
const REPORT_READS: usize = 120;

/// A write can still arrive this long after its answer was lost, so an earlier read does not show
/// that it is missing.
pub(super) const ARRIVAL_WAIT: Duration = Duration::from_secs(15);

/// The exact controller object an observation is about. A replacement with the same name has
/// another UID, so it never shows its predecessor's result.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct RecoveryKey {
    context: String,
    uid: String,
}

impl RecoveryKey {
    pub(super) fn new(context: &str, uid: &str) -> Self {
        Self {
            context: context.to_owned(),
            uid: uid.to_owned(),
        }
    }
}

/// Reads the provider's own state after an unconfirmed submission, and ends with
/// [`Inspector::refreshed_recovery`]. It never submits.
pub(super) type StateRefresh = Rc<dyn Fn(&mut Inspector, &mut Context<Inspector>) -> Task<()>>;

/// One reviewed operation, fixed before it is submitted.
#[derive(Clone)]
pub(super) struct Subject {
    pub context: String,
    pub target: RecoveryTarget,
    pub action: RecoveryAction,
    /// The token a Flux request writes.
    pub request_token: Option<String>,
    /// Resolved revisions, one per source in source order, with `""` for a source the review
    /// could not resolve. Empty when it resolved none.
    pub intended_revisions: Vec<String>,
    /// The workload to recover. Without one, every managed workload counts.
    pub workload: Option<DeliveryObjectRef>,
    /// The visit this was reviewed in, from [`Inspector::recovery_epoch`]. A submission that
    /// ends after the workspace changed records nothing in the next one.
    pub epoch: u64,
    pub refresh: StateRefresh,
}

impl Subject {
    pub(super) fn key(&self) -> RecoveryKey {
        RecoveryKey::new(&self.context, &self.target.uid)
    }
}

/// How the one submission ended. A refusal changed nothing, so the provider's review shows it.
pub(super) enum Submitted {
    Accepted,
    /// The request was sent and its result is not known.
    Unconfirmed(String),
}

/// What only an Argo CD submission says about itself.
#[derive(Default)]
pub(super) struct Details {
    /// The resource action that ran, which `RecoveryAction` does not name.
    pub name: Option<String>,
    /// The reviewed settings of a sync, for [`RecoveryRequest::reviewed_sync`].
    pub reviewed_sync: Option<serde_json::Value>,
}

struct Entry {
    subject: Subject,
    name: Option<String>,
    submitted_at: String,
    /// A read that starts from here on can show that an unconfirmed write is missing.
    arrives_by: Instant,
    refresh_started: Instant,
    /// `None` when there is no snapshot to compare with.
    request: Option<RecoveryRequest>,
    observation: Observation,
    /// Every read on its own is used up. The panel's button starts them again.
    stopped: bool,
    /// Replacing or dropping the entry cancels its reads.
    _observer: Option<InFlight>,
    _refresh: Option<InFlight>,
}

impl Entry {
    /// The next read, while one can still change what is known.
    fn next_read(&self) -> Option<RecoveryRequest> {
        self.request.clone().filter(|_| self.observation.reading())
    }
}

/// The open workspace's observations, one per controller object.
#[derive(Default)]
pub(super) struct RecoveryState {
    entries: HashMap<RecoveryKey, Entry>,
    epoch: u64,
    origin: origin::Origin,
}

/// The time a submission is sent, for [`RecoveryRequest::submitted_at`].
pub(super) fn submission_time() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

impl Inspector {
    pub(super) fn recovery_epoch(&self) -> u64 {
        self.recovery.epoch
    }

    /// Records the controller and its workloads. Await it before the write.
    pub(super) fn recovery_snapshot(&self, subject: &Subject) -> Read<RecoverySnapshot> {
        self.backend.recovery_snapshot(
            subject.context.clone(),
            subject.target.clone(),
            subject.workload.clone(),
        )
    }

    /// Takes over a submission after its only attempt. A report can also find an unconfirmed one,
    /// so both are observed.
    pub(super) fn record_recovery(
        &mut self,
        subject: Subject,
        details: Details,
        snapshot: Result<RecoverySnapshot, AppError>,
        submitted_at: String,
        submitted: Submitted,
        cx: &mut Context<Self>,
    ) {
        if subject.epoch != self.recovery.epoch {
            return;
        }
        let key = subject.key();
        let submission_unconfirmed = matches!(submitted, Submitted::Unconfirmed(_));
        let observation = match (submitted, &snapshot) {
            (Submitted::Unconfirmed(message), _) => Observation::unconfirmed(message),
            (Submitted::Accepted, Err(error)) => Observation::NoEvidence(error.message.clone()),
            (Submitted::Accepted, Ok(_)) => Observation::started(),
        };
        let request = snapshot.ok().map(|snapshot| RecoveryRequest {
            target: subject.target.clone(),
            action: subject.action,
            snapshot,
            submitted_at: submitted_at.clone(),
            submission_unconfirmed,
            reviewed_sync: details.reviewed_sync,
            request_token: subject.request_token.clone(),
            intended_revisions: subject.intended_revisions.clone(),
            workload: subject.workload.clone(),
        });
        let now = cx.background_executor().now();
        self.recovery.entries.insert(
            key.clone(),
            Entry {
                subject,
                name: details.name,
                submitted_at,
                arrives_by: now + ARRIVAL_WAIT,
                refresh_started: now,
                request,
                observation,
                stopped: false,
                _observer: None,
                _refresh: None,
            },
        );
        self.watch_recovery(key, cx);
        cx.notify();
    }

    /// Reads reports until one settles the operation. It replaces a running observer.
    fn watch_recovery(&mut self, key: RecoveryKey, cx: &mut Context<Self>) {
        let backend = self.backend.clone();
        let Some(entry) = self.recovery.entries.get_mut(&key) else {
            return;
        };
        entry.stopped = false;
        if entry.request.is_none() {
            if entry.observation.blocks() {
                entry._observer = Some(Self::watch_blocked_state(key, cx).into());
            }
            return;
        }
        let Some(mut request) = entry.next_read() else {
            return;
        };
        let context = entry.subject.context.clone();
        let observer = cx.spawn(async move |this, cx| {
            for _ in 0..REPORT_READS {
                let started = cx.background_executor().now();
                let read = backend.recovery_report(context.clone(), request).await;
                let next = this
                    .update(cx, |this, cx| this.apply_recovery(&key, read, started, cx))
                    .ok()
                    .flatten();
                let Some(next) = next else {
                    return;
                };
                request = next;
                cx.background_executor().timer(REPORT_INTERVAL).await;
            }
            let _ = this.update(cx, |this, cx| this.stop_recovery(&key, cx));
        });
        entry._observer = Some(observer.into());
    }

    /// Without a snapshot no report can end the wait, so the provider's own state does.
    fn watch_blocked_state(key: RecoveryKey, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            for _ in 0..REPORT_READS {
                cx.background_executor().timer(REPORT_INTERVAL).await;
                let blocked = this.update(cx, |this, cx| {
                    let blocked = this.recovery_unconfirmed(&key);
                    if blocked {
                        this.read_recovery_state(&key, cx);
                    }
                    blocked
                });
                if !blocked.unwrap_or(false) {
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| this.stop_recovery(&key, cx));
        })
    }

    fn stop_recovery(&mut self, key: &RecoveryKey, cx: &mut Context<Self>) {
        if let Some(entry) = self.recovery.entries.get_mut(key) {
            entry.stopped = true;
            cx.notify();
        }
    }

    /// Runs the entry's [`StateRefresh`], which replaces a running one.
    fn read_recovery_state(&mut self, key: &RecoveryKey, cx: &mut Context<Self>) {
        let Some(entry) = self.recovery.entries.get_mut(key) else {
            return;
        };
        entry.refresh_started = cx.background_executor().now();
        let refresh = entry.subject.refresh.clone();
        let read = refresh(self, cx);
        if let Some(entry) = self.recovery.entries.get_mut(key) {
            entry._refresh = Some(read.into());
        }
    }

    /// Applies one report and returns the next read, if the operation has not settled.
    fn apply_recovery(
        &mut self,
        key: &RecoveryKey,
        read: Result<RecoveryReport, AppError>,
        started: Instant,
        cx: &mut Context<Self>,
    ) -> Option<RecoveryRequest> {
        let entry = self.recovery.entries.get_mut(key)?;
        let unconfirmed = entry.observation.is_unconfirmed();
        let blocked = entry.observation.blocks();
        // Until a report finds the request, the operation it shows can be someone else's.
        if let (Some(request), Ok(report)) = (&mut entry.request, &read)
            && request.request_token.is_none()
            && (!unconfirmed || model::stored(report))
        {
            request.request_token = model::operation_token(request.action, report);
        }
        entry.observation.apply(read, started >= entry.arrives_by);
        let found = unconfirmed && !entry.observation.is_unconfirmed();
        if let Some(request) = entry.request.as_mut().filter(|_| found) {
            // Once it was found, a later request cannot make it unknown again.
            request.submission_unconfirmed = false;
        }
        let next = entry.next_read();
        if found || (blocked && !entry.observation.blocks()) {
            // The provider still shows the state from before the request that was just found, or
            // that can no longer arrive.
            self.read_recovery_state(key, cx);
        }
        cx.notify();
        next
    }

    /// Whether the last submission to this object has an unknown result and can still arrive.
    /// Nothing may be submitted to it until a report finds it, or a read that started late enough
    /// does not.
    pub(super) fn recovery_unconfirmed(&self, key: &RecoveryKey) -> bool {
        self.recovery_blocked_by(key).is_some()
    }

    /// The submission that [`Self::recovery_unconfirmed`] waits for.
    pub(super) fn recovery_blocked_by(&self, key: &RecoveryKey) -> Option<RecoveryAction> {
        let entry = self.recovery.entries.get(key)?;
        entry.observation.blocks().then_some(entry.subject.action)
    }

    /// Whether the request is known to be stored: it was accepted, or a report found it.
    pub(super) fn recovery_stored(&self, key: &RecoveryKey) -> bool {
        self.recovery
            .entries
            .get(key)
            .is_some_and(|entry| !entry.observation.is_unconfirmed())
    }

    /// The provider's state was read, whatever it shows.
    pub(super) fn recovery_state_read(&mut self, key: &RecoveryKey) {
        if let Some(entry) = self.recovery.entries.get_mut(key) {
            entry.observation.state_read(None);
        }
    }

    /// Ends a [`StateRefresh`]. A read that failed or started too early keeps the submission
    /// blocked.
    pub(super) fn refreshed_recovery(&mut self, key: &RecoveryKey, failure: Option<String>) {
        let Some(entry) = self.recovery.entries.get_mut(key) else {
            return;
        };
        let failed = failure.is_some();
        entry.observation.state_read(failure);
        if !failed && entry.refresh_started >= entry.arrives_by {
            self.unblock_recovery(key);
        }
    }

    /// The provider's state shows whether the submission arrived. Without a snapshot no report
    /// can say more, so that ends the entry.
    pub(super) fn unblock_recovery(&mut self, key: &RecoveryKey) {
        let Some(entry) = self.recovery.entries.get_mut(key) else {
            return;
        };
        if entry.request.is_none() {
            self.recovery.entries.remove(key);
        } else if let Observation::Unconfirmed { checked, .. } = &mut entry.observation {
            *checked = true;
        }
    }

    /// Drops an earlier result that would read as the result of a newer operation.
    pub(super) fn forget_recovery(&mut self, key: &RecoveryKey) {
        self.recovery.entries.remove(key);
    }

    /// Drops every observation, which cancels its reads. Runs when the workspace changes.
    pub(super) fn clear_recoveries(&mut self) {
        self.recovery.entries.clear();
        self.recovery.epoch += 1;
        self.recovery.origin = Default::default();
    }

    /// The panel's one button. It reads and never submits.
    fn refresh_recovery(&mut self, key: &RecoveryKey, cx: &mut Context<Self>) {
        let Some(entry) = self.recovery.entries.get_mut(key) else {
            return;
        };
        if entry.observation.is_unconfirmed() {
            self.read_recovery_state(key, cx);
        } else {
            entry.observation.recheck();
            self.reread_recovering_argo(key, cx);
        }
        self.watch_recovery(key.clone(), cx);
        cx.notify();
    }

    /// The result of the last operation on this object in this workspace.
    pub(super) fn recovery_panel(
        &self,
        key: &RecoveryKey,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let entry = self.recovery.entries.get(key)?;
        let observation = &entry.observation;
        let (tone, badge) = observation.badge();
        let summary = observation.summary();
        let report = observation.report();
        let time = self
            .exact_timestamp_seconds(&entry.submitted_at)
            .unwrap_or_else(|| entry.submitted_at.clone());
        let name = entry.name.as_deref();
        let name = name.unwrap_or_else(|| model::operation_name(entry.subject.action));
        let operation = format!("After {name}, {time}");
        let control = if observation.is_unconfirmed() {
            Some("Retry state refresh")
        } else {
            observation.checkable().then_some("Check again")
        };
        let stopped = control
            .filter(|_| entry.stopped || !observation.reading())
            .map(|control| {
                format!("KubeCove stopped checking. Use {control} to read the current state.")
            });
        let checking = (observation.still_failing() && !entry.stopped)
            .then_some("KubeCove keeps checking, because the workload can still recover.");
        let read_error = observation.read_error().map(|error| {
            if entry.stopped {
                format!("Current status unavailable. {error}")
            } else {
                format!("Current status unavailable. Checking again every 15 seconds. {error}")
            }
        });
        let key = key.clone();
        Some(
            ui::panel()
                .id("recovery-panel")
                .test_support()
                .aria_label(badge)
                .aria_description(summary.clone())
                .flex()
                .flex_col()
                .gap(px(8.))
                .p(px(12.))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.))
                        .child(ui::semibold(ui::sm("Recovery")))
                        .child(ui::status_badge(tone, badge)),
                )
                .child(
                    ui::muted(ui::xs(operation.clone()))
                        .id("recovery-operation")
                        .test_support()
                        .aria_label(operation),
                )
                .child(
                    ui::xs(summary.clone())
                        .id("recovery-summary")
                        .test_support()
                        .aria_label(summary),
                )
                .children(observation.blocks().then(|| {
                    let waiting = waiting(entry.subject.action);
                    ui::xs(waiting)
                        .id("recovery-waiting")
                        .test_support()
                        .aria_label(waiting)
                }))
                // The answer above a Flux panel already says this.
                .children(
                    observation
                        .lost_answer()
                        .filter(|_| !model::is_flux(entry.subject.action))
                        .map(|message| {
                            let label = format!("Operation unconfirmed. {message}");
                            ui::xs(label.clone())
                                .id("recovery-unconfirmed")
                                .test_support()
                                .aria_label(label)
                                .text_color(Tokens::destructive())
                        }),
                )
                .children(report.map(|report| stages(&report.stages)))
                .children(report.into_iter().flat_map(|report| {
                    report
                        .workloads
                        .iter()
                        .enumerate()
                        .map(|(index, workload)| {
                            let label = model::workload_label(workload);
                            ui::muted(ui::xs(label.clone()))
                                .id(SharedString::from(format!("recovery-workload:{index}")))
                                .test_support()
                                .aria_label(label)
                        })
                }))
                .children(report.into_iter().flat_map(|report| {
                    report.gaps.iter().enumerate().map(|(index, gap)| {
                        let label = format!("Not read: {}", gap.message);
                        ui::muted(ui::xs(label.clone()))
                            .id(SharedString::from(format!("recovery-gap:{index}")))
                            .test_support()
                            .aria_label(label)
                    })
                }))
                .children(read_error.map(|label| {
                    ui::xs(label.clone())
                        .id("recovery-read-error")
                        .test_support()
                        .aria_label(label)
                        .text_color(Tokens::destructive())
                }))
                .children(checking.map(|label| {
                    ui::muted(ui::xs(label))
                        .id("recovery-checking")
                        .test_support()
                        .aria_label(label)
                }))
                .children(stopped.map(|label| {
                    ui::muted(ui::xs(label.clone()))
                        .id("recovery-stopped")
                        .test_support()
                        .aria_label(label)
                }))
                .when_some(control, |panel, control| {
                    panel.child(
                        div().flex().child(
                            button(Variant::Outline, 24., false)
                                .id("recovery-refresh")
                                .test_support()
                                .aria_label(control)
                                .child(control)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.refresh_recovery(&key, cx);
                                })),
                        ),
                    )
                })
                .into_any_element(),
        )
    }
}

fn stages(stages: &[RecoveryStage]) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .children(stages.iter().map(stage_row))
}

fn stage_row(stage: &RecoveryStage) -> impl IntoElement + use<> {
    let name = model::stage_label(stage.kind);
    let (icon, color) = match stage.state {
        RecoveryStageState::Confirmed => ("circle-check", Palette::emerald400()),
        RecoveryStageState::Waiting => ("clock", Tokens::muted_foreground()),
        RecoveryStageState::Failed => ("circle-x", Tokens::destructive()),
        RecoveryStageState::Superseded => ("circle-alert", Palette::amber400()),
        RecoveryStageState::Unknown | RecoveryStageState::NotApplicable => {
            ("circle-help", Tokens::muted_foreground())
        }
    };
    let state = model::state_label(stage.state);
    div()
        .id(SharedString::from(format!("recovery-stage:{name}")))
        .test_support()
        .aria_label(format!("{name}: {state}"))
        .aria_description(stage.message.clone())
        .flex()
        .items_start()
        .gap(px(8.))
        .child(ui::icon(icon, 14., color).mt(px(2.)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(ui::medium(ui::xs(format!("{name}: {state}"))))
                .child(ui::muted(ui::xs(stage.message.clone()))),
        )
}
