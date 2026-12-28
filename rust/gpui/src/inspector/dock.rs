//! `SessionDock.svelte`: the open workspace's sessions below the page. The dock outlives
//! the detail and page that started a session. Nothing here is persisted.
use super::{
    Inspector,
    controls::{Variant, button_frame},
    dock_logs::LogTab,
    exec::PodState,
};
use crate::targets::TestSupportExt;
use crate::{theme::Tokens, ui};
use gpui_kit::{
    AnyElement, App, Bounds, Context, Div, FocusHandle, Focusable, Global, KeyBinding,
    KeyDownEvent, MouseButton, MouseMoveEvent, MouseUpEvent, Pixels, ScrollHandle, SharedString,
    Window, actions, div, prelude::*, px,
};
use std::{cell::Cell, rc::Rc};

// `dockSize.ts`: percent of the window height.
const DEFAULT_SIZE: f32 = 40.;
const MIN_SIZE: f32 = 20.;
const MAX_SIZE: f32 = 70.;
const RESIZE_STEP: f32 = 2.;
/// `max(10rem, …vh)`.
const MIN_HEIGHT: f32 = 160.;
/// Pods of one workload differ only in the end of their name.
const POD_TAIL: usize = 6;

const CONTEXT: &str = "SessionDock";
actions!(session_dock, [SwitchFocus]);
struct Bound;
impl Global for Bound {}

/// The selected tab, its place among all tabs and the strip's width when it was last revealed.
type Revealed = Rc<Cell<Option<(bool, usize, usize, usize, Pixels)>>>;

pub(super) struct DockState {
    pub(super) collapsed: bool,
    pub(super) inline_key: Option<usize>,
    size: f32,
    dragging: bool,
    resize: FocusHandle,
    bounds: Option<Bounds<Pixels>>,
    tab_scroll: ScrollHandle,
    revealed: Revealed,
    /// Shown after the exec tabs.
    pub(super) logs: Vec<LogTab>,
    /// The visible log tab. Without one, the active exec tab shows.
    pub(super) active_logs: Option<usize>,
    next_log: usize,
}

impl DockState {
    pub(super) fn new(cx: &mut App) -> Self {
        if !cx.has_global::<Bound>() {
            cx.bind_keys([KeyBinding::new("ctrl-f6", SwitchFocus, Some(CONTEXT))]);
            cx.set_global(Bound);
        }
        Self {
            collapsed: false,
            inline_key: None,
            size: DEFAULT_SIZE,
            dragging: false,
            resize: cx.focus_handle().tab_stop(true),
            bounds: None,
            tab_scroll: ScrollHandle::new(),
            revealed: Revealed::default(),
            logs: Vec::new(),
            active_logs: None,
            next_log: 0,
        }
    }

    pub(super) fn next_log_id(&mut self) -> usize {
        self.next_log += 1;
        self.next_log
    }

    fn resize_key(&mut self, key: &str) -> bool {
        let size = match key {
            "up" => self.size + RESIZE_STEP,
            "down" => self.size - RESIZE_STEP,
            "home" => MIN_SIZE,
            "end" => MAX_SIZE,
            _ => return false,
        };
        self.size = size.clamp(MIN_SIZE, MAX_SIZE);
        true
    }
}

/// One tab in the strip: what it runs, its exact target and whether that still exists.
pub(super) struct DockTab {
    pub key: usize,
    /// A log stream, whose key is its ID, or else an exec session.
    pub logs: bool,
    pub focus: FocusHandle,
    pub selected: bool,
    /// Such as `sh · app`.
    pub title: String,
    pub target: String,
    pub pod_state: Option<PodState>,
    pub status: &'static str,
    pub dot: Div,
    /// The close button's name, or `None` while another action owns the stop.
    pub close: Option<String>,
}

