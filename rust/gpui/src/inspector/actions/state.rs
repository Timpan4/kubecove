//! Actions tab session (ADR 0004, ADR 0024), ported from
//! `resourceActionSession.ts`: the permission baseline, typed edit drafts,
//! the server dry-run review and the guarded execution that follows it. Each
//! load and review owns its task, so replacing or closing one drops its result.
//! A running execution is the exception: closing the detail keeps its write
//! running and drops only its result, as the web session does.

use super::super::Inspector;
use super::super::detail::Detail;
use super::super::request::{Fetch, InFlight};
use crate::actions::{self, ActionRow, RowId};
use crate::unified_diff::{self, DiffLine};
use gpui_kit::component::{
    WindowExt,
    input::{InputEvent, InputState},
};
use gpui_kit::{AppContext, Context, Entity, FocusHandle, SharedString, Subscription, Window};
use kubecove_lib::models::{
    ResourceActionEdits, ResourceActionKind, ResourceActionPreview, ResourceActionRequest,
    ResourceActionState, ResourceSummary,
};
use std::rc::Rc;

/// Where a review stands. A step that waits on the API server owns that call,
/// so closing or replacing the review cancels it.
pub(super) enum ReviewStep {
    Checking {
        _read: InFlight,
    },
    /// The dry run failed, so nothing can execute.
    Rejected(String),
    /// The API server accepted the dry run.
    Previewed(Box<Previewed>),
}

pub(super) struct Previewed {
    pub preview: ResourceActionPreview,
    pub diff: Vec<DiffLine>,
    pub diff_text: SharedString,
    pub execution: Execution,
}

pub(super) enum Execution {
    /// Waits for the user to apply the previewed action.
    Pending,
    Running(RunningAction),
    /// The API server may have received the failed execution.
    Failed(String),
}

/// An `execute_action` call in flight. Dropping it aborts a write the API
/// server may already have applied, so closing the detail moves it to
/// `Inspector::running_actions` until it finishes.
pub(in crate::inspector) struct RunningAction {
    id: Rc<()>,
    _call: InFlight,
}

pub(super) struct Review {
    pub action: ResourceActionKind,
    pub name: String,
    request: ResourceActionRequest,
    pub step: ReviewStep,
    /// A delete review folds its diff behind the target summary.
    pub diff_open: bool,
    /// Tab stop of the diff disclosure, so Enter or Space can open it.
    pub diff_focus: FocusHandle,
}

impl Review {
    fn execution(&self) -> Option<&Execution> {
        match &self.step {
            ReviewStep::Previewed(previewed) => Some(&previewed.execution),
            _ => None,
        }
    }

    pub fn executing(&self) -> bool {
        matches!(self.execution(), Some(Execution::Running(_)))
    }

    /// Whether this review runs the execution `id` names.
    fn runs(&self, id: &Rc<()>) -> bool {
        matches!(self.execution(), Some(Execution::Running(running)) if Rc::ptr_eq(&running.id, id))
    }

    pub fn busy(&self) -> bool {
        matches!(self.step, ReviewStep::Checking { .. }) || self.executing()
    }

    /// A successful preview still waits for the explicit action button.
    pub fn can_execute(&self) -> bool {
        matches!(self.execution(), Some(Execution::Pending))
    }
}

