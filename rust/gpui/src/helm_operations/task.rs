//! One Helm operation (ADR 0050): the form, its review, at most one start (`run.rs`), and the run
//! the backend session owns.

use super::form::Form;
use super::model;
use super::problems::problems;
use super::run::{Following, Lost, POLL};
use crate::backend::Backend;
use crate::diagnostics::Timings;
use crate::preferences::TimestampTimezone;
use crate::ui::Tone;
use crate::unified_diff::DiffLine;
use gpui_kit::{
    App, Context, EventEmitter, FocusHandle, Focusable, ScrollHandle, SharedString, Subscription,
    Task, Window,
};
use kubecove_lib::models::{
    HelmOperationKind, HelmOperationPreview, HelmOperationRun, HelmOperationState,
    HelmOperationStateRequest, HelmSchemaState, HelmStorageKind,
};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TaskEvent {
    /// The user is done with the view, or hides a run that goes on.
    Closed,
    /// The user wants an empty form after a finished install.
    Another,
    /// The user wants to see the release that an install made.
    OpenRelease,
    /// Another phase shows, so the host starts at its top.
    Turned,
    /// The run ended or was lost. The release may have changed in both cases.
    Finished,
}

/// What every operation gets from the app.
pub(super) struct Session {
    pub(super) backend: Arc<dyn Backend>,
    pub(super) timings: Timings,
    pub(super) timezone: TimestampTimezone,
}

/// The release an operation changes, as it was read when the operation opened.
#[derive(Clone)]
pub(super) struct OpenRelease {
    pub(super) namespace: String,
    pub(super) name: String,
    pub(super) storage_kind: HelmStorageKind,
    pub(super) state: Rc<HelmOperationState>,
}

/// A phase that waits for an answer owns it, so leaving the phase drops the answer.
pub(super) enum Phase {
    Form {
        /// Why the last review could not be made.
        error: Option<String>,
    },
    Checking {
        _read: Task<()>,
    },
    Review {
        preview: Rc<HelmOperationPreview>,
        error: Option<String>,
    },
    /// The backend refused the start, so nothing was written. Its review is used up.
    Refused {
        preview: Rc<HelmOperationPreview>,
        message: String,
    },
    Starting {
        preview: Rc<HelmOperationPreview>,
        _call: Task<()>,
    },
    /// The answer to the start was lost, and no run shows that it arrived.
    Lost(Box<Lost>),
    Run(Box<Following>),
}

pub(super) struct HelmTask {
    pub(super) backend: Arc<dyn Backend>,
    pub(super) timings: Timings,
    pub(super) timezone: TimestampTimezone,
    pub(super) kind: HelmOperationKind,
    pub(super) context: String,
    /// Absent for an install and for a run that was found again.
    pub(super) release: Option<OpenRelease>,
    /// The page around it scrolls and has its own title.
    pub(super) embedded: bool,
    pub(super) form: Form,
    pub(super) phase: Phase,
    /// The release may have changed, so the next review starts from its state now.
    pub(super) stale: bool,
    /// The open manifests and diffs. Lines are computed when the user opens one.
    pub(super) diffs: HashMap<String, Rc<[DiffLine]>>,
    /// Whether a long list also shows its unchanged objects.
    pub(super) unfolded: bool,
    /// Why this operation shows although another one was asked for.
    pub(super) remark: Option<&'static str>,
    pub(super) scroll: ScrollHandle,
    pub(super) focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<TaskEvent> for HelmTask {}

impl Focusable for HelmTask {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl HelmTask {
    pub(super) fn new(
        session: Session,
        kind: HelmOperationKind,
        context: String,
        release: Option<OpenRelease>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut task = Self::with(session, kind, context, window, cx);
        task.release = release;
        task.embedded = kind == HelmOperationKind::Install;
        if task.takes_chart() {
            // An upgrade usually takes another version of the same chart.
            let chart = (task.release.iter())
                .flat_map(|release| &release.state.revisions)
                .find_map(|revision| revision.chart.clone());
            if let Some(chart) = chart {
                task.form
                    .chart
                    .name
                    .update(cx, |input, cx| input.set_value(chart.name, window, cx));
            }
            task.load_sources(cx);
        }
        task
    }

    /// Follows a run this backend session already has.
    pub(super) fn reopen(
        session: Session,
        run: HelmOperationRun,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let context = run.target.cluster_context.clone();
        let mut task = Self::with(session, run.operation, context, window, cx);
        task.phase = Phase::Run(Box::new(Following::new(run)));
        task.poll(POLL, cx);
        task
    }

    fn with(
        session: Session,
        kind: HelmOperationKind,
        context: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let form = Form::new(window, cx);
        let _subscriptions = form.follow(cx);
        Self {
            backend: session.backend,
            timings: session.timings,
            timezone: session.timezone,
            kind,
            context,
            release: None,
            embedded: false,
            form,
            phase: Phase::Form { error: None },
            stale: false,
            diffs: HashMap::new(),
            unfolded: false,
            remark: None,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            _subscriptions,
        }
    }

    pub(super) fn takes_chart(&self) -> bool {
        matches!(
            self.kind,
            HelmOperationKind::Install | HelmOperationKind::Upgrade
        )
    }

    /// A start is on its way, or a run goes on.
    pub(super) fn active(&self) -> bool {
        match &self.phase {
            Phase::Run(following) => following.active(),
            _ => self.starting(),
        }
    }

    /// The start is on its way. Dropping the view now would lose its answer.
    pub(super) fn starting(&self) -> bool {
        match &self.phase {
            Phase::Starting { .. } => true,
            Phase::Lost(lost) => !lost.looked,
            _ => false,
        }
    }

    pub(super) fn run(&self) -> Option<&HelmOperationRun> {
        match &self.phase {
            Phase::Run(following) => Some(&following.run),
            _ => None,
        }
    }

