//! The dialog that hosts one Plan, for every page and detail that can start one. A run goes on
//! while the dialog is hidden, and a notice leads back to it.

use super::Inspector;
use super::controls::{Variant, button};
use crate::plans::{PlanEvent, PlanSource, PlanView, request_source};
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui;
use gpui_kit::{
    AnyElement, App, AppContext, ClickEvent, Context, Entity, FocusHandle, Focusable, KeyDownEvent,
    MouseButton, Role, SharedString, Subscription, Task, Window, base::FocusTrapElement, div,
    prelude::*, px, relative,
};
use kubecove_lib::models::{PlanKind, PlanRequest, PlanRun, PlanRunState};

const STILL_RUNS: &str = "This Plan has to end before you can review another one.";

#[derive(Default)]
pub(super) struct PlanHost {
    open: Option<OpenPlan>,
    /// The Node drain options of the open detail (`node_drain.rs`).
    pub(super) drain: Option<super::node_drain::DrainForm>,
    /// The visit whose remote session was asked for a run that goes on.
    looked: Option<u64>,
    look: Option<Task<()>>,
}

struct OpenPlan {
    view: Entity<PlanView>,
    shown: bool,
    /// Focus moved into the dialog since it was shown.
    entered: bool,
    /// The visit the Plan was opened in. A review does not outlive it.
    epoch: u64,
    _subscriptions: [Subscription; 2],
}

impl Inspector {
    /// Reviews a Plan in the dialog. Returns `false` when another one still runs, which shows
    /// instead. `subject` is a noun phrase in the middle of a sentence, such as "manifests".
    pub(super) fn open_plan(
        &mut self,
        subject: impl Into<SharedString>,
        request: PlanRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.open_plan_from(subject, request_source(request), window, cx)
    }

    /// `open_plan` for an area with a preview command of its own.
    pub(super) fn open_plan_from(
        &mut self,
        subject: impl Into<SharedString>,
        source: PlanSource,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.plan_active(cx)
            && let Some(open) = &mut self.plans.open
        {
            open.shown = true;
            open.view
                .update(cx, |view, cx| view.set_remark(STILL_RUNS, cx));
            cx.notify();
            return false;
        }
        let (backend, timings) = (self.backend.clone(), self.timings.clone());
        let view = cx.new(|cx| PlanView::new(backend, timings, subject, source, cx));
        self.host_plan(view, true, window, cx);
        true
    }

    /// A Plan starts or runs. Another one waits for it.
    pub(super) fn plan_active(&self, cx: &App) -> bool {
        (self.plans.open.as_ref()).is_some_and(|open| open.view.read(cx).active())
    }

    fn host_plan(
        &mut self,
        view: Entity<PlanView>,
        shown: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let subscriptions = [
            cx.subscribe_in(&view, window, |this, _, event: &PlanEvent, window, cx| {
                this.plan_event(*event, window, cx);
            }),
            // The notice of a hidden run follows it.
            cx.observe(&view, |_, _, cx| cx.notify()),
        ];
        self.plans.open = Some(OpenPlan {
            view,
            shown,
            entered: false,
            epoch: self.recovery_epoch(),
            _subscriptions: subscriptions,
        });
        cx.notify();
    }

    fn plan_event(&mut self, event: PlanEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &mut self.plans.open else {
            return;
        };
        match event {
            PlanEvent::Closed => {
                // The result of a run stays behind the notice until the user dismisses it.
                if open.view.read(cx).run().is_some() {
                    open.shown = false;
                    open.entered = false;
                } else {
                    self.plans.open = None;
                }
                self.recover_focus(window, cx);
            }
            // Sending the same objects again starts with a new choice.
            PlanEvent::Started => {
                match open.view.read(cx).kind() {
                    Some(PlanKind::BulkAction) => self.clear_bulk_selection(cx),
                    Some(PlanKind::GitOpsAdministration) => self.gitops_admin.close_form(),
                    _ => {}
                }
                self.definition_plan_started(cx);
            }
            PlanEvent::Finished => {
                let administration =
                    open.view.read(cx).kind() == Some(PlanKind::GitOpsAdministration);
                let run = open.view.read(cx).run().cloned();
                self.definition_plan_finished(run, cx);
                self.mark_summary_stale();
                self.refresh_stale_summary(cx);
                if administration {
                    self.reread_gitops_admin(cx);
                }
            }
        }
        cx.notify();
    }

