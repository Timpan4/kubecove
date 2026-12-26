//! `StopExecSessionsDialog.svelte` and `openExecSessions.svelte.ts`.
use super::super::{
    Inspector, PageDestination,
    controls::{Variant, button},
    overlay_motion::Overlay,
    request::InFlight,
};
use super::workspace_leave::{Cleanup, WorkspaceReview};
use crate::targets::TestSupportExt;
use crate::ui;
use gpui_kit::{AnyElement, App, Context, Window, div, prelude::*, px};
use kubecove_lib::models::ResourceSummary;
use std::collections::HashSet;

type Navigation = Box<dyn FnOnce(&mut Inspector, &mut Window, &mut Context<Inspector>)>;

pub(in crate::inspector) enum LeaveIntent {
    /// Compound navigation, such as selecting a sidebar branch and its kinds.
    Navigate(Navigation),
    /// A change of kubeconfig source or server, which ends every session in the dock.
    EndSessions(Navigation),
    Close,
    Page(PageDestination),
    /// The resource and the tab `open_resource_on` asked for.
    Resource(
        Box<ResourceSummary>,
        Option<super::super::detail::DetailTab>,
    ),
    Namespace(Option<String>),
    ToggleNamespace {
        name: String,
        checked: bool,
    },
    WorkspaceKinds,
    IncidentResources(crate::incidents::Filter),
    Context(String),
    Workspace(u64),
    Launcher,
}

impl LeaveIntent {
    fn changes_workspace(&self) -> bool {
        matches!(self, Self::Launcher | Self::Workspace(_) | Self::Context(_))
    }

    pub(in crate::inspector) fn still_available(&self, inspector: &Inspector) -> bool {
        match self {
            Self::ToggleNamespace {
                name,
                checked: true,
            } => inspector.namespaces.iter().any(|item| item.name == *name),
            _ => true,
        }
    }
}

/// Only the original destination owns the session approval. A later one
/// must start its own review once the in-flight backend calls settle.
pub(super) enum AfterStop {
    Approved(LeaveIntent),
    Review(LeaveIntent),
    Stay,
}

pub(super) enum LeaveDialog {
    Closed,
    /// The dialog asks before this navigation stops the open sessions.
    Confirming(LeaveIntent, Option<Box<WorkspaceReview>>),
    Checking {
        _read: InFlight,
    },
    /// "Stop and leave" closed the dialog, as `answerStopPrompt` does, and the stops run.
    /// The intent runs once every session stopped; a failure keeps the workspace open,
    /// where the failed terminal shows the error.
    Stopping {
        after: AfterStop,
        reviewed_tabs: HashSet<usize>,
        reviewed_execs: HashSet<String>,
        _stop: InFlight,
    },
}

impl Inspector {
    pub(in crate::inspector) fn supersede_navigation(&mut self) {
        match &mut self.exec.leave {
            LeaveDialog::Checking { .. } | LeaveDialog::Confirming(..) => {
                self.exec.leave = LeaveDialog::Closed
            }
            LeaveDialog::Stopping { after, .. } => *after = AfterStop::Stay,
            _ => {}
        }
    }

    // A confirmed stop is committed at dispatch. A replacement can cancel
    // further dispatches, but cannot take effect until that call settles.
    pub(in crate::inspector) fn queue_during_stop(
        &mut self,
        intent: LeaveIntent,
    ) -> Option<LeaveIntent> {
        if let LeaveDialog::Stopping { after, .. } = &mut self.exec.leave {
            *after = AfterStop::Review(intent);
            None
        } else {
            Some(intent)
        }
    }

    /// Returns true when the caller must not leave now. Sessions live in the dock, so
    /// moving inside the workspace only waits for drafts and an approved stop.
    pub(in crate::inspector) fn defer_leave(
        &mut self,
        intent: LeaveIntent,
        cx: &mut Context<Self>,
    ) -> bool {
        self.guard_draft_leave(intent, cx).is_none()
    }

    pub(in crate::inspector) fn sessions_block_leave(&self) -> bool {
        self.exec.tabs.iter().any(|tab| tab.blocks_leave())
    }