pub(in crate::inspector) struct ActionsState {
    resource: ResourceSummary,
    pub(super) rows: Vec<ActionRow>,
    pub(super) filter: Entity<InputState>,
    /// The trimmed, lowercased filter.
    pub(super) query: String,
    /// The loaded baseline. It stays while `load` reads again after an action.
    pub(super) state: Option<ResourceActionState>,
    /// The baseline read: `Ready` holds `state`, `Failed` leaves it empty.
    pub(super) error_expanded: bool,
    pub(super) load: Fetch<()>,
    /// The numeric replica draft. Other row deltas live in `edits`.
    pub(super) replicas: Option<i32>,
    pub(super) edits: ResourceActionEdits,
    pub(super) pending_labels: Vec<(RowId, SharedString)>,
    pub(super) current_labels: Vec<(RowId, SharedString)>,
    pub(super) editor: super::editors::ActionEditor,
    pub(super) new_entries:
        std::collections::HashMap<super::fields::GroupKind, super::fields::NewEntry>,
    pub(super) revision: Option<i64>,
    pub(super) expanded: Option<RowId>,
    pub(super) replicas_input: Entity<InputState>,
    pub(super) review: Option<Review>,
    /// Effect of the last successful action.
    pub(super) result: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl ActionsState {
    pub(in crate::inspector) fn filter_to(
        &mut self,
        query: &'static str,
        window: &mut Window,
        cx: &mut Context<Inspector>,
    ) {
        // Programmatic input changes do not emit InputEvent::Change.
        self.query = query.to_owned();
        self.filter
            .update(cx, |input, cx| input.set_value(query, window, cx));
    }

    pub(super) fn resource(&self) -> &ResourceSummary {
        &self.resource
    }

    pub(super) fn loading(&self) -> bool {
        self.load.loading()
    }

    pub(in crate::inspector) fn pending(&self) -> usize {
        usize::from(self.replicas.is_some())
            + self
                .rows
                .iter()
                .map(|r| super::drafts::count(&self.edits, r.id))
                .sum::<usize>()
    }

    pub(in crate::inspector) fn is_executing_edit(&self) -> bool {
        self.review
            .as_ref()
            .is_some_and(|review| review.action == ResourceActionKind::Edit && review.executing())
    }
}

/// `setReplicas(Number(value))`: an empty field reads as zero; anything that
/// is not a non-negative integer leaves the draft unchanged.
fn parse_replicas(value: &str) -> Option<i32> {
    let number = match value.trim() {
        "" => 0.,
        text => text.parse::<f64>().ok()?,
    };
    (number.fract() == 0. && number >= 0. && number <= f64::from(i32::MAX)).then_some(number as i32)
}

impl Inspector {
    pub(in crate::inspector) fn actions_state(&mut self) -> Option<&mut ActionsState> {
        match &mut self.detail {
            Detail::Ready(detail) => detail.actions.as_mut(),
            _ => None,
        }
    }

    pub(in crate::inspector) fn discard_action_drafts(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(actions) = self.actions_state() {
            if actions.is_executing_edit() {
                return;
            }
            if matches!(
                actions.review,
                Some(Review {
                    action: ResourceActionKind::Edit,
                    ..
                })
            ) {
                actions.review = None;
            }
            actions.replicas = None;
            actions.edits = Default::default();
        }
        self.reset_action_editor(window, cx);
        self.refresh_action_labels(cx);
        let _ = self.take_draft_navigation();
        cx.notify();
    }

    /// Cache draft labels on changes so rendering only clones shared strings.
    pub(in crate::inspector) fn refresh_action_labels(&mut self, cx: &mut Context<Self>) {
        if let Some(a) = self.actions_state() {
            a.pending_labels = a
                .rows
                .iter()
                .filter_map(|row| {
                    let label = if row.id == RowId::Replicas {
                        a.replicas.map(|replicas| format!("Pending: {replicas}"))
                    } else {
                        super::drafts::pending_label(&a.edits, row.id)
                    };
                    label.map(|label| (row.id, label.into()))
                })
                .collect();
        }
        cx.notify();
    }

