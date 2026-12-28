//! `ExecTab.svelte`'s start panel, and the session dock's exec tabs, toolbar and
//! `ExecSessionTerminal.svelte`'s `px-2.5 pt-2` #101113 terminal.
use super::super::{
    Inspector,
    controls::{Variant, button},
    detail::{Detail, DetailTab, ResourceDetail},
    dock::{DockTab, dock_button},
    overlay_motion::Overlay,
};
use super::{menu, pod_state::PodState, state::ExecTab};
use crate::targets::TestSupportExt;
use crate::{
    theme::{MONO, Palette, Tokens},
    ui,
};
use gpui_kit::{AnyElement, Context, SharedString, deferred, div, prelude::*, px, relative, rgb};

fn status_dot(status: &str) -> gpui_kit::Div {
    let color = match status {
        "running" => Palette::emerald500(1.),
        "starting" | "connecting" => Palette::amber500(1.),
        "error" => Palette::red500(1.),
        _ => Tokens::muted_foreground().opacity(0.6),
    };
    // `ExecTab.svelte`: size-[7px] rounded-full.
    div().size(px(7.)).flex_none().rounded_full().bg(color)
}

/// The tab's command and container, such as `sh · app`, or `debug · <container>` for a joined shell.
fn tab_title(tab: &ExecTab) -> String {
    format!(
        "{} · {}",
        tab.command.first().map_or("debug", |program| {
            program.rsplit('/').next().unwrap_or_default()
        }),
        if tab.container.is_empty() {
            "default"
        } else {
            &tab.container
        }
    )
}

fn inline_candidate(tab: &ExecTab, detail: &ResourceDetail) -> bool {
    // Debug attachments stay docked so their status and Attach action remain visible.
    if tab.attached() {
        return false;
    }
    let resource = &detail.data.summary;
    let target = &tab.target.resource;
    let uid = super::pod_state::details_uid(&detail.data).or(detail.listed_uid.as_deref());
    target.cluster == resource.cluster
        && target.namespace == resource.namespace
        && target.name == resource.name
        && uid
            .zip(tab.target.uid.as_deref())
            .is_none_or(|(a, b)| a == b)
}

impl Inspector {
    // Leaving Exec keeps a reachable tab without opening the whole dock.
    pub(in crate::inspector) fn sync_inline_exec(&mut self) {
        let active = self.exec.active().map(|tab| tab.key);
        if self.inline_exec() {
            self.dock.inline_key = active;
        } else if let Some(key) = self.dock.inline_key.take()
            && active == Some(key)
            && self.dock.active_logs.is_none()
        {
            self.dock.collapsed = true;
        }
    }

    pub(in crate::inspector) fn inline_exec(&self) -> bool {
        let Detail::Ready(detail) = &self.detail else {
            return false;
        };
        if detail.tab != DetailTab::Exec || self.dock.collapsed || self.dock.active_logs.is_some() {
            return false;
        }
        self.exec
            .active()
            .is_some_and(|tab| inline_candidate(tab, detail))
    }

