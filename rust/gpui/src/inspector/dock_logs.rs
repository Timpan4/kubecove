//! Log streams the detail panel handed to the session dock, `LogDockTab` in
//! `dock.svelte.ts`. The dock then owns the running stream and its lines.
use super::{
    Inspector,
    controls::{Variant, button},
    detail::{Detail, DetailTab, ResourceDetail},
    dock::{DockTab, dock_button},
    exec::{PodState, PodTarget, details_uid},
    logs_state::{LogStatus, LogsState},
    logs_tab::logs_panel,
};
use crate::focus_reveal::RevealFocusExt as _;
use crate::targets::TestSupportExt;
use crate::{
    theme::{Palette, Tokens},
    ui,
};
use gpui_kit::{AnyElement, Context, FocusHandle, Task, Window, div, prelude::*, px};
use std::time::Duration;

/// `POD_CHECK_INTERVAL` in `SessionDock.svelte`.
const CHECK_INTERVAL: Duration = Duration::from_secs(10);

pub(super) struct LogTab {
    pub logs: LogsState,
    pub focus: FocusHandle,
    /// Checked for a Pod once its stream ended.
    pub pod_state: Option<PodState>,
    pod_check: Option<Task<()>>,
}

impl LogTab {
    fn title(&self) -> String {
        match &self.logs.container {
            Some(container) => format!("logs · {container}"),
            None => "logs".into(),
        }
    }

    fn target(&self) -> String {
        let resource = &self.logs.resource;
        if self.logs.is_pod() {
            return PodTarget::resource_label(resource);
        }
        format!(
            "{} / {} / {} {}",
            resource.cluster,
            resource.namespace.as_deref().unwrap_or_default(),
            resource.kind,
            resource.name
        )
    }

    fn status(&self) -> &'static str {
        let snapshot = self.logs.view.snapshot();
        match self.logs.status {
            _ if self.logs.paused => "paused",
            _ if self.logs.nothing_selected() => "not reading",
            LogStatus::Connected if snapshot => "reading",
            LogStatus::Stopped if snapshot => "snapshot",
            LogStatus::Connected => "live",
            LogStatus::Idle => "idle",
            LogStatus::Connecting => "connecting",
            LogStatus::Reconnecting => "reconnecting",
            LogStatus::Forbidden => "forbidden",
            LogStatus::Error => "error",
            LogStatus::Stopped => "stopped",
        }
    }
}

fn status_dot(status: &str) -> gpui_kit::Div {
    let color = match status {
        "live" | "reading" => Palette::emerald500(1.),
        "paused" | "connecting" | "reconnecting" => Palette::amber500(1.),
        "error" => Palette::red500(1.),
        _ => Tokens::muted_foreground().opacity(0.6),
    };
    div().size(px(7.)).flex_none().rounded_full().bg(color)
}

impl Inspector {
    fn docked_logs(&self, detail: &ResourceDetail) -> impl Iterator<Item = &LogTab> {
        let target = &detail.data.summary;
        let uid = details_uid(&detail.data).or(detail.listed_uid.as_deref());
        self.dock.logs.iter().filter(move |tab| {
            let resource = &tab.logs.resource;
            resource.cluster == target.cluster
                && resource.kind == target.kind
                && resource.namespace == target.namespace
                && resource.name == target.name
                && (!tab.logs.is_pod() || uid.is_none() || tab.logs.started_uid.as_deref() == uid)
        })
    }

    /// The newest docked stream that answers for the open target: any of its streams, unless
    /// another container's logs, another run's or another period's were asked for.
    pub(super) fn docked_answer(&self, detail: &ResourceDetail) -> Option<&LogTab> {
        self.docked_logs(detail)
            .filter(|tab| detail.log_range.is_none() || tab.logs.view.range == detail.log_range)
            .filter(|tab| {
                detail.log_target.as_ref().is_none_or(|asked| {
                    tab.logs.container.as_ref() == Some(&asked.container)
                        && tab.logs.view.previous == asked.previous
                })
            })
            .last()
    }

    pub(super) fn active_logs(&self) -> Option<&LogTab> {
        let id = self.dock.active_logs?;
        self.dock.logs.iter().find(|tab| tab.logs.id == id)
    }

