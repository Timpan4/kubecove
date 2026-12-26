//! `ActiveLiveSessionsButton.svelte`: the header's live-session count opens a
//! popover with controls for current sessions and a read-only list of retained ones.

use super::{Inspector, Page, overlay_motion::Overlay, surface};
use crate::backend::LiveSessions;
use crate::focus_reveal::RevealFocusExt as _;
use crate::live_sessions::{
    exec_activity, exec_control_name, exec_status, forward_control_name, forward_status,
    forward_title, local_url,
};
use crate::targets::ObservedElement;
use crate::targets::TestSupportExt;
use crate::theme::{MONO, Tokens};
use crate::ui::{self, Tone};
use gpui_kit::{
    AnyElement, ClipboardItem, Context, Div, SharedString, Stateful, deferred, div, prelude::*, px,
};
use kubecove_lib::models::{
    PodExecSessionStatus, PodExecSessionSummary, PortForwardSessionSummary,
};

/// `Button size="sm"` row control with its test id and accessible name, which
/// says which session it acts on.
fn row_button(id: String, icon: &str, label: &str, name: String) -> ObservedElement<Stateful<Div>> {
    surface::small_button(Some(icon), label.to_owned())
        .id(SharedString::from(id))
        .test_support()
        .aria_label(name)
}

