//! `StopExecSessionsDialog.svelte` and `openExecSessions.svelte.ts`.
use super::super::{
    Inspector, PageDestination,
    controls::{Variant, button},
    overlay_motion::Overlay,
    request::InFlight,
};
use super::workspace_leave::WorkspaceReview;
use crate::targets::TestSupportExt;
use crate::ui;
use gpui_kit::{AnyElement, Context, Window, div, prelude::*, px};
use kubecove_lib::models::ResourceSummary;

type Navigation = Box<dyn FnOnce(&mut Inspector, &mut Window, &mut Context<Inspector>)>;

pub(in crate::inspector) enum LeaveIntent {
    /// Compound navigation, such as selecting a sidebar branch and its kinds.
    Navigate(Navigation),
    Close,
    Page(PageDestination),
    /// The resource and the tab `open_resource_on` asked for.
    Resource(
        Box<ResourceSummary>,
        Option<super::super::detail::DetailTab>,
    ),
    Namespace(Option<String>),
    WorkspaceKinds,
    IncidentResources(crate::incidents::Filter),
    Context(String),
    Workspace(u64),
    Launcher,
}

pub(super) enum LeaveDialog {
    Closed,
    /// The dialog asks before this navigation stops the open sessions.
    Confirming(LeaveIntent, Option<Box<WorkspaceReview>>),
    Checking {
        _read: InFlight,
    },
    /// "Stop and leave" closed the dialog, as `answerStopPrompt` does, and the stops run.
    /// The intent runs once every session stopped; a failure keeps the user on the Pod,
    /// where the failed terminal shows the error.
    Stopping {
        intent: LeaveIntent,
        _stop: InFlight,
    },
}

impl Inspector {
    /// Returns true when the caller must not leave now: an unsaved YAML draft refuses first,
    /// so exec sessions are never stopped for a navigation the draft then blocks.
    pub(in crate::inspector) fn defer_exec_leave(
        &mut self,
        intent: LeaveIntent,
        cx: &mut Context<Self>,
    ) -> bool {
        self.guard_exec_leave(intent, cx).is_none()
    }