/// An icon button of the dock's toolbar, reachable by keyboard.
pub(super) fn dock_button(
    id: impl Into<gpui_kit::ElementId>,
    label: impl Into<SharedString>,
    size: f32,
    icon: impl IntoElement,
    disabled: bool,
) -> super::settings_page::Observed {
    button_frame(Variant::Ghost, size, disabled)
        .w(px(size))
        .px_0()
        .when(!disabled, |button| button.child(Variant::Ghost.fill(8.)))
        .child(icon)
        .id(id)
        .tab_index(0)
        .focus_visible(|style| style.border_color(Tokens::ring()))
        .test_support()
        .aria_label(label)
}

impl Inspector {
    pub(super) fn show_dock_tab(&mut self, key: usize, cx: &mut Context<Self>) {
        self.exec.show(key);
        self.dock.active_logs = None;
        self.dock.collapsed = false;
        cx.notify();
    }

    /// The shell receives Tab, so the terminal needs another key that leaves it.
    fn switch_dock_focus(&mut self, _: &SwitchFocus, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.active_dock_focus() else {
            return;
        };
        if self.dock.collapsed || tab.is_focused(window) {
            self.dock.collapsed = false;
            match self.active_logs().map(|tab| tab.logs.filter.clone()) {
                Some(filter) => filter.update(cx, |input, cx| input.focus(window, cx)),
                None => self.exec.focus_terminal(window, cx),
            }
        } else {
            window.focus(&tab, cx);
        }
        cx.notify();
    }

    fn active_dock_focus(&self) -> Option<FocusHandle> {
        self.active_logs()
            .map(|tab| tab.focus.clone())
            .or_else(|| self.exec.active_focus())
    }

    /// Ends every docked stream and session with the scope they belong to.
    pub(super) fn clear_dock(&mut self) {
        self.exec.clear();
        self.dock.inline_key = None;
        self.dock.logs.clear();
        self.dock.active_logs = None;
    }