impl Inspector {
    /// The header's count button, with its popover anchored beneath it while open.
    pub(super) fn live_session_control(&self, count: usize, cx: &mut Context<Self>) -> Div {
        let open = self.sessions.popover;
        let partial = self.sessions.load.data().is_some_and(LiveSessions::partial);
        let qualifier = if partial { ", partial" } else { "" };
        let trigger = div()
            .id("live-sessions")
            .test_support()
            .aria_label(format!("Open live sessions ({count} active{qualifier})"))
            .flex()
            .items_center()
            .gap(px(4.))
            .h(px(32.))
            .pl(px(6.))
            .pr(px(8.))
            .mr(px(4.))
            .rounded(px(6.))
            .cursor_pointer()
            .hover(|button| button.bg(Tokens::muted()))
            .child(ui::icon("cable", 12., Tokens::muted_foreground()))
            .child(ui::muted(ui::medium(ui::text(
                if partial {
                    format!("{count}+")
                } else {
                    count.to_string()
                },
                12.,
                19.5,
            ))))
            .on_mouse_down(
                gpui_kit::MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.sessions.popover = !open;
                    cx.notify();
                }),
            )
            // The press above opens it for the pointer. Enter and Space arrive as a click.
            .on_click(
                cx.listener(move |this, event: &gpui_kit::ClickEvent, _, cx| {
                    if event.is_keyboard() {
                        this.sessions.popover = !open;
                        cx.notify();
                    }
                }),
            );
        let mut wrapper = div().relative().child(trigger);
        if let Some(shown) = self
            .overlay_motion
            .sample(Overlay::LiveSessions, self.sessions.popover)
        {
            wrapper = wrapper
                .child(deferred(shown.surface(self.live_session_panel(cx))).with_priority(1));
        }
        wrapper
    }

    fn live_session_panel(&self, cx: &mut Context<Self>) -> ObservedElement<Stateful<Div>> {
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut heading = "Current workspace".to_owned();
        if let Some(sessions) = self.sessions.load.data() {
            let contexts = self.workspace_contexts();
            let (forwards, execs) = sessions.for_contexts(&contexts);
            let current = forwards.len() + execs.len();
            let qualifier = if sessions.partial() { ", partial" } else { "" };
            heading = format!("Current workspace ({current}{qualifier})");
            for (title, error) in [
                ("Port forwards unavailable", &sessions.forward_error),
                ("Exec sessions unavailable", &sessions.exec_error),
            ] {
                if let Some((kind, message)) = error {
                    rows.push(self.partial_read_failure(
                        title,
                        &kubecove_lib::models::AppError::new(message.clone(), *kind),
                        super::friendly_error::Operation::Surface,
                        cx,
                    ));
                }
            }
            for session in execs {
                rows.push(
                    self.exec_control_row(session, sessions.show_source_labels, cx)
                        .into_any_element(),
                );
            }
            for session in forwards {
                rows.push(
                    self.forward_control_row(session, sessions.show_source_labels, cx)
                        .into_any_element(),
                );
            }
            if let Some(retained) = self.retained_sessions(sessions, &contexts) {
                rows.push(retained.into_any_element());
            }
        }
        div()
            .id("live-session-popover")
            .test_support()
            .aria_label("Live sessions")
            .occlude()
            .absolute()
            .top(px(36.))
            .right_0()
            .w(px(384.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(16.))
            .rounded(px(6.))
            .border_1()
            .border_color(Tokens::border())
            .bg(Tokens::card())
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.sessions.popover = false;
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(ui::semibold(ui::sm("Live sessions")).truncate())
                            .child(
                                ui::muted(ui::xs(heading.clone()))
                                    .id("live-session-count")
                                    .test_support()
                                    .aria_label(heading),
                            ),
                    )
                    .child(
                        surface::small_button(Some("cable"), "Manage")
                            .id("live-sessions-manage")
                            .test_support()
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.sessions.popover = false;
                                this.open_page(Page::PortForwards, cx)
                            })),
                    ),
            )
            .when_some(
                self.sessions.action.failure().map(str::to_owned),
                |panel, error| {
                    panel.child(
                        ui::xs(error)
                            .text_color(Tokens::destructive())
                            .id("live-session-popover-error")
                            .test_support(),
                    )
                },
            )
            .child(div().h(px(1.)).w_full().bg(Tokens::border()))
            .child(
                div()
                    .id("live-session-list")
                    .test_support()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .max_h(px(320.))
                    .overflow_y_scroll()
                    .children(rows)
                    .reveal_focus(),
            )
    }

    pub(super) fn retained_sessions(
        &self,
        sessions: &LiveSessions,
        contexts: &[String],
    ) -> Option<Div> {
        if !self
            .persisted
            .preferences
            .keep_live_sessions_on_workspace_switch
        {
            return None;
        }
        let (forwards, execs) =
            sessions.for_source(|cluster| !contexts.iter().any(|c| c == cluster));
        let count = forwards.len() + execs.len();
        if count == 0 {
            return None;
        }
        let qualifier = if sessions.partial() { ", partial" } else { "" };
        let heading = format!("Other contexts ({count}{qualifier})");
        let mut list = div()
            .id("retained-sessions")
            .test_support()
            .aria_label(heading.clone())
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap(px(8.))
            .p(px(12.))
            .rounded(px(6.))
            .border_1()
            .border_color(Tokens::border())
            .child(ui::semibold(ui::xs(heading)))
            .child(ui::muted(ui::xs(
                "Switch to the listed context to manage these sessions.",
            )));
        let row = |id: &str, title: String, mut detail: String, source: Option<&String>| {
            if let Some(label) = source.filter(|_| sessions.show_source_labels) {
                detail.push_str(" · ");
                detail.push_str(label);
            }
            div()
                .id(SharedString::from(format!("retained:{id}")))
                .test_support()
                .aria_label(title.clone())
                .border_t_1()
                .border_color(Tokens::border())
                .pt(px(8.))
                .child(ui::medium(ui::xs(title)))
                .child(ui::muted(ui::xs(detail)))
        };
        for s in execs {
            list = list.child(row(
                &s.id,
                format!(
                    "{} · {}/Pod/{} · Exec",
                    s.cluster_context, s.namespace, s.pod_name
                ),
                exec_status(s.status).to_owned(),
                s.kubeconfig_source_label.as_ref(),
            ));
        }
        for s in forwards {
            list = list.child(row(
                &s.id,
                format!(
                    "{} · {}/{}",
                    s.cluster_context,
                    s.namespace,
                    forward_title(s)
                ),
                format!("{} · {}", local_url(s), forward_status(s.status).0),
                s.kubeconfig_source_label.as_ref(),
            ));
        }
        Some(div().child(list))
    }

    fn exec_control_row(
        &self,
        session: &PodExecSessionSummary,
        show_source: bool,
        cx: &mut Context<Self>,
    ) -> ObservedElement<Stateful<Div>> {
        let mut label = format!("{}/Pod/{}", session.namespace, session.pod_name);
        if session.attach {
            let container = session.container.as_deref().unwrap_or_default();
            label = format!("{label} · debug · {container}");
        }
        let context = format!("Context: {}", session.cluster_context);
        let showable = self.exec.has_session(&session.id);
        let session_id = session.id.clone();
        let stop_id = session.id.clone();
        let source_label = session
            .kubeconfig_source_label
            .as_ref()
            .filter(|_| show_source)
            .cloned();
        let status = exec_status(session.status);
        let mut controls = div().flex().flex_wrap().justify_end().gap(px(8.));
        if showable {
            controls = controls.child(
                row_button(
                    format!("live-session:{}:show", session.id),
                    "cable",
                    "Show",
                    exec_control_name("Show", session),
                )
                .on_click(
                    cx.listener(move |this, _, _, cx| this.show_exec_session(&session_id, cx)),
                ),
            );
        }
        if !self.exec.session_stop_owned(&stop_id) {
            controls = controls.child(
                row_button(
                    format!("live-session:{}:stop", session.id),
                    "square",
                    "Stop",
                    exec_control_name("Stop", session),
                )
                .on_click(
                    cx.listener(move |this, _, _, cx| this.stop_exec_id(stop_id.clone(), cx)),
                ),
            );
        }
        let badge = if matches!(session.status, PodExecSessionStatus::Error) {
            ui::status_badge(Tone::Error, status)
        } else {
            ui::outline_badge(status)
        };
        row_frame(&session.id, &label)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(ui::medium(ui::xs(label.clone())))
                            .child(
                                ui::muted(ui::xs(exec_activity(session)))
                                    .font_family(MONO)
                                    .truncate(),
                            )
                            .child(ui::muted(ui::xs(context)))
                            .when_some(source_label, |text, source| {
                                text.child(ui::muted(ui::xs(source)).truncate())
                            }),
                    )
                    .child(status_badge(badge, &session.id, status)),
            )
            .when_some(session.last_error.clone(), |row, error| {
                row.child(
                    ui::xs(format!("Exec session failed: {error}"))
                        .text_color(Tokens::destructive()),
                )
            })
            .child(controls)
    }

    fn forward_control_row(
        &self,
        session: &PortForwardSessionSummary,
        show_source: bool,
        cx: &mut Context<Self>,
    ) -> ObservedElement<Stateful<Div>> {
        let label = format!("{}/{}", session.namespace, forward_title(session));
        let context = format!("Context: {}", session.cluster_context);
        let (status, destructive) = forward_status(session.status);
        let url = local_url(session);
        let source_label = session
            .kubeconfig_source_label
            .as_ref()
            .filter(|_| show_source)
            .cloned();
        let description = format!("{url} {status}");
        let (reconnect, stop_id, copy_url) = (session.clone(), session.id.clone(), url.clone());
        let badge = if destructive {
            ui::status_badge(Tone::Error, status)
        } else {
            ui::outline_badge(status)
        };
        row_frame(&session.id, &label)
            .aria_description(description)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(ui::medium(ui::xs(label.clone())))
                            .child(ui::muted(ui::xs(url)).font_family(MONO).truncate())
                            .child(ui::muted(ui::xs(format!(
                                "Resolved {}:{}",
                                session.resolved_pod_name, session.resolved_pod_port
                            ))))
                            .child(ui::muted(ui::xs(context)))
                            .when_some(source_label, |text, source| {
                                text.child(ui::muted(ui::xs(source)).truncate())
                            }),
                    )
                    .child(status_badge(badge, &session.id, status)),
            )
            .when_some(session.last_error.clone(), |row, error| {
                row.child(
                    ui::xs(format!("Port-forward failed: {error}"))
                        .text_color(Tokens::destructive()),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        row_button(
                            format!("live-session:{}:reconnect", session.id),
                            "rotate-ccw",
                            "Reconnect",
                            forward_control_name("Reconnect", session),
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.reconnect_forward(reconnect.clone(), window, cx)
                            },
                        )),
                    )
                    .child(
                        row_button(
                            format!("live-session:{}:copy", session.id),
                            "copy",
                            "Copy",
                            forward_control_name("Copy", session),
                        )
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy_url.clone()))
                        })),
                    )
                    .child(
                        row_button(
                            format!("live-session:{}:stop", session.id),
                            "square",
                            "Stop",
                            forward_control_name("Stop", session),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.stop_forward_id(stop_id.clone(), cx)
                        })),
                    ),
            )
    }

    /// `showOpenExecSession`: brings this session's dock tab into view.
    fn show_exec_session(&mut self, session_id: &str, cx: &mut Context<Self>) {
        if !self.exec.show_session(session_id) {
            return;
        }
        self.dock.active_logs = None;
        self.dock.collapsed = false;
        self.sessions.popover = false;
        cx.notify();
    }
}

/// The row's status badge, keyed by session id and named by the status text.
fn status_badge(badge: Div, session_id: &str, status: &str) -> ObservedElement<Stateful<Div>> {
    badge
        .id(SharedString::from(format!(
            "live-session-status:{session_id}"
        )))
        .test_support()
        .aria_label(status.to_owned())
}

/// `rounded-md border bg-background p-2` row shell. The id comes from the
/// session id, because two sessions can share a target label: forwards of one
/// target on different local ports or contexts, or two exec tabs for one Pod.
fn row_frame(session_id: &str, label: &str) -> ObservedElement<Stateful<Div>> {
    div()
        .id(SharedString::from(format!("live-session-row:{session_id}")))
        .test_support()
        .aria_label(label.to_owned())
        .flex()
        .flex_col()
        .gap(px(8.))
        .p(px(8.))
        .rounded(px(6.))
        .border_1()
        .border_color(Tokens::border())
        .bg(Tokens::background())
}