    /// Moves the panel's running stream into the dock. Its task finds the state by ID, so
    /// the stream does not restart.
    pub(super) fn dock_own_logs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Detail::Ready(detail) = &mut self.detail else {
            return;
        };
        let Some(mut logs) = detail.logs.take() else {
            return;
        };
        logs.tail_menu_open = false;
        logs.sources.menu_open = false;
        let focus = cx.focus_handle().tab_stop(true);
        window.focus(&focus, cx);
        let id = logs.id;
        self.dock.logs.push(LogTab {
            logs,
            focus,
            pod_state: None,
            pod_check: None,
        });
        self.show_docked_logs(id, cx);
    }

    pub(super) fn show_docked_logs(&mut self, id: usize, cx: &mut Context<Self>) {
        self.dock.active_logs = Some(id);
        self.dock.collapsed = false;
        cx.notify();
    }

    pub(super) fn close_docked_logs(
        &mut self,
        id: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.dock.logs.iter().position(|tab| tab.logs.id == id) else {
            return;
        };
        self.dock.logs.remove(index);
        if self.dock.active_logs == Some(id) {
            let next = self.dock.logs.get(index).or_else(|| self.dock.logs.last());
            self.dock.active_logs = next.map(|tab| tab.logs.id);
            if self.dock.active_logs.is_none() {
                self.exec.show_last();
            }
        }
        // The panel reads its own stream again once the dock holds none for the target.
        if matches!(&self.detail, Detail::Ready(detail) if detail.tab == DetailTab::Logs) {
            self.open_logs_after_close(window, cx);
        }
        cx.notify();
    }

    fn open_logs_after_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(&self.detail, Detail::Ready(detail) if detail.logs.is_none()) {
            self.open_logs(window, cx);
        }
    }

    /// Records the Pod check a docked stream made before it started. Returns whether it may.
    pub(super) fn docked_log_checked(&mut self, id: usize, state: PodState) -> bool {
        let Some(tab) = self.dock.logs.iter_mut().find(|tab| tab.logs.id == id) else {
            return false;
        };
        if state == PodState::Current {
            tab.pod_state = None;
            tab.logs.begin_lines();
            return true;
        }
        tab.pod_state = Some(state);
        tab.logs.status = LogStatus::Error;
        tab.logs.message = "Log stream failed".into();
        tab.logs.error = Some("The stream was not started.".into());
        false
    }

    /// Reads the Pods of ended streams: each once, then the visible one again on an interval.
    pub(super) fn sync_ended_logs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let visible = self.dock.active_logs.filter(|_| !self.dock.collapsed);
        for tab in &mut self.dock.logs {
            if !tab.logs.is_pod() || !tab.logs.ended() {
                tab.pod_check = None;
                continue;
            }
            let id = tab.logs.id;
            let delay = match tab.pod_state {
                None => Duration::ZERO,
                Some(PodState::Replaced) => continue,
                Some(_) if visible == Some(id) => CHECK_INTERVAL,
                Some(_) => continue,
            };
            if tab.pod_check.is_some() {
                continue;
            }
            let read = self.backend.clone();
            let (resource, uid) = (tab.logs.resource.clone(), tab.logs.started_uid.clone());
            tab.pod_check = Some(cx.spawn_in(window, async move |this, cx| {
                if !delay.is_zero() {
                    cx.background_executor().timer(delay).await;
                }
                let state = PodState::from_read(uid.as_deref(), read.details(resource).await);
                let _ = this.update(cx, |this, cx| {
                    let Some(tab) = this.dock.logs.iter_mut().find(|tab| tab.logs.id == id) else {
                        return;
                    };
                    tab.pod_check = None;
                    if tab.logs.ended() {
                        tab.pod_state = Some(state);
                    }
                    cx.notify();
                });
            }));
        }
    }

    pub(super) fn log_dock_tabs(&self) -> Vec<DockTab> {
        self.dock
            .logs
            .iter()
            .map(|tab| {
                let title = tab.title();
                let verb = if tab.logs.ended() {
                    "Close"
                } else {
                    "Stop and close"
                };
                DockTab {
                    key: tab.logs.id,
                    logs: true,
                    focus: tab.focus.clone(),
                    selected: self.dock.active_logs == Some(tab.logs.id),
                    close: Some(format!("{verb} {} · {title}", tab.logs.resource.name)),
                    title,
                    target: tab.target(),
                    pod_state: tab.pod_state,
                    status: tab.status(),
                    dot: status_dot(tab.status()),
                }
            })
            .collect()
    }

    pub(super) fn log_toolbar(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(tab) = self.active_logs() else {
            return Vec::new();
        };
        if !tab.logs.ended()
            || tab.logs.view.snapshot()
            || matches!(tab.pod_state, Some(PodState::Replaced | PodState::Gone))
        {
            return Vec::new();
        }
        let id = tab.logs.id;
        vec![
            dock_button(
                "log-reconnect",
                "Reconnect logs",
                28.,
                ui::icon("refresh-cw", 14., Tokens::muted_foreground()),
                false,
            )
            .on_click(cx.listener(move |this, _, window, cx| this.restart_logs(id, window, cx)))
            .into_any_element(),
        ]
    }

    pub(super) fn docked_logs_view(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let tab = self.active_logs()?;
        Some(
            div()
                .id("session-dock-logs")
                .test_support()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p(px(8.))
                .child(logs_panel(
                    &tab.logs,
                    false,
                    &self.persisted.preferences,
                    &self.loading,
                    &self.overlay_motion,
                    cx,
                ))
                .reveal_focus()
                .into_any_element(),
        )
    }

    /// `ResourceLogsPane.svelte`'s panel for a target whose streams are in the dock.
    pub(super) fn docked_logs_notice(
        &self,
        detail: &ResourceDetail,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let docked: Vec<_> = self.docked_logs(detail).map(|tab| tab.logs.id).collect();
        let last = *docked.last()?;
        let shown = self.docked_answer(detail).map_or(last, |tab| tab.logs.id);
        let title = match docked.len() {
            1 => "1 log stream in the dock".to_owned(),
            count => format!("{count} log streams in the dock"),
        };
        Some(
            div()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .min_h(px(288.))
                .gap(px(12.))
                .border_1()
                .border_color(Tokens::border())
                .rounded(px(8.))
                .child(ui::heading(title, 14., 20.))
                .child(
                    ui::muted(ui::xs(
                        "A docked stream keeps running until you close it or leave this workspace.",
                    ))
                    .max_w(px(320.))
                    .text_center(),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .justify_center()
                        .gap(px(6.))
                        .child(
                            button(Variant::Outline, 28., false)
                                .id("logs-show-dock")
                                .test_support()
                                .child(ui::xs("Show in dock"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.show_docked_logs(shown, cx)
                                })),
                        )
                        .child(
                            button(Variant::Outline, 28., false)
                                .id("logs-another")
                                .test_support()
                                .child(ui::xs("Open another stream"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_own_logs(window, cx)
                                })),
                        ),
                )
                .into_any_element(),
        )
    }
}