    fn toggle_dock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dock.collapsed = !self.dock.collapsed;
        // Collapsing removes the terminal and the log filter. Keep their focus in the dock.
        let focused = self.exec.terminal_focused(window)
            || self
                .active_logs()
                .is_some_and(|tab| tab.logs.filter.read(cx).focus_handle(cx).is_focused(window));
        if self.dock.collapsed
            && focused
            && let Some(tab) = self.active_dock_focus()
        {
            window.focus(&tab, cx);
        }
        cx.notify();
    }

    fn drag_dock(&mut self, event: &MouseMoveEvent, window: &Window, cx: &mut Context<Self>) {
        let Some(bounds) = self.dock.bounds.filter(|_| self.dock.dragging) else {
            return;
        };
        if !event.dragging() {
            self.dock.dragging = false;
            return;
        }
        let height = window.viewport_size().height;
        self.dock.size =
            ((bounds.bottom() - event.position.y) / height * 100.).clamp(MIN_SIZE, MAX_SIZE);
        cx.notify();
    }

    pub(super) fn session_dock(
        &self,
        window: Option<&Window>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let mut tabs = self.exec_dock_tabs();
        tabs.extend(self.log_dock_tabs());
        if tabs.is_empty() {
            return None;
        }
        let reveal = self.reveal_selected_tab(&tabs);
        let collapsed = self.dock.collapsed;
        let logs = self.active_logs();
        let note = match logs {
            Some(tab) => tab.pod_state.and_then(PodState::note),
            None => self.exec_pod_note(),
        }
        .filter(|_| !collapsed);
        let toolbar = match logs {
            _ if collapsed => Vec::new(),
            Some(_) => self.log_toolbar(cx),
            None => self.exec_toolbar(cx),
        };
        let height = window.map(|window| {
            (f32::from(window.viewport_size().height) * self.dock.size / 100.).max(MIN_HEIGHT)
        });
        let label = if collapsed {
            "Expand session dock"
        } else {
            "Collapse session dock"
        };
        let toggle = if collapsed {
            "chevron-up"
        } else {
            "chevron-down"
        };
        Some(
            div()
                .id("session-dock")
                .test_support()
                .role(gpui_kit::Role::Region)
                .aria_label("Session dock")
                .key_context(CONTEXT)
                .on_action(cx.listener(Self::switch_dock_focus))
                .relative()
                .flex()
                .flex_none()
                .flex_col()
                .overflow_hidden()
                .border_t_1()
                .border_color(Tokens::border())
                .bg(Tokens::card())
                .when(window.is_none(), |dock| dock.flex_1().min_h(px(192.)))
                .when_some(height.filter(|_| !collapsed), |dock, height| {
                    dock.h(px(height))
                        .child(self.dock_bounds(cx))
                        .child(self.dock_splitter(cx))
                })
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .h(px(44.))
                        .gap(px(4.))
                        .pl(px(4.))
                        .pr(px(6.))
                        .border_b_1()
                        .border_color(Tokens::border())
                        .child(
                            div()
                                .relative()
                                .flex()
                                .flex_1()
                                .min_w_0()
                                .children(reveal)
                                .child(
                                    div()
                                        .id("session-dock-tabs")
                                        .test_support()
                                        .flex()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_x_scroll()
                                        .track_scroll(&self.dock.tab_scroll)
                                        // A tab never outgrows the strip, so its close button stays
                                        // in reach.
                                        .children(tabs.into_iter().map(|tab| {
                                            div()
                                                .flex()
                                                .flex_none()
                                                .h_full()
                                                .max_w_full()
                                                .child(self.dock_tab(tab, cx))
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap(px(4.))
                                .children(toolbar)
                                .when(window.is_some(), |bar| {
                                    bar.child(
                                        dock_button(
                                            "session-dock-toggle",
                                            label,
                                            28.,
                                            ui::icon(toggle, 14., Tokens::muted_foreground()),
                                            false,
                                        )
                                        .aria_expanded(!collapsed)
                                        .on_click(
                                            cx.listener(|this, _, window, cx| {
                                                this.toggle_dock(window, cx)
                                            }),
                                        ),
                                    )
                                }),
                        ),
                )
                .children(note.map(|note| {
                    ui::muted(ui::xs(note))
                        .flex_none()
                        .px(px(12.))
                        .py(px(6.))
                        .border_b_1()
                        .border_color(Tokens::border())
                        .id("session-dock-note")
                        .test_support()
                        .role(gpui_kit::Role::Status)
                        .aria_label(note)
                }))
                .when(!collapsed, |dock| {
                    let body = self
                        .docked_logs_view(cx)
                        .unwrap_or_else(|| self.exec_terminal(cx));
                    dock.child(body)
                })
                .into_any_element(),
        )
    }

    /// Scrolls the selected tab into view when it, its place or the strip's width changes. It
    /// must precede the strip, which then scrolls in the same frame.
    fn reveal_selected_tab(&self, tabs: &[DockTab]) -> Option<impl IntoElement + use<>> {
        let index = tabs.iter().position(|tab| tab.selected)?;
        let (logs, key, count) = (tabs[index].logs, tabs[index].key, tabs.len());
        let scroll = self.dock.tab_scroll.clone();
        let revealed = self.dock.revealed.clone();
        Some(
            gpui_kit::canvas(
                move |bounds, _, _| {
                    let now = Some((logs, key, index, count, bounds.size.width));
                    if revealed.replace(now) != now {
                        scroll.scroll_to_item(index);
                    }
                },
                |_, (), _, _| (),
            )
            .absolute()
            .inset_0()
            .size_full(),
        )
    }

    fn dock_tab(&self, tab: DockTab, cx: &mut Context<Self>) -> Div {
        let DockTab {
            key,
            logs,
            focus,
            selected,
            title,
            target,
            pod_state,
            status,
            dot,
            close,
        } = tab;
        let suffix = PodState::suffix(pod_state);
        let label = format!("{target}{suffix} · {title}, {status}");
        let (head, tail) = target
            .len()
            .checked_sub(POD_TAIL)
            .and_then(|at| target.split_at_checked(at))
            .unwrap_or(("", &target));
        let color = if selected {
            Tokens::foreground()
        } else {
            Tokens::muted_foreground()
        };
        div()
            .relative()
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(4.))
            .max_w(px(384.))
            .h_full()
            .pl(px(8.))
            .pr(px(4.))
            .text_color(color)
            .when(selected, |tab| {
                tab.child(
                    div()
                        .absolute()
                        .left(px(6.))
                        .right(px(6.))
                        .bottom_0()
                        .h(px(2.))
                        .rounded_full()
                        .bg(Tokens::foreground()),
                )
            })
            .child(
                div()
                    .id(SharedString::from(format!(
                        "{}-tab:{key}",
                        if logs { "log" } else { "exec" }
                    )))
                    .test_support()
                    .track_focus(&focus)
                    .aria_label(label)
                    .aria_selected(selected)
                    .flex()
                    .items_center()
                    .min_w_0()
                    .gap(px(8.))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .focus_visible(|style| style.bg(Tokens::muted()))
                    .child(dot)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(ui::medium(ui::xs(format!("{title}{suffix}"))).truncate())
                            .child(
                                div()
                                    .flex()
                                    .min_w_0()
                                    .text_color(Tokens::muted_foreground())
                                    .child(
                                        ui::text(
                                            head.to_owned(),
                                            crate::design::tokens::LABEL,
                                            16.,
                                        )
                                        .min_w_0()
                                        .truncate(),
                                    )
                                    .child(
                                        ui::text(
                                            tail.to_owned(),
                                            crate::design::tokens::LABEL,
                                            16.,
                                        )
                                        .flex_none(),
                                    ),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if logs {
                            this.show_docked_logs(key, cx);
                        } else {
                            this.show_dock_tab(key, cx);
                            this.exec.focus_terminal(window, cx);
                        }
                    })),
            )
            .children(close.map(|label| {
                dock_button(
                    SharedString::from(format!(
                        "{}-close:{key}",
                        if logs { "log" } else { "exec" }
                    )),
                    label,
                    20.,
                    ui::icon("x", 12., Tokens::muted_foreground()),
                    false,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    if logs {
                        this.close_docked_logs(key, window, cx);
                    } else {
                        this.close_exec(key, cx);
                    }
                }))
            }))
    }

    fn dock_splitter(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("session-dock-resize")
            .test_support()
            .track_focus(&self.dock.resize)
            .role(gpui_kit::Role::Splitter)
            .aria_label("Resize session dock")
            .aria_numeric_value(f64::from(self.dock.size.round()))
            // Mirrors the numeric value as text, the only value the parity driver can read.
            .aria_value(format!("{}", self.dock.size.round()))
            .cursor_row_resize()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w_full()
            .h(px(8.))
            .focus_visible(|style| style.bg(Tokens::border().opacity(0.5)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.dock.dragging = true;
                    cx.notify();
                }),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if this.dock.resize_key(event.keystroke.key.as_str()) {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(
                div()
                    .w(px(32.))
                    .h(px(4.))
                    .rounded_full()
                    .bg(Tokens::border())
                    .opacity(0.7),
            )
            .into_any_element()
    }

    /// Records the dock's bottom edge and follows the pointer while the splitter is held.
    fn dock_bounds(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let owner = cx.entity();
        let dragging = self.dock.dragging;
        gpui_kit::canvas(
            |_, _, _| (),
            move |bounds, (), window, cx| {
                owner.update(cx, |this, _| this.dock.bounds = Some(bounds));
                if !dragging {
                    return;
                }
                let moved = owner.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase == gpui_kit::DispatchPhase::Capture {
                        moved.update(cx, |this, cx| this.drag_dock(event, window, cx));
                    }
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase == gpui_kit::DispatchPhase::Capture
                        && event.button == MouseButton::Left
                    {
                        owner.update(cx, |this, cx| {
                            this.dock.dragging = false;
                            cx.notify();
                        });
                    }
                });
            },
        )
        .absolute()
        .inset_0()
        .size_full()
    }
}