    /// Drops a review from another visit and hides its run, which goes on in the backend.
    fn sync_plan_visit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let epoch = self.recovery_epoch();
        if let Some(open) = &mut self.plans.open
            && open.epoch != epoch
        {
            if open.view.read(cx).active() {
                open.epoch = epoch;
                open.shown = false;
                open.entered = false;
            } else {
                self.plans.open = None;
            }
        }
        // A remote session keeps its runs while this app reconnects or restarts. The local
        // backend lives and ends with this process.
        if self.plans.open.is_some()
            || self.plans.looked == Some(epoch)
            || !self.workspace_open()
            || self.settings.integrations.remote.is_none()
        {
            return;
        }
        self.plans.looked = Some(epoch);
        let runs = self
            .timings
            .measure("list_plan_runs", self.backend.plan_runs());
        self.plans.look = Some(cx.spawn_in(window, async move |this, cx| {
            let Ok(runs) = runs.await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.follow_found_run(epoch, runs, window, cx);
            });
        }));
    }

    fn follow_found_run(
        &mut self,
        epoch: u64,
        runs: Vec<PlanRun>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.plans.open.is_some() || self.recovery_epoch() != epoch {
            return;
        }
        let contexts = self.workspace_contexts();
        let run = runs.into_iter().find(|run| {
            matches!(run.state, PlanRunState::Running | PlanRunState::Stopping)
                && contexts.contains(&run.cluster_context)
        });
        if let Some(run) = run {
            let (backend, timings) = (self.backend.clone(), self.timings.clone());
            let view = cx.new(|cx| PlanView::reopen(backend, timings, run, cx));
            self.host_plan(view, false, window, cx);
        }
    }

    /// Where focus belongs while the dialog shows.
    pub(super) fn plan_focus(&self, cx: &App) -> Option<FocusHandle> {
        self.plans
            .open
            .as_ref()
            .filter(|open| open.shown)
            .map(|open| open.view.focus_handle(cx))
    }

    pub(super) fn plan_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.sync_plan_visit(window, cx);
        self.sync_drain_form(window, cx);
        if self.launcher.open {
            return None;
        }
        let open = self.plans.open.as_mut().filter(|open| open.shown)?;
        let view = open.view.clone();
        let focus = view.focus_handle(cx);
        if !std::mem::replace(&mut open.entered, true) {
            super::keyboard_focus::enter(focus.clone(), window, cx);
        }
        let title = view.read(cx).title();
        let dialog = ui::card()
            .id("plan-dialog")
            .test_support()
            .role(Role::Dialog)
            .aria_label(title)
            .w_full()
            .max_w(px(720.))
            .max_h(relative(0.9))
            .p(px(16.))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape"
                    && let Some(open) = &this.plans.open
                {
                    open.view.update(cx, |view, cx| view.close(cx));
                    cx.stop_propagation();
                }
            }))
            .child(view);
        Some(
            div()
                .id("plan-overlay")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .p(px(12.))
                .bg(gpui_kit::black().opacity(0.5))
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(dialog)
                .focus_trap("plan-trap", &focus)
                .into_any_element(),
        )
    }

    /// The hidden run, on every page.
    pub(super) fn plan_notice(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let open = self.plans.open.as_ref().filter(|open| !open.shown)?;
        let view = open.view.read(cx);
        let (tone, state, counts) = view.progress()?;
        let name = view.name();
        let active = view.active();
        let action = |id: &'static str, label: &'static str| {
            button(Variant::Outline, 24., false)
                .id(id)
                .test_support()
                .role(Role::Button)
                .aria_label(label)
                .child(label)
        };
        Some(
            div()
                .id("plan-notice")
                .test_support()
                .role(Role::Status)
                .aria_label("Plan run")
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .px(px(16.))
                .py(px(8.))
                .border_b_1()
                .border_color(Tokens::border())
                .child(
                    ui::medium(ui::xs(name.clone()))
                        .id("plan-notice-name")
                        .test_support()
                        .aria_label(name),
                )
                .child(
                    ui::status_badge(tone, state)
                        .id("plan-notice-state")
                        .test_support()
                        .aria_label(state),
                )
                .child(
                    ui::muted(ui::xs(counts.clone()))
                        .flex_1()
                        .min_w_0()
                        .id("plan-notice-counts")
                        .test_support()
                        .aria_label(counts),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(action("plan-notice-show", "Show run").on_click(cx.listener(
                            |this, _: &ClickEvent, _, cx| {
                                if let Some(open) = &mut this.plans.open {
                                    open.shown = true;
                                    cx.notify();
                                }
                            },
                        )))
                        .when(!active, |row| {
                            row.child(action("plan-notice-dismiss", "Dismiss").on_click(
                                cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.plans.open = None;
                                    cx.notify();
                                }),
                            ))
                        }),
                )
                .into_any_element(),
        )
    }
}