    pub(super) fn preview(&self) -> Option<&Rc<HelmOperationPreview>> {
        match &self.phase {
            Phase::Review { preview, .. }
            | Phase::Refused { preview, .. }
            | Phase::Starting { preview, .. } => Some(preview),
            Phase::Lost(lost) => Some(&lost.preview),
            _ => None,
        }
    }

    pub(super) fn title(&self) -> SharedString {
        let noun = model::noun(self.kind);
        if let Some(preview) = self.preview() {
            let release = model::release_name(&preview.target);
            return format!("Review {noun} of {release}").into();
        }
        if let Some(run) = self.run() {
            return self.name_of(run).into();
        }
        match &self.release {
            Some(release) => format!(
                "{} {}/{}",
                model::action(self.kind),
                release.namespace,
                release.name
            )
            .into(),
            None => model::action(self.kind).into(),
        }
    }

    /// Such as "Upgrade operations/api".
    fn name_of(&self, run: &HelmOperationRun) -> String {
        let action = match self.kind {
            HelmOperationKind::Install => "Install",
            kind => model::action(kind),
        };
        format!("{action} {}", model::release_name(&run.target))
    }

    /// The run's name and where it is, for a notice.
    pub(super) fn progress(&self) -> Option<(String, Tone, &'static str)> {
        let Phase::Run(following) = &self.phase else {
            return None;
        };
        let (tone, state) = model::run_title(&following.run, following.lost);
        Some((self.name_of(&following.run), tone, state))
    }

    pub(super) fn turn(&mut self, phase: Phase, cx: &mut Context<Self>) {
        self.phase = phase;
        self.scroll.set_offset(Default::default());
        cx.emit(TaskEvent::Turned);
        cx.notify();
    }

    /// Reads a review of the form. A start that may have arrived is never reviewed again from
    /// here, because the release has to be checked first.
    pub(super) fn review(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if !matches!(
            self.phase,
            Phase::Form { .. } | Phase::Review { .. } | Phase::Refused { .. }
        ) {
            return;
        }
        if let Err(reason) = self.request(cx) {
            self.turn(
                Phase::Form {
                    error: Some(reason.into()),
                },
                cx,
            );
            return;
        }
        let state = self.stale.then(|| self.state_request()).flatten();
        let state = state.map(|request| {
            let read = self.backend.helm_operation_state(request);
            self.timings.measure("get_helm_operation_state", read)
        });
        self.diffs.clear();
        self.unfolded = false;
        let read = cx.spawn(async move |this, cx| {
            if let Some(state) = state {
                let state = state.await;
                let read = this.update(cx, |this, cx| match state {
                    Ok(state) => {
                        this.stale = false;
                        if let Some(release) = &mut this.release {
                            release.state = Rc::new(state);
                        }
                        true
                    }
                    Err(error) => {
                        let error = Some(error.message);
                        this.turn(Phase::Form { error }, cx);
                        false
                    }
                });
                if !read.unwrap_or(false) {
                    return;
                }
            }
            let read = this.update(cx, |this, cx| {
                let request = this.request(cx)?;
                let read = this.backend.preview_helm_operation(request);
                Ok::<_, &'static str>(this.timings.measure("preview_helm_operation", read))
            });
            let result = match read {
                Ok(Ok(read)) => read.await.map_err(|error| error.message),
                Ok(Err(reason)) => Err(reason.to_owned()),
                Err(_) => return,
            };
            let _ = this.update(cx, |this, cx| this.reviewed(result, cx));
        });
        self.turn(Phase::Checking { _read: read }, cx);
    }

    fn state_request(&self) -> Option<HelmOperationStateRequest> {
        self.release
            .as_ref()
            .map(|release| HelmOperationStateRequest {
                target: release.state.target.clone(),
                storage_kind: release.storage_kind,
                kubeconfig_env_var: None,
            })
    }

    fn reviewed(&mut self, result: Result<HelmOperationPreview, String>, cx: &mut Context<Self>) {
        match result {
            Ok(preview) => {
                let refusal = preview.schema_message.as_deref();
                self.form.values_error = refusal
                    .filter(|_| preview.schema == HelmSchemaState::Failed)
                    .map(|message| problems(message, &self.form.values.read(cx).value()));
                let preview = Rc::new(preview);
                self.turn(
                    Phase::Review {
                        preview,
                        error: None,
                    },
                    cx,
                );
            }
            Err(message) => {
                // The refusal may be about the revision, which the next review then reads again.
                self.stale = true;
                self.turn(
                    Phase::Form {
                        error: Some(message),
                    },
                    cx,
                );
            }
        }
    }

    /// Goes back to the form, which kept its input. The review is dropped.
    pub(super) fn change(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if matches!(
            self.phase,
            Phase::Checking { .. } | Phase::Review { .. } | Phase::Refused { .. }
        ) {
            self.turn(Phase::Form { error: None }, cx);
        }
    }

    /// Ends the form or a review, or asks the host to hide a run that goes on.
    pub(super) fn close(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if !self.starting() {
            cx.emit(TaskEvent::Closed);
        }
    }

    pub(super) fn another(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if !self.active() {
            cx.emit(TaskEvent::Another);
        }
    }

    pub(super) fn open_release(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(TaskEvent::OpenRelease);
    }

    /// Escape. It never drops a values document: a review goes back to the form, and the form stays.
    pub(super) fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = !self.form.values.read(cx).value().trim().is_empty();
        match &self.phase {
            Phase::Form { .. } if typed => {}
            Phase::Checking { .. } | Phase::Review { .. } | Phase::Refused { .. } if typed => {
                self.change(window, cx);
            }
            _ => self.close(window, cx),
        }
    }
}
