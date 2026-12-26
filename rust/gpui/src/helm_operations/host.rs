//! Where an operation shows: the install task on its page, every other one in a dialog. A run goes
//! on while its view is hidden, and a notice leads back to it.

use super::model;
use super::release::storage_kind;
use super::task::{HelmTask, OpenRelease, Session, TaskEvent};
use crate::inspector::controls::{Variant, button};
use crate::inspector::helm_page::HelmTarget;
use crate::inspector::{Inspector, Page, PageDestination, keyboard_focus};
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui;
use gpui_kit::{
    AnyElement, App, AppContext, ClickEvent, Context, Entity, FocusHandle, Focusable, KeyDownEvent,
    MouseButton, Role, Subscription, Window, base::FocusTrapElement, div, prelude::*, px, relative,
};
use kubecove_lib::models::{HelmOperationKind, HelmOperationRun};

const STILL_RUNS: &str = "This operation has to end before you can start another one here.";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Place {
    Page,
    Dialog,
}

pub(super) struct Hosted {
    pub(super) view: Entity<HelmTask>,
    pub(super) shown: bool,
    /// Focus moved into the dialog since it was shown.
    entered: bool,
    /// The visit the operation was opened in. A review does not outlive it.
    epoch: u64,
    _subscriptions: [Subscription; 2],
}

impl Hosted {
    fn hide(&mut self) {
        self.shown = false;
        self.entered = false;
    }
}

impl Inspector {
    fn helm_session(&self) -> Session {
        Session {
            backend: self.backend.clone(),
            timings: self.timings.clone(),
            timezone: self.persisted.preferences.timestamp_timezone,
        }
    }

    fn helm_slot(&mut self, place: Place) -> &mut Option<Hosted> {
        match place {
            Place::Page => &mut self.helm_operations.install,
            Place::Dialog => &mut self.helm_operations.dialog,
        }
    }

    fn host_helm(
        &mut self,
        view: Entity<HelmTask>,
        place: Place,
        shown: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let subscriptions = [
            cx.subscribe_in(
                &view,
                window,
                move |this, _, event: &TaskEvent, window, cx| {
                    this.helm_task_event(place, *event, window, cx);
                },
            ),
            // The notice of a hidden run follows it.
            cx.observe(&view, |_, _, cx| cx.notify()),
        ];
        let epoch = self.recovery_epoch();
        *self.helm_slot(place) = Some(Hosted {
            view,
            shown,
            entered: false,
            epoch,
            _subscriptions: subscriptions,
        });
        cx.notify();
    }