    /// Creates the session and loads the baseline the first time the tab opens.
    pub(in crate::inspector) fn open_actions(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Detail::Ready(detail) = &mut self.detail else {
            return;
        };
        if detail.actions.is_some() {
            return;
        }
        let resource = detail.data.summary.clone();
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter actions"));
        let replicas_input = cx.new(|cx| InputState::new(window, cx));
        let subscriptions = vec![
            cx.subscribe_in(&filter, window, |this, state, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    let query = state.read(cx).value().trim().to_lowercase();
                    if let Some(actions) = this.actions_state() {
                        actions.query = query;
                    }
                    cx.notify();
                }
            }),
            cx.subscribe_in(&replicas_input, window, |this, state, event, _, cx| {
                if !matches!(event, InputEvent::Change) {
                    return;
                }
                let value = parse_replicas(&state.read(cx).value());
                if let Some(actions) = this.actions_state()
                    && actions.state.is_some()
                    && !actions.loading()
                    && let Some(value) = value
                {
                    actions.replicas = Some(value);
                }
                this.refresh_action_labels(cx);
            }),
        ];
        let rows = actions::rows(&resource);
        detail.actions = Some(ActionsState {
            rows,
            resource,
            filter,
            query: String::new(),
            state: None,
            error_expanded: false,
            load: Fetch::Idle,
            replicas: None,
            edits: ResourceActionEdits::default(),
            pending_labels: Vec::new(),
            current_labels: Vec::new(),
            editor: Default::default(),
            new_entries: Default::default(),
            revision: None,
            expanded: None,
            replicas_input,
            review: None,
            result: None,
            _subscriptions: subscriptions,
        });
        self.load_action_state(window, cx);
    }

    /// `loadBaseline`; `retry` calls it again after a failure.
    pub(super) fn load_action_state(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let backend = self.backend.clone();
        let timings = self.timings.clone();
        let Some(actions) = self.actions_state() else {
            return;
        };
        if actions.rows.is_empty() {
            return;
        }
        let read = backend.action_state(kubecove_lib::models::ResourceActionStateRequest {
            target: actions::target(&actions.resource),
            kubeconfig_env_var: None,
        });
        let read = timings.measure("get_resource_action_state", read);
        actions.error_expanded = false;
        actions.load = Fetch::start(cx.spawn_in(window, async move |this, cx| {
            let result = read.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let row = if let Some(actions) = this.actions_state() {
                    actions.load = match result {
                        Ok(state) => {
                            actions.current_labels = actions
                                .rows
                                .iter()
                                .map(|row| {
                                    (
                                        row.id,
                                        actions::current_label(
                                            row,
                                            Some(&state),
                                            &actions.resource.kind,
                                        )
                                        .into(),
                                    )
                                })
                                .collect();
                            actions.state = Some(state);
                            Fetch::Ready(())
                        }
                        Err(error) => {
                            actions.state = None;
                            actions.current_labels.clear();
                            Fetch::Failed(error.message)
                        }
                    };
                    actions.expanded
                } else {
                    None
                };
                if let Some(row) = row {
                    this.prepare_action_editor(row, window, cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Opens a row editor with its draft or the loaded baseline.
    pub(super) fn toggle_action_row(
        &mut self,
        row: RowId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(actions) = self.actions_state() else {
            return;
        };
        if actions.expanded == Some(row) {
            actions.expanded = None;
        } else {
            actions.expanded = Some(row);
            let value = actions
                .replicas
                .or(actions.state.as_ref().and_then(|state| state.replicas))
                .unwrap_or(0)
                .to_string();
            let input = actions.replicas_input.clone();
            input.update(cx, |input, cx| input.set_value(value, window, cx));
        }
        self.prepare_action_editor(row, window, cx);
        cx.notify();
    }

    /// `review`: a server dry run of the exact target, shown in the dialog.
    pub(super) fn review_action(
        &mut self,
        action: ResourceActionKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let backend = self.backend.clone();
        let timings = self.timings.clone();
        let Some(actions) = self.actions_state() else {
            return;
        };
        if actions.loading() || !actions::allowed(actions.state.as_ref(), action) {
            return;
        }
        if action == ResourceActionKind::Edit && actions.pending() == 0 {
            return;
        }
        // A running execution keeps its result and refresh.
        if actions.review.as_ref().is_some_and(Review::executing) {
            return;
        }
        let replicas = (action == ResourceActionKind::Edit)
            .then_some(actions.replicas)
            .flatten();
        let mut request = actions::review_request(&actions.resource, action, replicas);
        if action == ResourceActionKind::Edit {
            let mut edits = actions.edits.clone();
            edits.replicas = replicas;
            request.edits = Some(edits);
        }
        if action == ResourceActionKind::Rollback {
            let Some(revision) = actions.revision else {
                return;
            };
            request.revision = Some(revision);
        }
        let read = backend.preview_action(request.clone());
        let read = timings.measure("preview_action", read);
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = read.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(review) = this.actions_state().and_then(|a| a.review.as_mut()) {
                    review.step = match result {
                        Ok(preview) => {
                            let diff =
                                unified_diff::compact(&preview.before_yaml, &preview.after_yaml);
                            let diff_text = diff
                                .iter()
                                .map(|line| line.text.as_ref())
                                .collect::<Vec<_>>()
                                .join("\n")
                                .into();
                            ReviewStep::Previewed(Box::new(Previewed {
                                preview,
                                diff,
                                diff_text,
                                execution: Execution::Pending,
                            }))
                        }
                        // A failed dry run shows its error and never executes.
                        Err(error) => ReviewStep::Rejected(error.message),
                    };
                }
                if this.persisted.preferences.skip_change_review
                    && action != ResourceActionKind::Delete
                {
                    this.execute_review(window, cx);
                }
                cx.notify();
                window.refresh();
            });
        });
        let Some(actions) = self.actions_state() else {
            return;
        };
        actions.result = None;
        actions.review = Some(Review {
            action,
            name: actions.resource.name.clone(),
            request,
            step: ReviewStep::Checking { _read: task.into() },
            diff_open: false,
            diff_focus: cx.focus_handle().tab_stop(true),
        });
        self.open_review_dialog(window, cx);
        cx.notify();
    }

    /// `execute`: consume the backend-owned review.
    pub(super) fn execute_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let backend = self.backend.clone();
        let timings = self.timings.clone();
        let Some(actions) = self.actions_state() else {
            return;
        };
        let Some(review) = actions.review.as_mut() else {
            return;
        };
        if !review.can_execute() {
            return;
        }
        let ReviewStep::Previewed(previewed) = &mut review.step else {
            return;
        };
        let request = &review.request;
        let reviewed_replicas = request.edits.as_ref().and_then(|edits| edits.replicas);
        let mut reviewed_edits = request.edits.clone().unwrap_or_default();
        reviewed_edits.replicas = None;
        let reviewed_edits = serde_json::to_value(reviewed_edits).expect("edits serialize");
        let edit = request.action == ResourceActionKind::Edit;
        let read = backend.execute_action(actions::action_confirmation(&previewed.preview));
        let read = timings.measure("execute_action", read);
        let id = Rc::new(());
        let current = id.clone();
        let call = cx.spawn_in(window, async move |this, cx| {
            let result = read.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.running_actions
                    .retain(|running| !Rc::ptr_eq(&running.id, &current));
                // A closed or replaced detail drops the result, as the web session does.
                let Some(actions) = this
                    .actions_state()
                    .filter(|actions| actions.review.as_ref().is_some_and(|r| r.runs(&current)))
                else {
                    return;
                };
                match result {
                    Ok(result) => {
                        // Drafts edited while this one executed stay pending.
                        if edit
                            && actions.replicas == reviewed_replicas
                            && serde_json::to_value(&actions.edits).expect("edits serialize")
                                == reviewed_edits
                        {
                            actions.replicas = None;
                            actions.edits = ResourceActionEdits::default();
                            actions.pending_labels.clear();
                            actions.editor = Default::default();
                            actions.new_entries.retain(|kind, _| {
                                matches!(kind, super::fields::GroupKind::Metadata(_))
                            });
                            actions.expanded = None;
                        }
                        actions.review = None;
                        actions.result = Some(result.effect);
                        window.defer(cx, |window, cx| {
                            if window.has_active_dialog(cx) {
                                window.close_dialog(cx);
                            }
                        });
                        // Later reviews wait for the reloaded baseline (ADR 0024).
                        this.load_action_state(window, cx);
                    }
                    Err(error) => {
                        if let Some(review) = actions.review.as_mut()
                            && let ReviewStep::Previewed(previewed) = &mut review.step
                        {
                            previewed.execution = Execution::Failed(error.message);
                        }
                    }
                }
                cx.notify();
                window.refresh();
            });
        });
        previewed.execution = Execution::Running(RunningAction {
            id,
            _call: call.into(),
        });
        self.invalidate_draft_navigation();
        cx.notify();
        window.refresh();
    }

    /// Moves an execution in flight out of the detail that is about to close,
    /// so the write finishes instead of aborting.
    pub(in crate::inspector) fn keep_action_execution(&mut self) {
        let Some(actions) = self.actions_state() else {
            return;
        };
        if !actions.review.as_ref().is_some_and(Review::executing) {
            return;
        }
        if let Some(Review {
            step: ReviewStep::Previewed(previewed),
            ..
        }) = actions.review.take()
            && let Execution::Running(running) = previewed.execution
        {
            self.running_actions.push(running);
        }
    }

    /// Shows or folds the dry-run diff of a delete review.
    pub(super) fn toggle_review_diff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(review) = self
            .actions_state()
            .and_then(|actions| actions.review.as_mut())
        else {
            return;
        };
        review.diff_open = !review.diff_open;
        cx.notify();
        window.refresh();
    }

    /// Enter in the review dialog, which the dialog delivers as Confirm.
    pub(super) fn review_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let on_disclosure = self
            .actions_state()
            .and_then(|actions| actions.review.as_ref())
            .is_some_and(|review| review.diff_focus.is_focused(window));
        if on_disclosure {
            self.toggle_review_diff(window, cx);
        }
    }

    /// `closeReview`: an executing review stays open.
    pub(super) fn close_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(actions) = self.actions_state() else {
            return;
        };
        if actions.review.as_ref().is_some_and(Review::executing) {
            return;
        }
        actions.review = None;
        // Deferred, so a dialog close callback never re-enters this update.
        window.defer(cx, |window, cx| {
            if window.has_active_dialog(cx) {
                window.close_dialog(cx);
            }
        });
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::parse_replicas;

    // Failure modes: an empty field must read as zero like `Number("")`;
    // fractions, negatives and text must not replace the draft.
    #[test]
    fn replicas_follow_number_coercion() {
        assert_eq!(parse_replicas(""), Some(0));
        assert_eq!(parse_replicas(" 3 "), Some(3));
        assert_eq!(parse_replicas("2.5"), None);
        assert_eq!(parse_replicas("-1"), None);
        assert_eq!(parse_replicas("abc"), None);
    }
}
