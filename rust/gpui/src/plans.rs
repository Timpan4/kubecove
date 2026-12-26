//! One reviewed Plan (ADR 0045): its review, at most one start, and the run the backend session
//! owns. This side only reads the run. A lost answer to the start is looked up in the session's
//! runs and never sent again.
//!
//! Any page can embed a `PlanView`. `inspector/plans.rs` hosts one in a dialog.

mod model;
mod view;

use crate::backend::{Backend, Read};
use crate::diagnostics::Timings;
use crate::ui::Tone;
use gpui_kit::{
    App, Context, EventEmitter, FocusHandle, Focusable, ScrollHandle, SharedString, Task,
    WeakEntity,
};
use kubecove_lib::models::{
    AppError, PlanConfirmation, PlanFailurePolicy, PlanKind, PlanPreview, PlanRequest, PlanRun,
    PlanRunRequest,
};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

const POLL: Duration = Duration::from_secs(1);
/// The wait doubles after each failed read, up to 16 seconds.
const MAX_BACKOFF: u32 = 4;

/// Reads a review for this failure policy. It runs again for every new review, so it only reads.
pub(crate) type PlanSource = Rc<dyn Fn(&dyn Backend, PlanFailurePolicy) -> Read<PlanPreview>>;

/// Reviews manifests, a bulk action or a Node drain. The view chooses the failure policy.
pub(crate) fn request_source(request: PlanRequest) -> PlanSource {
    Rc::new(move |backend, on_failure| {
        backend.preview_plan(PlanRequest {
            on_failure,
            ..request.clone()
        })
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PlanEvent {
    /// The user is done with the view.
    Closed,
    /// The backend session owns a run now. The review is used up.
    Started,
    /// The run ended or was lost. Objects may have changed in both cases.
    Finished,
}

/// A phase that waits for an answer owns it, so leaving the phase drops the answer.
enum Phase {
    Checking {
        _read: Task<()>,
    },
    /// The review or the start was refused. Nothing was started.
    Refused {
        message: String,
    },
    Review {
        preview: Rc<PlanPreview>,
        error: Option<String>,
    },
    Starting {
        preview: Rc<PlanPreview>,
        _call: Task<()>,
    },
    /// The answer to the start was lost, and no run shows that it arrived.
    Lost(Box<Lost>),
    Run(Box<Following>),
}

struct Lost {
    preview: Rc<PlanPreview>,
    /// Runs from before the start, so an earlier run with the same input is not taken for this one.
    known: HashSet<String>,
    /// What the backend answered when it refused the start.
    refusal: Option<String>,
    /// The runs were read once, or that read failed. Until then the start still waits for an answer.
    looked: bool,
    /// Why the runs could not be read.
    error: Option<String>,
    look: Option<Task<()>>,
}

struct Following {
    run: PlanRun,
    /// The backend no longer has the run.
    lost: bool,
    /// Why the last read failed. The run goes on without this view.
    contact: Option<String>,
    stop_error: Option<String>,
    stop: Option<Task<()>>,
    poll: Option<Task<()>>,
}

enum Contact {
    Found(PlanRun),
    Gone,
    Failed(AppError),
}

pub(crate) struct PlanView {
    backend: Arc<dyn Backend>,
    timings: Timings,
    /// A noun phrase in the middle of a sentence, such as "bulk restart".
    subject: SharedString,
    /// Absent for a run that was found again, which has no input to review.
    source: Option<PlanSource>,
    on_failure: PlanFailurePolicy,
    phase: Phase,
    /// The open diffs by item. Lines are computed when the user opens one.
    diffs: HashMap<String, Rc<[crate::unified_diff::DiffLine]>>,
    /// Why this Plan shows although another one was asked for.
    remark: Option<SharedString>,
    scroll: ScrollHandle,
    focus: FocusHandle,
}

impl EventEmitter<PlanEvent> for PlanView {}

impl Focusable for PlanView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl PlanView {
    /// Reads the first review at once. It starts with the policy that stops at a failure.
    /// `subject` is a noun phrase in the middle of a sentence, such as "manifests". It gives
    /// "Review manifests", "Manifests progress" and "Manifests result".
    pub(crate) fn new(
        backend: Arc<dyn Backend>,
        timings: Timings,
        subject: impl Into<SharedString>,
        source: PlanSource,
        cx: &mut Context<Self>,
    ) -> Self {
        let unread = Phase::Refused {
            message: String::new(),
        };
        let mut view = Self::with(backend, timings, subject.into(), Some(source), unread, cx);
        view.review(cx);
        view
    }

    /// Follows a run this backend session already has.
    pub(crate) fn reopen(
        backend: Arc<dyn Backend>,
        timings: Timings,
        run: PlanRun,
        cx: &mut Context<Self>,
    ) -> Self {
        let subject = model::subject(&run).into();
        let phase = Phase::Run(Box::new(Following::new(run)));
        let mut view = Self::with(backend, timings, subject, None, phase, cx);
        view.poll(POLL, cx);
        view
    }

    fn with(
        backend: Arc<dyn Backend>,
        timings: Timings,
        subject: SharedString,
        source: Option<PlanSource>,
        phase: Phase,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            backend,
            timings,
            subject,
            source,
            on_failure: PlanFailurePolicy::default(),
            phase,
            diffs: HashMap::new(),
            remark: None,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
        }
    }

    /// A start is on its way, or a run goes on.
    pub(crate) fn active(&self) -> bool {
        match &self.phase {
            Phase::Run(following) => following.active(),
            _ => self.starting(),
        }
    }

    /// The start is on its way. Dropping the view now would lose its answer.
    pub(crate) fn starting(&self) -> bool {
        match &self.phase {
            Phase::Starting { .. } => true,
            Phase::Lost(lost) => !lost.looked,
            _ => false,
        }
    }

    pub(crate) fn run(&self) -> Option<&PlanRun> {
        match &self.phase {
            Phase::Run(following) => Some(&following.run),
            _ => None,
        }
    }

    fn preview(&self) -> Option<&Rc<PlanPreview>> {
        match &self.phase {
            Phase::Review { preview, .. } | Phase::Starting { preview, .. } => Some(preview),
            Phase::Lost(lost) => Some(&lost.preview),
            _ => None,
        }
    }

    pub(crate) fn kind(&self) -> Option<PlanKind> {
        self.run()
            .map(|run| run.kind)
            .or_else(|| self.preview().map(|preview| preview.kind))
    }

    pub(crate) fn title(&self) -> SharedString {
        match &self.phase {
            Phase::Run(following) if following.active() => {
                format!("{} progress", self.name()).into()
            }
            Phase::Run(_) => format!("{} result", self.name()).into(),
            _ => format!("Review {}", self.subject).into(),
        }
    }

    /// The subject at the start of a line.
    pub(crate) fn name(&self) -> String {
        model::capitalized(&self.subject)
    }

    /// Where the run is, and how many objects have which result.
    pub(crate) fn progress(&self) -> Option<(Tone, &'static str, String)> {
        let Phase::Run(following) = &self.phase else {
            return None;
        };
        let (tone, state) = model::run_title(&following.run, following.lost);
        Some((tone, state, model::run_counts(&following.run)))
    }

    pub(crate) fn set_remark(&mut self, remark: &'static str, cx: &mut Context<Self>) {
        self.remark = Some(remark.into());
        cx.notify();
    }

    /// Reads a new review of the same input. A start that may have arrived is never reviewed again
    /// from here, because its objects have to be checked first.
    fn review(&mut self, cx: &mut Context<Self>) {
        if !matches!(
            self.phase,
            Phase::Checking { .. } | Phase::Refused { .. } | Phase::Review { .. }
        ) {
            return;
        }
        let Some(source) = self.source.clone() else {
            return;
        };
        let read = source(self.backend.as_ref(), self.on_failure);
        let read = self.timings.measure("preview_plan", read);
        self.diffs.clear();
        self.phase = Phase::Checking {
            _read: cx.spawn(async move |this, cx| {
                let result = read.await;
                let _ = this.update(cx, |this, cx| {
                    this.phase = match result {
                        Ok(preview) => Phase::Review {
                            preview: Rc::new(preview),
                            error: None,
                        },
                        Err(error) => Phase::Refused {
                            message: error.message,
                        },
                    };
                    cx.notify();
                });
            }),
        };
        cx.notify();
    }

    /// The policy is part of what was reviewed, so another one needs another review.
    fn set_policy(&mut self, on_failure: PlanFailurePolicy, cx: &mut Context<Self>) {
        if self.on_failure != on_failure && matches!(self.phase, Phase::Review { .. }) {
            self.on_failure = on_failure;
            self.review(cx);
        }
    }

    /// Sends the review ID. Leaving the review first is what makes a second click find none.
    fn start(&mut self, cx: &mut Context<Self>) {
        let Phase::Review { preview, .. } = &self.phase else {
            return;
        };
        let Some(review_id) = preview.review_id.clone() else {
            return;
        };
        let preview = preview.clone();
        let reviewed = preview.clone();
        let runs = self
            .timings
            .measure("list_plan_runs", self.backend.plan_runs());
        let call = cx.spawn(async move |this, cx| {
            let known: HashSet<String> = match runs.await {
                Ok(runs) => runs.into_iter().map(|run| run.run_id).collect(),
                Err(error) => {
                    // The review is still unused, so the user can confirm it again.
                    let _ = this.update(cx, |this, cx| {
                        this.phase = Phase::Review {
                            preview: reviewed,
                            error: Some(format!(
                                "Nothing was started. The runs of this session could not be read. {}",
                                error.message
                            )),
                        };
                        cx.notify();
                    });
                    return;
                }
            };
            let Ok(start) = this.update(cx, |this, _| {
                let start = this.backend.start_plan(PlanConfirmation { review_id });
                this.timings.measure("start_plan", start)
            }) else {
                return;
            };
            let result = start.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(run) => this.started(run, cx),
                Err(error) => {
                    this.phase = Phase::Lost(Box::new(Lost {
                        preview: reviewed,
                        known,
                        refusal: model::is_refusal(&error).then_some(error.message),
                        looked: false,
                        error: None,
                        look: None,
                    }));
                    this.look_for_run(cx);
                }
            });
        });
        self.phase = Phase::Starting {
            preview,
            _call: call,
        };
        cx.notify();
    }

    /// Looks for the run of a start that was not answered with one.
    fn look_for_run(&mut self, cx: &mut Context<Self>) {
        let Phase::Lost(lost) = &mut self.phase else {
            return;
        };
        if lost.look.is_some() {
            return;
        }
        let runs = self
            .timings
            .measure("list_plan_runs", self.backend.plan_runs());
        lost.look = Some(cx.spawn(async move |this, cx| {
            let result = runs.await;
            let _ = this.update(cx, |this, cx| this.looked_for_run(result, cx));
        }));
        cx.notify();
    }

    fn looked_for_run(&mut self, result: Result<Vec<PlanRun>, AppError>, cx: &mut Context<Self>) {
        let Phase::Lost(lost) = &mut self.phase else {
            return;
        };
        lost.look = None;
        lost.looked = true;
        lost.error = None;
        cx.notify();
        let runs = match result {
            Ok(runs) => runs,
            Err(error) => {
                lost.error = Some(error.message);
                return;
            }
        };
        let preview = &lost.preview;
        let run = runs.into_iter().find(|run| {
            !lost.known.contains(&run.run_id)
                && Some(&run.run_id) == preview.review_id.as_ref()
                && run.cluster_context == preview.cluster_context
                && run.kind == preview.kind
        });
        if let Some(run) = run {
            self.started(run, cx);
        } else if let Some(message) = lost.refusal.take() {
            self.phase = Phase::Refused { message };
        }
    }

    fn started(&mut self, run: PlanRun, cx: &mut Context<Self>) {
        let active = model::is_active(&run);
        self.diffs.clear();
        self.phase = Phase::Run(Box::new(Following::new(run)));
        cx.emit(PlanEvent::Started);
        if active {
            self.poll(POLL, cx);
        } else {
            cx.emit(PlanEvent::Finished);
        }
        cx.notify();
    }

    /// Reads the run until it ends. Only one loop runs, because a new one drops the one before it.
    fn poll(&mut self, first: Duration, cx: &mut Context<Self>) {
        let Phase::Run(following) = &mut self.phase else {
            return;
        };
        if !following.active() {
            return;
        }
        let run_id = following.run.run_id.clone();
        following.poll = Some(cx.spawn(async move |this, cx| {
            let (mut wait, mut failures) = (first, 0);
            loop {
                if !wait.is_zero() {
                    cx.background_executor().timer(wait).await;
                }
                let Some(contact) = read_run(&this, &run_id, cx).await else {
                    return;
                };
                failures = if matches!(contact, Contact::Failed(_)) {
                    (failures + 1).min(MAX_BACKOFF)
                } else {
                    0
                };
                wait = POLL * 2u32.pow(failures);
                let goes_on = this.update(cx, |this, cx| {
                    this.contacted(contact, cx);
                    this.active()
                });
                if !goes_on.unwrap_or(false) {
                    return;
                }
            }
        }));
    }

    fn contacted(&mut self, contact: Contact, cx: &mut Context<Self>) {
        let Phase::Run(following) = &mut self.phase else {
            return;
        };
        if !following.active() {
            return;
        }
        match contact {
            Contact::Found(run) => {
                let reconnected = following.contact.take().is_some();
                if !self.follow(run, cx) && reconnected {
                    cx.notify();
                }
            }
            Contact::Gone => {
                following.lost = true;
                following.contact = None;
                following.stop = None;
                model::lost_items(&mut following.run);
                cx.emit(PlanEvent::Finished);
                cx.notify();
            }
            Contact::Failed(error) => {
                following.contact = Some(error.message);
                cx.notify();
            }
        }
    }

    /// Shows what was read. Returns whether anything changed.
    fn follow(&mut self, run: PlanRun, cx: &mut Context<Self>) -> bool {
        let Phase::Run(following) = &mut self.phase else {
            return false;
        };
        if !following.active() || model::is_older(&run, &following.run) || run == following.run {
            return false;
        }
        following.run = run;
        if !following.active() {
            following.stop_error = None;
            cx.emit(PlanEvent::Finished);
        }
        cx.notify();
        true
    }

    /// Asks for a stop. The object in flight still finishes.
    fn stop(&mut self, cx: &mut Context<Self>) {
        let Phase::Run(following) = &mut self.phase else {
            return;
        };
        if !following.can_stop() {
            return;
        }
        let request = PlanRunRequest {
            run_id: following.run.run_id.clone(),
        };
        let stop = self
            .timings
            .measure("stop_plan_run", self.backend.stop_plan_run(request));
        following.stop_error = None;
        following.stop = Some(cx.spawn(async move |this, cx| {
            let result = stop.await;
            let _ = this.update(cx, |this, cx| {
                let Phase::Run(following) = &mut this.phase else {
                    return;
                };
                following.stop = None;
                match result {
                    Ok(run) => {
                        this.follow(run, cx);
                    }
                    Err(error) if following.active() => {
                        following.stop_error = Some(format!(
                            "The stop could not be confirmed. {}",
                            error.message
                        ));
                    }
                    Err(_) => {}
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn toggle_diff(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.diffs.remove(id).is_none()
            && let Some(preview) = self.preview()
            && let Some(item) = preview.items.iter().find(|item| item.id == id)
            && let Some((before, after)) = model::item_diff(item)
        {
            let lines = crate::unified_diff::compact(before, after).into();
            self.diffs.insert(id.to_owned(), lines);
        }
        cx.notify();
    }

    /// Ends a review, or asks the host to hide a run that goes on.
    pub(crate) fn close(&mut self, cx: &mut Context<Self>) {
        if !self.starting() {
            cx.emit(PlanEvent::Closed);
        }
    }
}

impl Following {
    fn new(run: PlanRun) -> Self {
        Self {
            run,
            lost: false,
            contact: None,
            stop_error: None,
            stop: None,
            poll: None,
        }
    }

    fn active(&self) -> bool {
        !self.lost && model::is_active(&self.run)
    }

    fn can_stop(&self) -> bool {
        !self.lost
            && self.stop.is_none()
            && self.run.state == kubecove_lib::models::PlanRunState::Running
    }
}

/// Reads one run, and the list of runs when that fails: only a list without the run shows that it
/// is gone. `None` when the view is gone.
async fn read_run(
    this: &WeakEntity<PlanView>,
    run_id: &str,
    cx: &mut gpui_kit::AsyncApp,
) -> Option<Contact> {
    let request = PlanRunRequest {
        run_id: run_id.to_owned(),
    };
    let read = this
        .update(cx, |this, _| {
            this.timings
                .measure("get_plan_run", this.backend.plan_run(request))
        })
        .ok()?;
    let error = match read.await {
        Ok(run) => return Some(Contact::Found(run)),
        Err(error) => error,
    };
    let runs = this
        .update(cx, |this, _| {
            this.timings
                .measure("list_plan_runs", this.backend.plan_runs())
        })
        .ok()?;
    Some(match runs.await {
        Ok(runs) => runs
            .into_iter()
            .find(|run| run.run_id == run_id)
            .map_or(Contact::Gone, Contact::Found),
        Err(_) => Contact::Failed(error),
    })
}