    fn helm_task_event(
        &mut self,
        place: Place,
        event: TaskEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            TaskEvent::Closed => {
                let slot = self.helm_slot(place);
                if let Some(open) = slot {
                    if open.view.read(cx).active() {
                        open.hide();
                    } else {
                        *slot = None;
                    }
                }
                if place == Place::Page {
                    self.close_helm_install(cx);
                }
                self.recover_focus(window, cx);
            }
            TaskEvent::Another => {
                *self.helm_slot(place) = None;
                self.recover_focus(window, cx);
            }
            TaskEvent::OpenRelease => {
                let slot = self.helm_slot(place);
                let run = slot.as_ref().and_then(|open| open.view.read(cx).run());
                let Some(target) = run.map(|run| run.target.clone()) else {
                    return;
                };
                *slot = None;
                let target = HelmTarget {
                    context: target.cluster_context,
                    name: target.name,
                    namespace: Some(target.namespace),
                };
                self.navigate_page(PageDestination::HelmRelease(target), cx);
            }
            TaskEvent::Turned => {
                if place == Place::Page {
                    self.page_scroll.set_offset(Default::default());
                }
            }
            TaskEvent::Finished => self.helm_run_finished(cx),
        }
        cx.notify();
    }

    /// The releases and the open one may have changed, so nothing read before counts.
    fn helm_run_finished(&mut self, cx: &mut Context<Self>) {
        self.helm_operations.release.expire();
        self.helm_page.details = Default::default();
        if self.page == Page::Helm {
            self.load_helm(cx);
        } else {
            self.invalidate_page_read(Page::Helm);
        }
    }

    /// Opens an operation of the selected release. While another one still runs, that one shows.
    pub(super) fn open_helm_operation(
        &mut self,
        kind: HelmOperationKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(open) = &mut self.helm_operations.dialog
            && open.view.read(cx).active()
        {
            open.shown = true;
            open.view.update(cx, |view, cx| {
                view.remark = Some(STILL_RUNS);
                cx.notify();
            });
            cx.notify();
            return;
        }
        let page = &self.helm_page;
        let release = page.selected.and_then(|index| page.releases().get(index));
        let (Some(release), Some(state)) = (release, self.helm_operations.release.state()) else {
            return;
        };
        let context = release.cluster.clone();
        let release = OpenRelease {
            namespace: release.namespace.clone(),
            name: release.name.clone(),
            storage_kind: storage_kind(release),
            state: state.clone(),
        };
        let session = self.helm_session();
        let view = cx.new(|cx| HelmTask::new(session, kind, context, Some(release), window, cx));
        self.host_helm(view, Place::Dialog, true, window, cx);
    }

    /// The task of the install page. A run stays, also when the page now shows another context.
    pub(super) fn helm_install_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<HelmTask>> {
        let context = self.helm_operations.context.clone();
        let fits = self.helm_operations.install.as_ref().is_some_and(|open| {
            let view = open.view.read(cx);
            view.context == context || view.active() || view.run().is_some()
        });
        if !fits {
            if context.is_empty() {
                return None;
            }
            let session = self.helm_session();
            let kind = HelmOperationKind::Install;
            let view = cx.new(|cx| HelmTask::new(session, kind, context, None, window, cx));
            self.host_helm(view, Place::Page, true, window, cx);
        }
        let open = self.helm_operations.install.as_mut()?;
        open.shown = true;
        Some(open.view.clone())
    }

    /// Drops a form or review that no longer shows or is from another visit. A run goes on hidden.
    fn sync_helm_tasks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let epoch = self.recovery_epoch();
        let on_page = self.page == Page::Helm && self.helm_operations.installing;
        for place in [Place::Page, Place::Dialog] {
            let slot = self.helm_slot(place);
            let Some(open) = slot else { continue };
            let left = place == Place::Page && open.shown && !on_page;
            if open.epoch == epoch && !left {
                continue;
            }
            if open.view.read(cx).active() {
                open.epoch = epoch;
                open.hide();
            } else {
                *slot = None;
            }
        }
        // A remote session keeps its runs while this app reconnects or restarts. The local backend
        // lives and ends with this process.
        let own = &self.helm_operations;
        if own.looked == Some(epoch)
            || own.dialog.is_some()
            || own.install.is_some()
            || !self.workspace_open()
            || self.settings.integrations.remote.is_none()
        {
            return;
        }
        self.helm_operations.looked = Some(epoch);
        let runs = self.timings.measure(
            "list_helm_operation_runs",
            self.backend.helm_operation_runs(),
        );
        self.helm_operations.look = Some(cx.spawn_in(window, async move |this, cx| {
            let Ok(runs) = runs.await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.follow_found_helm_run(epoch, runs, window, cx);
            });
        }));
    }

    fn follow_found_helm_run(
        &mut self,
        epoch: u64,
        runs: Vec<HelmOperationRun>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.helm_operations.dialog.is_some()
            || self.helm_operations.install.is_some()
            || self.recovery_epoch() != epoch
        {
            return;
        }
        let contexts = self.workspace_contexts();
        let run = runs
            .into_iter()
            .find(|run| model::is_active(run) && contexts.contains(&run.target.cluster_context));
        if let Some(run) = run {
            let session = self.helm_session();
            let view = cx.new(|cx| HelmTask::reopen(session, run, window, cx));
            self.host_helm(view, Place::Dialog, false, window, cx);
        }
    }

    /// Where focus belongs while the dialog shows.
    pub(in crate::inspector) fn helm_dialog_focus(&self, cx: &App) -> Option<FocusHandle> {
        self.helm_operations
            .dialog
            .as_ref()
            .filter(|open| open.shown)
            .map(|open| open.view.focus_handle(cx))
    }

    pub(in crate::inspector) fn helm_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.sync_helm_tasks(window, cx);
        if self.launcher.open {
            return None;
        }
        let open = (self.helm_operations.dialog.as_mut()).filter(|open| open.shown)?;
        let view = open.view.clone();
        let focus = view.focus_handle(cx);
        if !std::mem::replace(&mut open.entered, true) {
            keyboard_focus::enter(focus.clone(), window, cx);
        }
        let title = view.read(cx).title();
        let dialog = ui::card()
            .id("helm-dialog")
            .test_support()
            .role(Role::Dialog)
            .aria_label(title)
            .w_full()
            .max_w(px(760.))
            .max_h(relative(0.9))
            .p(px(16.))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape"
                    && let Some(open) = &this.helm_operations.dialog
                {
                    let view = open.view.clone();
                    view.update(cx, |view, cx| view.escape(window, cx));
                    cx.stop_propagation();
                }
            }))
            .child(view);
        Some(
            div()
                .id("helm-overlay")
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
                .focus_trap("helm-trap", &focus)
                .into_any_element(),
        )
    }

    /// The hidden runs, on every page.
    pub(in crate::inspector) fn helm_run_notices(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let own = &self.helm_operations;
        [(Place::Page, &own.install), (Place::Dialog, &own.dialog)]
            .into_iter()
            .filter_map(|(place, slot)| {
                let open = slot.as_ref().filter(|open| !open.shown)?;
                let view = open.view.read(cx);
                let (name, tone, state) = view.progress()?;
                let active = view.active();
                Some(Self::helm_run_notice(
                    place,
                    name,
                    (tone, state),
                    active,
                    cx,
                ))
            })
            .collect()
    }

    fn helm_run_notice(
        place: Place,
        name: String,
        (tone, state): (ui::Tone, &'static str),
        active: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let action = |id: &'static str, label: &'static str, name: &str| {
            button(Variant::Outline, 24., false)
                .id(id)
                .test_support()
                .role(Role::Button)
                .aria_label(label)
                .aria_description(name.to_owned())
                .child(label)
        };
        div()
            .id(match place {
                Place::Page => "helm-install-notice",
                Place::Dialog => "helm-notice",
            })
            .test_support()
            .role(Role::Status)
            .aria_label(format!("{name}: {state}"))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .px(px(16.))
            .py(px(8.))
            .border_b_1()
            .border_color(Tokens::border())
            .child(ui::medium(ui::xs(name.clone())).flex_1().min_w_0())
            .child(ui::status_badge(tone, state).flex_none())
            .child(
                action("helm-notice-show", "Show run", &name).on_click(cx.listener(
                    move |this, _: &ClickEvent, _, cx| match place {
                        Place::Page => this.open_helm_install(cx),
                        Place::Dialog => {
                            if let Some(open) = &mut this.helm_operations.dialog {
                                open.shown = true;
                                cx.notify();
                            }
                        }
                    },
                )),
            )
            .when(!active, |row| {
                row.child(
                    action("helm-notice-dismiss", "Dismiss", &name).on_click(cx.listener(
                        move |this, _: &ClickEvent, _, cx| {
                            *this.helm_slot(place) = None;
                            cx.notify();
                        },
                    )),
                )
            })
            .into_any_element()
    }
}