    pub(in crate::inspector) fn exec_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let Detail::Ready(detail) = &self.detail else {
            return div().into_any_element();
        };
        let mut containers: Vec<String> = super::container_names(&detail.data)
            .map(str::to_owned)
            .collect();
        if containers.is_empty() {
            containers.push(String::new());
        }
        let default = containers.first().cloned().unwrap_or_default();
        let shown = self
            .overlay_motion
            .sample(Overlay::ExecMenu, self.exec.menu);
        let menu = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .when(shown.is_some(), |menu| {
                menu.absolute()
                    .top(px(32.))
                    .right_0()
                    .w(px(256.))
                    .p(px(4.))
                    .bg(Tokens::background())
                    .border_1()
                    .border_color(Tokens::border())
                    .rounded(px(6.))
                    .occlude()
                    .when_some(self.exec_custom_menu(cx), |menu, custom| menu.child(custom))
                    .when(self.exec.custom.is_none(), |menu| {
                        menu.children(containers.iter().flat_map(|container| {
                            ["/bin/sh", "/bin/bash"].map(|shell| {
                                let container = container.clone();
                                button(Variant::Outline, 28., false)
                                    .id(SharedString::from(format!(
                                        "exec-open:{container}:{shell}"
                                    )))
                                    .test_support()
                                    .child(ui::xs(format!(
                                        "Open {shell} in {}",
                                        if container.is_empty() {
                                            "default container"
                                        } else {
                                            &container
                                        }
                                    )))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.start_exec(
                                            container.clone(),
                                            vec![shell.into()],
                                            window,
                                            cx,
                                        )
                                    }))
                            })
                        }))
                        .child(
                            button(Variant::Ghost, 28., false)
                                .id("exec-custom")
                                .test_support()
                                .child(ui::xs("Custom command…"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_exec_custom(window, cx)
                                })),
                        )
                    })
            });
        let menu = match shown {
            // The detail body scrolls, and the menu may be taller than what the dock leaves of it.
            Some(shown) => deferred(shown.surface(menu))
                .with_priority(1)
                .into_any_element(),
            None => menu.into_any_element(),
        };
        let docked = self
            .exec
            .tabs
            .iter()
            .rfind(|tab| inline_candidate(tab, detail))
            .map(|tab| tab.key);
        let inline = self.inline_exec();
        let start = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .gap(px(6.))
            .when(!inline, |row| {
                row.child(
                    button(Variant::Default, 28., false)
                        .id("exec-start")
                        .test_support()
                        .child(ui::xs(format!(
                            "Open /bin/sh in {}",
                            if default.is_empty() {
                                "default container"
                            } else {
                                &default
                            }
                        )))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.start_exec(default.clone(), vec!["/bin/sh".into()], window, cx)
                        })),
                )
            })
            .child(
                div()
                    .relative()
                    .child(
                        button(Variant::Outline, 28., false)
                            .id("exec-other")
                            .test_support()
                            .child(ui::xs(if inline { "New session" } else { "Other" }))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.exec.menu = !this.exec.menu;
                                cx.notify();
                            })),
                    )
                    .child(menu),
            )
            .when(inline, |row| {
                row.child(
                    button(Variant::Outline, 28., false)
                        .id("exec-dock")
                        .test_support()
                        .role(gpui_kit::Role::Button)
                        .aria_label("Dock")
                        .child(ui::xs("Dock"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dock.inline_key = None;
                            this.set_tab(DetailTab::Details, window, cx)
                        })),
                )
                .child(
                    button(Variant::Ghost, 28., false)
                        .id("exec-debug-details")
                        .test_support()
                        .aria_label("Debug containers")
                        .child(ui::xs("Debug containers"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.set_tab(DetailTab::Details, window, cx)
                        })),
                )
            })
            .when(!inline, |row| {
                row.children(docked.map(|key| {
                    button(Variant::Outline, 28., false)
                        .id("exec-show-dock")
                        .test_support()
                        .child(ui::xs("In inspector"))
                        .on_click(cx.listener(move |this, _, _, cx| this.show_dock_tab(key, cx)))
                }))
            });
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .when(inline, |body| body.flex_1().min_h_0())
            .child(start)
            .when(inline, |body| body.children(self.session_dock(None, cx)))
            .when(!inline, |body| {
                body.children(self.debug_containers_section(detail, cx))
            })
            .into_any_element()
    }

    pub(in crate::inspector) fn exec_dock_tabs(&self) -> Vec<DockTab> {
        self.exec
            .tabs
            .iter()
            .map(|tab| {
                let title = tab_title(tab);
                let close = (!self.exec.tab_stop_owned(tab)).then(|| {
                    format!(
                        "{} {} · {title}",
                        if tab.blocks_leave() && tab.attached() {
                            "Detach and close"
                        } else if tab.blocks_leave() {
                            "Stop and close"
                        } else {
                            "Close"
                        },
                        tab.target.resource.name
                    )
                });
                DockTab {
                    key: tab.key,
                    logs: false,
                    focus: tab.focus.clone(),
                    selected: self.exec.active == Some(tab.key) && self.dock.active_logs.is_none(),
                    title,
                    target: tab.target.label(),
                    pod_state: tab.pod_state,
                    status: tab.status_label(),
                    dot: status_dot(tab.status_label()),
                    close,
                }
            })
            .collect()
    }

    pub(in crate::inspector) fn exec_pod_note(&self) -> Option<&'static str> {
        let tab = self.exec.active()?;
        tab.pod_state.and_then(PodState::note).or_else(|| {
            (tab.attached() && tab.session_id().is_some()).then_some(super::attach::DETACH_NOTE)
        })
    }

    pub(in crate::inspector) fn exec_toolbar(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(tab) = self.exec.active() else {
            return Vec::new();
        };
        let key = tab.key;
        let mut controls = vec![
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .mr(px(4.))
                .child(status_dot(tab.status_label()))
                .child(ui::xs(tab.status_label()))
                .into_any_element(),
            dock_button(
                "exec-clear",
                "Clear terminal",
                28.,
                ui::icon("rotate-ccw", 14., Tokens::muted_foreground()),
                false,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(tab) = this.exec.tabs.iter_mut().find(|t| t.key == key) {
                    tab.clear();
                }
                cx.notify();
            }))
            .into_any_element(),
        ];
        if self.exec.tab_stop_owned(tab) {
            return controls;
        }
        if tab.session_id().is_some() {
            controls.push(
                dock_button(
                    "exec-stop",
                    if tab.attached() {
                        "Detach"
                    } else {
                        "Stop session"
                    },
                    28.,
                    ui::icon("square", 14., Tokens::destructive()),
                    false,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    // Stopping keeps the terminal's selection copyable from the keyboard.
                    window.focus(&this.exec.focus, cx);
                    this.stop_exec_tab(key, cx)
                }))
                .into_any_element(),
            );
        } else if !tab.blocks_leave()
            && !matches!(tab.pod_state, Some(PodState::Replaced | PodState::Gone))
        {
            controls.push(
                dock_button(
                    "exec-restart",
                    if tab.attached() {
                        format!(
                            "Attach again to {} of {}",
                            tab.container,
                            tab.target.label()
                        )
                    } else {
                        format!(
                            "Restart {} in {} of {}",
                            tab.command.join(" "),
                            if tab.container.is_empty() {
                                "default container"
                            } else {
                                &tab.container
                            },
                            tab.target.label()
                        )
                    },
                    28.,
                    ui::icon("play", 14., Tokens::muted_foreground()),
                    tab.restarting,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    window.focus(&this.exec.focus, cx);
                    this.restart_exec(key, window, cx);
                }))
                .into_any_element(),
            );
        }
        controls
    }

    pub(in crate::inspector) fn exec_terminal(&self, cx: &mut Context<Self>) -> AnyElement {
        let active = self.exec.active();
        // `ExecSessionTerminal.svelte` wraps its `FriendlyError` in `shrink-0 p-2`.
        let error = active.and_then(|t| t.error.as_ref()).map(|error| {
            div()
                .id("exec-error-scroll")
                .flex_none()
                .max_h(relative(0.6))
                .overflow_y_scroll()
                .p(px(8.))
                .child(self.friendly_failure(
                    "exec-error",
                    error.kind,
                    &error.message,
                    super::super::friendly_error::Context {
                        operation: Some(super::super::friendly_error::Operation::Exec),
                        fallback_title: Some(if active.is_some_and(ExecTab::attached) {
                            "Attach failed"
                        } else {
                            "Exec failed"
                        }),
                        ..Default::default()
                    },
                    None,
                    cx,
                ))
        });
        let entity = cx.entity();
        let focus = self.exec.focus.clone();
        let active_key = self.exec.active;
        let current_size = active.map(|t| t.parser.screen().size());
        let pending_start =
            active.is_some_and(|t| matches!(t.phase, super::state::ExecPhase::Pending(_)));
        let dragging = self.exec.drag.is_some();
        let has_selection = active.is_some_and(|tab| tab.has_selection());
        let menu_owner = entity.clone();
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .children(error)
            .children(self.missing_shell_offer(cx))
            // The menu wraps a plain container: the terminal's test-support wrappers are not
            // styled parent elements, which the context menu needs.
            .child(menu::with_terminal_menu(
                div()
                    .id("exec-terminal-menu")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0(),
                div()
                    .id("exec-terminal")
                    .relative()
                    .test_support()
                    .track_focus(&self.exec.focus)
                    .key_context(super::keys::CONTEXT)
                    .on_action(cx.listener(Self::send_exec_tab))
                    .on_action(cx.listener(Self::send_exec_back_tab))
                    .aria_label(active.map_or_default(|t| t.accessible.clone()))
                    .flex_1()
                    .min_h_0()
                    .bg(rgb(0x101113))
                    .text_color(rgb(0xf4f4f5))
                    .font_family(MONO)
                    .text_size(px(12.))
                    .line_height(px(14.))
                    .px(px(10.))
                    .pt(px(8.))
                    .overflow_hidden()
                    .on_mouse_down(
                        gpui_kit::MouseButton::Left,
                        cx.listener(|this, event, window, cx| this.select_exec(event, window, cx)),
                    )
                    .map(|terminal| super::drag::middle_paste(terminal, cx))
                    .on_mouse_move(
                        cx.listener(|this, event, _, cx| this.report_exec_motion(event, cx)),
                    )
                    .on_mouse_up(
                        gpui_kit::MouseButton::Left,
                        cx.listener(|this, event: &gpui_kit::MouseUpEvent, _, cx| {
                            if !event.modifiers.shift
                                && let Some(target) = this.exec_target(event.position)
                            {
                                this.exec_mouse(target, 0, true, cx);
                            }
                        }),
                    )
                    .on_scroll(cx.listener(|this, event: &gpui_kit::ScrollEvent, _, cx| {
                        let delta =
                            (f32::from(event.delta.pixel_delta(px(14.)).y) / 14.).round() as isize;
                        if !event.modifiers.shift
                            && this.exec.active().is_some_and(|tab| {
                                tab.parser.screen().mouse_protocol_mode()
                                    != vt100::MouseProtocolMode::None
                            })
                            && let Some(target) = this.exec_target(event.position)
                        {
                            for _ in 0..delta.unsigned_abs() {
                                this.exec_mouse(target, if delta > 0 { 64 } else { 65 }, false, cx);
                            }
                            cx.stop_propagation();
                            return;
                        }
                        if let Some(tab) = this
                            .exec
                            .active
                            .and_then(|key| this.exec.tabs.iter_mut().find(|t| t.key == key))
                        {
                            let offset = tab.parser.screen().scrollback().saturating_add_signed(
                                if event.modifiers.alt {
                                    delta * 5
                                } else {
                                    delta
                                },
                            );
                            tab.parser.screen_mut().set_scrollback(offset);
                            tab.refresh_view();
                            cx.notify();
                            cx.stop_propagation();
                        }
                    }))
                    .on_key_down(cx.listener(|this, event, _, cx| this.exec_key(event, cx)))
                    .children(active.into_iter().flat_map(|tab| {
                        let (shape, blink) =
                            super::buffer::cursor_shape(tab.parser.screen().cursor_style());
                        let paint = super::buffer::CursorPaint {
                            shape,
                            focused: self.exec.focused,
                            blink,
                            phase: tab.cursor_visible,
                        };
                        tab.rendered
                            .iter()
                            .map(move |row| super::buffer::row_element(row, paint))
                    }))
                    .child(
                        gpui_kit::canvas(
                            |_, _, _| (),
                            move |bounds, (), window, cx| {
                                if let Some(key) = active_key
                                    && let Some(cols) = super::resize::terminal_columns(
                                        f32::from(bounds.size.width),
                                        window,
                                    )
                                {
                                    // `podExecHelpers.ts` accepts terminal dimensions in 1..=500.
                                    let rows = ((f32::from(bounds.size.height) - 8.) / 14.)
                                        .floor()
                                        .clamp(1., 500.)
                                        as u16;
                                    if pending_start
                                        || current_size.map(|(r, c)| (r.get(), c.get()))
                                            != Some((rows, cols))
                                    {
                                        let owner = entity.clone();
                                        cx.defer(move |cx| {
                                            owner.update(cx, |this, cx| {
                                                this.resize_exec(key, cols, rows, cx)
                                            });
                                        });
                                    }
                                }
                                entity.update(cx, |this, _| this.exec.bounds = Some(bounds));
                                if dragging {
                                    // xterm listens on the document so a drag outside
                                    // the terminal still selects and autoscrolls.
                                    let owner = entity.clone();
                                    window.on_mouse_event(
                                        move |event: &gpui_kit::MouseMoveEvent,
                                              phase,
                                              window,
                                              cx| {
                                            if phase == gpui_kit::DispatchPhase::Capture {
                                                owner.update(cx, |this, cx| {
                                                    this.drag_exec(event, window, cx)
                                                });
                                            }
                                        },
                                    );
                                    let owner = entity.clone();
                                    window.on_mouse_event(
                                        move |event: &gpui_kit::MouseUpEvent, phase, _, cx| {
                                            if phase == gpui_kit::DispatchPhase::Capture
                                                && event.button == gpui_kit::MouseButton::Left
                                            {
                                                owner.update(cx, |this, cx| {
                                                    this.end_exec_drag(event, cx)
                                                });
                                            }
                                        },
                                    );
                                }
                                window.handle_input(
                                    &focus,
                                    gpui_kit::ElementInputHandler::new(bounds, entity.clone()),
                                    cx,
                                );
                            },
                        )
                        .absolute()
                        .inset_0()
                        .size_full(),
                    ),
                menu_owner,
                has_selection,
            ))
            .into_any_element()
    }
}