    pub(in crate::inspector) fn guard_exec_leave(
        &mut self,
        intent: LeaveIntent,
        cx: &mut Context<Self>,
    ) -> Option<LeaveIntent> {
        let intent = self.guard_draft_leave(intent, cx)?;
        // A page navigation can supersede an in-flight scope check. Never
        // transfer a workspace approval to a different navigation.
        if matches!(self.exec.leave, LeaveDialog::Checking { .. }) {
            self.exec.leave = LeaveDialog::Closed;
        }
        if let LeaveDialog::Stopping {
            intent: pending, ..
        } = &mut self.exec.leave
        {
            if !matches!(
                pending,
                LeaveIntent::Launcher | LeaveIntent::Workspace(_) | LeaveIntent::Context(_)
            ) {
                *pending = intent;
            }
            return None;
        }
        if self.exec.tabs.iter().any(|tab| tab.blocks_leave()) {
            self.exec.leave = LeaveDialog::Confirming(intent, None);
            cx.notify();
            None
        } else {
            Some(intent)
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
        if !self.can_leave(cx) {
            return;
        }
        if review.is_none() && !self.exec.tabs.iter().any(|tab| tab.blocks_leave()) {
            self.leave_for(intent, window, cx);
            return;
        }
        let scope = self.workspace_leave_scope(&intent);
        let backend = self.backend.clone();
        let stops: Vec<_> = self
            .exec
            .tabs
            .iter_mut()
            .filter_map(|tab| tab.stopping().map(|id| (tab.key, id)))
            .collect();
        let stop = cx.spawn_in(window, async move |this, cx| {
            // Every session gets its stop, as `confirmStoppingExecSessions` stops every tab.
            let mut results = Vec::with_capacity(stops.len());
            for (key, id) in stops {
                let result = backend.stop_exec(id.clone()).await;
                results.push((key, id, result));
            }
            let outcome = if let Some(review) = review.as_ref()
                && results
                    .iter()
                    .all(|(_, _, result)| matches!(result, Ok(true)))
            {
                let current = this
                    .update(cx, |this, cx| {
                        review.covers_open_tabs(this)
                            && this.can_leave(cx)
                            && matches!(&this.exec.leave, LeaveDialog::Stopping { intent, .. }
                            if this.workspace_leave_scope(intent) == scope)
                    })
                    .unwrap_or(false);
                if current {
                    review.finish(backend.as_ref()).await
                } else {
                    Err("The workspace changed during review.".into())
                }
            } else {
                Ok(None)
            };
            let _ = this.update_in(cx, |this, window, cx| {
                let LeaveDialog::Stopping { intent, .. } =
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
                if review.as_ref().is_some_and(|r| !r.covers_open_tabs(this)) {
                    this.session_cleanup.notice = Some(
                        "Cannot switch workspace. Live sessions changed. Please try switching again.".into()
                    );
                    cx.notify();
                    return;
                }
                match outcome {
                    Err(message) => {
                        this.session_cleanup.notice =
                            Some(format!("Cannot switch workspace. {message}"))
                    }
                    Ok(notice)
                        if stopped_all
                            && scope == this.workspace_leave_scope(&intent)
                            && this.can_leave(cx) =>
                    {
                        if let Some(message) = notice {
                            this.session_cleanup.notice = Some(message);
                        }
                        this.exec.clear();
                        this.leave_for(intent, window, cx);
                    }
                    Ok(_) => {}
                }
                cx.notify();
            });
        });
        self.exec.leave = LeaveDialog::Stopping {
            intent,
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
        // workspace review or check the current resource's tabs from scratch.
        match intent {
            LeaveIntent::Launcher | LeaveIntent::Workspace(_) | LeaveIntent::Context(_) => {
                self.request_workspace_leave(intent, window, cx);
            }
            _ => {
                if let Some(intent) = self.guard_exec_leave(intent, cx) {
                    self.leave_for(intent, window, cx);
                }
            }
        }
    }

    pub(super) fn leave_for(
        &mut self,
        intent: LeaveIntent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match intent {
            LeaveIntent::Navigate(navigate) => navigate(self, window, cx),
            LeaveIntent::Close => self.close_detail(cx),
            LeaveIntent::Page(destination) => self.navigate_page(destination, cx),
            LeaveIntent::Resource(resource, tab) => {
                self.open_resource_on(*resource, tab, window, cx)
            }
            LeaveIntent::Namespace(namespace) => self.select_namespace(namespace, window, cx),
            LeaveIntent::WorkspaceKinds => self.back_to_kinds(window, cx),
            LeaveIntent::IncidentResources(filter) => {
                self.open_incident_resources(filter, window, cx)
            }
            LeaveIntent::Context(context) => self.retarget_workspace(context, window, cx),
            LeaveIntent::Workspace(id) => self.enter_workspace(id, window, cx),
            LeaveIntent::Launcher => self.show_launcher(window, cx),
        }
    }

    pub(in crate::inspector) fn exec_leave_dialog(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let shown = self.overlay_motion.sample(
            Overlay::ExecLeave,
            matches!(self.exec.leave, LeaveDialog::Confirming(..)),
        )?;
        // "Stop and leave" ends the sessions the dialog lists, so it has
        // nothing left to draw during an exit.
        if shown.exiting() && self.exec.tabs.is_empty() {
            return None;
        }
        let (title, description) = match &self.exec.leave {
            LeaveDialog::Confirming(_, Some(review)) => (review.title(), review.description()),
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
                    "Leaving this view stops the open exec sessions.",
                )
            }
        };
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
                                .children(self.exec.tabs.iter().filter(|t| t.blocks_leave()).map(
                                    |t| {
                                        ui::xs(format!(
                                            "{} in {}",
                                            t.command.join(" "),
                                            t.container
                                        ))
                                    },
                                ))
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
                                                    this.exec.leave = LeaveDialog::Closed;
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
}