    /// `confirmStoppingExecSessions`: runs `proceed` once the open sessions are stopped,
    /// after asking. Retention of other sessions does not cover the dock's own.
    pub(in crate::inspector) fn end_sessions(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        proceed: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.request_session_end(LeaveIntent::EndSessions(Box::new(proceed)), window, cx);
    }

    fn request_session_end(
        &mut self,
        intent: LeaveIntent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(intent) = self.guard_draft_leave(intent, cx) else {
            return;
        };
        if self.sessions_block_leave() {
            self.exec.leave = LeaveDialog::Confirming(intent, None);
            cx.notify();
        } else {
            self.leave_for(intent, window, cx);
        }
    }

    fn stop_exec_and_leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.exec.leave, LeaveDialog::Confirming(..)) {
            return;
        }
        let LeaveDialog::Confirming(intent, review) =
            std::mem::replace(&mut self.exec.leave, LeaveDialog::Closed)
        else {
            return;
        };
        if let Some(review) = review {
            self.check_workspace_sessions(intent, Some(review), window, cx);
        } else {
            self.stop_tabs_and_leave(intent, None, window, cx);
        }
    }

    pub(super) fn stop_tabs_and_leave(
        &mut self,
        intent: LeaveIntent,
        review: Option<Box<WorkspaceReview>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(intent) = self.guard_draft_leave(intent, cx) else {
            return;
        };
        // A manual stop still owns its stream until the backend returns.
        if self.exec.tabs.iter().any(|tab| tab.stop_pending()) {
            self.session_cleanup.notice =
                Some("Wait for the terminal to stop before leaving.".into());
            cx.notify();
            return;
        }
        if review.is_none() && !self.sessions_block_leave() {
            self.leave_for(intent, window, cx);
            return;
        }
        let scope = self.workspace_leave_scope(&intent);
        let backend = self.backend.clone();
        // Every start, including a restart, has its own key. Ordinary detail
        // leaves need the same protection as workspace changes during a stop.
        let keys: Vec<_> = self
            .exec
            .tabs
            .iter()
            .filter(|tab| tab.blocks_leave())
            .map(|tab| tab.key)
            .collect();
        let reviewed_tabs = keys.iter().copied().collect();
        let reviewed_execs = review
            .as_ref()
            .map_or_else(HashSet::new, |review| review.execs.clone());
        let stop = cx.spawn_in(window, async move |this, cx| {
            let tabs_covered = |this: &Self, reviewed_tabs: &HashSet<usize>| this.exec.tabs.iter()
                .all(|tab| !tab.blocks_leave() || reviewed_tabs.contains(&tab.key));
            let current = |this: &Self, cx: &App| {
                matches!(&this.exec.leave, LeaveDialog::Stopping { after: AfterStop::Approved(intent), reviewed_tabs, .. }
                    if intent.still_available(this) && this.workspace_leave_scope(intent) == scope
                        && !this.dirty(cx) && tabs_covered(this, reviewed_tabs))
            };
            let mut results = Vec::with_capacity(keys.len());
            let mut cancelled = false;
            for key in keys {
                // Leave undispatched tabs live if a previous await lost approval.
                let Ok(dispatch) = this.update(cx, |this, cx| {
                    if !current(this, cx) {
                        cancelled = true;
                        return None;
                    }
                    let tab = this.exec.tabs.iter_mut().find(|tab| tab.key == key)?;
                    let id = tab.stopping()?;
                    let stop = backend.stop_exec(id.clone());
                    cx.notify();
                    Some((id, stop))
                }) else {
                    return;
                };
                if cancelled {
                    break;
                }
                let Some((id, stop)) = dispatch else { continue };
                let result = stop.await;
                results.push((key, id, result));
            }
            let outcome = if cancelled {
                Ok(Cleanup::Cancelled)
            } else if let Some(review) = review.as_ref()
                && results
                    .iter()
                    .all(|(_, _, result)| matches!(result, Ok(true)))
            {
                review.finish(backend.as_ref(), || {
                    this.update(cx, |this, cx| current(this, cx)).unwrap_or(false)
                }).await
            } else {
                Ok(Cleanup::Complete(None))
            };
            let _ = this.update_in(cx, |this, window, cx| {
                let LeaveDialog::Stopping { after, reviewed_tabs, .. } =
                    std::mem::replace(&mut this.exec.leave, LeaveDialog::Closed)
                else {
                    return;
                };
                let mut stopped_all = results.iter().all(|(_, _, result)| matches!(result, Ok(true)));
                for (key, id, result) in results {
                    if let Some(tab) = this.exec.tabs.iter_mut().find(|tab| tab.key == key) {
                        stopped_all &= tab.stop_returned(id, result);
                    }
                }
                this.load_sessions(cx);
                // A draft refusal can hold a replacement instead of AfterStop::Review.
                // Discard must not revive it after a dispatched stop failed.
                if !stopped_all || outcome.is_err() {
                    let _ = this.take_draft_navigation();
                }
                let outcome = match outcome {
                    Ok(outcome) => outcome,
                    Err(message) => {
                        let reason = match &after {
                            AfterStop::Review(intent) if !intent.changes_workspace() => "Cannot leave this view.",
                            _ => "Cannot switch workspace.",
                        };
                        this.session_cleanup.notice = Some(format!("{reason} {message}"));
                        cx.notify();
                        return;
                    }
                };
                let intent = match after {
                    AfterStop::Approved(intent) => intent,
                    AfterStop::Review(next) => {
                        if stopped_all {
                            this.resume_navigation(next, window, cx);
                        }
                        cx.notify();
                        return;
                    }
                    AfterStop::Stay => {
                        cx.notify();
                        return;
                    }
                };
                if !stopped_all || !intent.still_available(this) || scope != this.workspace_leave_scope(&intent) {
                    cx.notify();
                    return;
                }
                if this.dirty(cx) {
                    this.resume_navigation(intent, window, cx);
                    return;
                }
                if !tabs_covered(this, &reviewed_tabs) {
                    this.session_cleanup.notice = Some(
                        if review.is_some() {
                            "Cannot switch workspace. Live sessions changed. Please try switching again."
                        } else {
                            "A new terminal opened. Review the sessions before leaving."
                        }.into()
                    );
                    cx.notify();
                    return;
                }
                if let Cleanup::Complete(notice) = outcome {
                    if let Some(message) = notice {
                        this.session_cleanup.notice = Some(message);
                    }
                    // A source change can still fail, so its ended terminals stay until it applies.
                    if intent.changes_workspace() {
                        this.clear_dock();
                    }
                    this.leave_for(intent, window, cx);
                }
                cx.notify();
            });
        });
        self.exec.leave = LeaveDialog::Stopping {
            after: AfterStop::Approved(intent),
            reviewed_tabs,
            reviewed_execs,
            _stop: stop.into(),
        };
        cx.notify();
    }

    pub(in crate::inspector) fn resume_navigation(
        &mut self,
        intent: LeaveIntent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A discarded draft is never approval to stop sessions. Rebuild the
        // workspace review or ask about the open sessions from scratch.
        if intent.changes_workspace() {
            self.request_workspace_leave(intent, window, cx);
        } else if matches!(intent, LeaveIntent::EndSessions(_)) {
            self.request_session_end(intent, window, cx);
        } else if let Some(intent) = self.guard_draft_leave(intent, cx) {
            self.leave_for(intent, window, cx);
        }
    }

    pub(in crate::inspector) fn leave_for(
        &mut self,
        intent: LeaveIntent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match intent {
            LeaveIntent::Navigate(proceed) | LeaveIntent::EndSessions(proceed) => {
                proceed(self, window, cx)
            }
            LeaveIntent::Close => self.close_detail_to_table(window, cx),
            LeaveIntent::Page(destination) => self.navigate_page(destination, cx),
            LeaveIntent::Resource(resource, tab) => {
                self.open_resource_on(*resource, tab, window, cx)
            }
            LeaveIntent::Namespace(namespace) => self.select_namespace(namespace, window, cx),
            LeaveIntent::ToggleNamespace { name, checked } => {
                self.apply_namespace_toggle(name, checked, window, cx)
            }
            LeaveIntent::WorkspaceKinds => self.back_to_kinds(window, cx),
            LeaveIntent::IncidentResources(filter) => {
                self.open_incident_resources(filter, window, cx)
            }
            LeaveIntent::Context(context) => self.retarget_workspace(context, window, cx),
            LeaveIntent::Workspace(id) => self.enter_workspace(id, window, cx),
            LeaveIntent::Launcher => self.show_launcher(window, cx),
        }
    }

    pub(in crate::inspector) fn confirms_leave(&self) -> bool {
        matches!(self.exec.leave, LeaveDialog::Confirming(..))
    }

    /// Closes the dialog without leaving, as "Stay" does. Returns whether it was open.
    pub(in crate::inspector) fn stay(&mut self) -> bool {
        let open = self.confirms_leave();
        if open {
            self.exec.leave = LeaveDialog::Closed;
        }
        open
    }

    pub(in crate::inspector) fn exec_leave_dialog(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let shown = self
            .overlay_motion
            .sample(Overlay::ExecLeave, self.confirms_leave())?;
        // "Stop and leave" ends the sessions the dialog lists, so it has
        // nothing left to draw during an exit.
        if shown.exiting() && self.exec.tabs.is_empty() {
            return None;
        }
        let (title, changes_scope) = match &self.exec.leave {
            LeaveDialog::Confirming(_, Some(review)) => (review.title(), review.changes_scope()),
            _ => {
                let count = self
                    .exec
                    .tabs
                    .iter()
                    .filter(|tab| tab.blocks_leave())
                    .count();
                (
                    format!(
                        "Stop {count} exec session{}?",
                        if count == 1 { "" } else { "s" }
                    ),
                    false,
                )
            }
        };
        let description = self.leave_description(changes_scope);
        Some(
            shown
                .surface(
                    div()
                        .absolute()
                        .inset_0()
                        .occlude()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(gpui_kit::black().opacity(0.5))
                        .child(
                            ui::card()
                                // `DialogContent` takes its accessible name from the title.
                                .id("exec-leave-dialog")
                                .test_support()
                                .role(gpui_kit::Role::Dialog)
                                .aria_label(title.clone())
                                .w(px(448.))
                                .p(px(24.))
                                .gap(px(16.))
                                .flex()
                                .flex_col()
                                .child(ui::heading(title, 18., 28.))
                                .child(ui::muted(ui::sm(description)))
                                .children(
                                    self.exec
                                        .tabs
                                        .iter()
                                        .filter(|t| t.blocks_leave())
                                        .map(|t| ui::xs(t.activity())),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .justify_end()
                                        .gap(px(8.))
                                        .child(
                                            button(Variant::Outline, 28., false)
                                                .id("exec-leave-cancel")
                                                .test_support()
                                                .child(ui::xs("Stay"))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.stay();
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            button(Variant::Destructive, 28., false)
                                                .id("exec-leave-confirm")
                                                .test_support()
                                                .child(ui::xs("Stop and leave"))
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.stop_exec_and_leave(window, cx)
                                                })),
                                        ),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }

    /// `StopExecSessionsDialog.svelte`'s description.
    fn leave_description(&self, changes_scope: bool) -> String {
        let mut parts = Vec::new();
        if changes_scope {
            parts.push("Leaving this view stops live sessions outside the new scope.".to_owned());
        }
        let open: Vec<_> = self
            .exec
            .tabs
            .iter()
            .filter(|tab| tab.blocks_leave())
            .map(|tab| tab.target.resource.name.as_str())
            .collect();
        if !open.is_empty() {
            let mut pods: Vec<&str> = Vec::new();
            for pod in &open {
                if !pods.contains(pod) {
                    pods.push(pod);
                }
            }
            parts.push(format!(
                "This stops the terminal{} in {}. Terminal output is not kept.",
                if open.len() == 1 { "" } else { "s" },
                pods.join(", ")
            ));
        }
        if self
            .exec
            .tabs
            .iter()
            .any(|tab| tab.blocks_leave() && tab.attached())
        {
            parts.push("Shells in debug containers keep running in their Pods.".to_owned());
        }
        parts.join(" ")
    }
}
