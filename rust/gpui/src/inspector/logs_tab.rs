//! Logs tab of the resource detail panel, mirroring `LogsTab.svelte`. Rows are
//! virtualized: the list renders only the rows in view, and `log_row` builds
//! each one from precomputed line text.

use super::Inspector;
use super::controls::{
    RADIUS, Variant, button, button_frame, icon_button, segment as segment_text, segment_pill,
};
use super::detail::ResourceDetail;
use super::events_tab::empty;
use super::log_row::{chip_colors, log_row};
use super::logs_state::{LogStatus, LogsState, SINCE};
use super::overlay_motion::{Overlay, OverlayMotion, Tooltip};
use crate::control_motion;
use crate::logs::LogLevel;
use crate::preferences::{LogLayout, Preferences, TimestampTimezone};
use crate::targets::TestSupportExt;
use crate::theme::{MONO, Palette, Tokens};
use crate::ui;
use gpui_kit::component::{input::Input, select::Select};
use gpui_kit::{
    AnyElement, Context, Div, FontWeight, Hsla, SharedString, Stateful, deferred, div, list,
    prelude::*, px,
};

fn status_dot(logs: &LogsState) -> Hsla {
    if logs.paused {
        Palette::amber500(1.)
    } else {
        match logs.status {
            LogStatus::Connected => Palette::emerald500(1.),
            LogStatus::Error => Palette::red500(1.),
            _ => Tokens::muted_foreground().opacity(0.5),
        }
    }
}

fn tail_menu(
    logs: &LogsState,
    timezone: TimestampTimezone,
    cx: &mut Context<Inspector>,
) -> Stateful<Div> {
    let timezone = logs.view.edit_zone(timezone);
    let zone = match timezone {
        TimestampTimezone::Utc => "UTC",
        TimestampTimezone::Local => "local time",
    };
    let label = |text: &str| ui::muted(ui::xs(text.to_owned()));
    let slide = control_motion::Slide::new();
    let segments = div()
        .relative()
        .flex()
        .items_center()
        .p(px(2.))
        .rounded(px(8.))
        .bg(Tokens::background())
        .border_1()
        .border_color(Tokens::border().opacity(0.6))
        .when(logs.view.range.is_none(), |row| {
            row.child(
                segment_pill(
                    &slide,
                    "segment-pill:log-since",
                    SINCE
                        .iter()
                        .position(|(seconds, ..)| logs.since == *seconds)
                        .unwrap_or_default(),
                )
                .rounded(px(6.)),
            )
        })
        .children(SINCE.iter().map(|(seconds, _, short)| {
            let active = logs.view.range.is_none() && logs.since == *seconds;
            let seconds = *seconds;
            let segment = div()
                .id(SharedString::from(format!("log-since-{short}")))
                .test_support()
                .cursor_pointer()
                .flex()
                .items_center()
                .h(px(24.))
                .px(px(8.))
                .rounded(px(6.))
                .child(ui::medium(ui::xs(*short)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(logs) = this.logs_state() {
                        let restart = logs.view.range.take().is_some() || logs.since != seconds;
                        for field in [&logs.view.from, &logs.view.until] {
                            field.update(cx, |input, cx| input.set_value("", window, cx));
                        }
                        logs.view.invalid = false;
                        logs.since = seconds;
                        if restart {
                            this.restart_logs(window, cx);
                        } else {
                            cx.notify();
                        }
                    }
                }));
            let segment = control_motion::eased(
                SharedString::from(format!("segment:log-since-{short}")),
                active,
                move |on| segment_text(segment, on),
            );
            slide.option(active, segment)
        }));
    div()
        .id("log-tail-menu")
        .occlude()
        .absolute()
        .top(gpui_kit::relative(1.))
        .mt(px(4.))
        .right_0()
        .w(px(288.))
        .flex()
        .flex_col()
        .gap(px(10.))
        .p(px(12.))
        .rounded(px(10.))
        .border_1()
        .border_color(Tokens::border())
        .bg(Tokens::card())
        .shadow_md()
        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
            if let Some(logs) = this.logs_state() {
                logs.tail_menu_open = false;
            }
            cx.notify();
        }))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .child(label("Tail lines"))
                .child(
                    Input::new(&logs.tail_input)
                        .id("log-tail-lines")
                        .aria_label("Tail log lines")
                        .text_xs()
                        .max_h(px(28.))
                        .w(px(96.)),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .child(label("Since"))
                .child(segments),
        )
        .child(label(&format!(
            "Custom range ({zone}) within tail · end excluded"
        )))
        .children(
            [
                ("From", "log-start", "start", &logs.view.from),
                ("Until", "log-end", "end", &logs.view.until),
            ]
            .into_iter()
            .map(|(name, id, aria, input)| {
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(label(name))
                    .child(
                        Input::new(input)
                            .id(id)
                            .aria_label(format!("Log {aria} {zone}"))
                            .text_xs()
                            .max_h(px(28.))
                            .w(px(192.)),
                    )
            }),
        )
        .when(logs.view.invalid, |menu| {
            let error = match timezone {
                TimestampTimezone::Utc => "Enter valid UTC times with start before end.",
                TimestampTimezone::Local => {
                    "Enter valid, unambiguous local times with start before end."
                }
            };
            menu.child(
                ui::xs(error)
                    .text_color(Tokens::destructive())
                    .id("log-range-error")
                    .test_support()
                    .aria_label(error),
            )
        })
        .child(
            button(Variant::Outline, 28., false)
                .id("log-apply-range")
                .test_support()
                .aria_label("Apply range")
                .child("Apply range")
                .on_click(cx.listener(|this, _, window, cx| this.apply_log_range(window, cx))),
        )
}

fn status_part(text: Div, id: &'static str, label: String) -> impl IntoElement {
    text.flex_none().id(id).test_support().aria_label(label)
}

fn toolbar(
    logs: &LogsState,
    timezone: TimestampTimezone,
    connecting: bool,
    motion: &OverlayMotion,
    cx: &mut Context<Inspector>,
) -> Div {
    let status_label = logs.status_label();
    let lines = logs.buffer.len();
    let count = format!("· {lines} line{}", if lines == 1 { "" } else { "s" });
    let zone = match timezone {
        TimestampTimezone::Utc => "UTC",
        TimestampTimezone::Local => "Local time",
    };
    let status_title = format!("{status_label} {count} · {zone}");
    let status = div()
        .id("log-status")
        .test_support()
        .aria_label(status_title.clone())
        .tooltip(move |window, cx| Tooltip::new(status_title.clone()).build(window, cx))
        .flex()
        .flex_wrap()
        .max_w_full()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .whitespace_nowrap()
        .child(if connecting {
            ui::spinner(12., Tokens::muted_foreground()).into_any_element()
        } else {
            div()
                .size(px(7.))
                .flex_none()
                .rounded_full()
                .bg(status_dot(logs))
                .into_any_element()
        })
        .child(status_part(
            ui::xs(status_label.clone()),
            "log-status-state",
            status_label,
        ))
        .child(status_part(
            ui::muted(ui::xs(count.clone())),
            "log-status-count",
            count,
        ))
        .child(status_part(
            ui::muted(ui::xs(zone))
                .border_l_1()
                .border_color(Tokens::border())
                .pl(px(6.)),
            "log-status-zone",
            zone.into(),
        ));
    let tail = div()
        .relative()
        .min_w_0()
        .max_w_full()
        .child(
            button(Variant::Outline, 28., false)
                .id("log-tail")
                .test_support()
                .aria_label("Log tail and time window")
                .max_w_full()
                .min_w_0()
                .h_auto()
                .min_h(px(28.))
                .when_some(logs.view.range_title(timezone), |button, title| {
                    button
                        .aria_description(title.clone())
                        .tooltip(move |window, cx| Tooltip::new(title.clone()).build(window, cx))
                })
                .pr(px(6.))
                .font_weight(FontWeight::NORMAL)
                .child(div().min_w_0().whitespace_normal().child(logs.tail_label()))
                .child(ui::icon("chevron-down", 14., Tokens::foreground()))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(logs) = this.logs_state() {
                        logs.tail_menu_open = !logs.tail_menu_open;
                        if logs.tail_menu_open {
                            logs.view.edit_range(timezone, window, cx);
                        }
                    }
                    cx.notify();
                })),
        )
        .when_some(
            motion.sample(Overlay::LogTail, logs.tail_menu_open),
            |wrapper, shown| {
                wrapper
                    .child(deferred(shown.surface(tail_menu(logs, timezone, cx))).with_priority(1))
            },
        );
    let (variant, icon, text) = if logs.view.snapshot() {
        (Variant::Outline, "refresh-cw", "Reload")
    } else if logs.paused {
        (Variant::Default, "play", "Resume")
    } else {
        (Variant::Outline, "pause", "Pause")
    };
    let icon_color = if logs.paused {
        Tokens::primary_foreground()
    } else {
        Tokens::foreground()
    };
    div()
        .flex()
        .flex_none()
        .flex_wrap()
        .items_center()
        .gap(px(6.))
        .when_some(logs.container_picker.as_ref(), |row, picker| {
            // `Select` styles only its inner box; its root is `size_full`, and its title has no
            // minimum width, so as a bare flex item it shrinks to the chevron. This wrapper is the
            // flex item instead: as wide as the selected name, at most the web's `w-40`.
            row.child(
                div()
                    .flex_none()
                    .max_w(px(160.))
                    .id("log-container-name")
                    .test_support()
                    .aria_label(logs.container.clone().unwrap_or_default())
                    .child(Select::new(picker).id("log-container").h(px(28.)).text_xs()),
            )
        })
        .child(status)
        .child(
            div()
                .ml_auto()
                .flex()
                .flex_wrap()
                .min_w_0()
                .max_w_full()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .child(tail)
                .child(
                    button(variant, 28., false)
                        .id(if logs.view.snapshot() {
                            "log-reload"
                        } else {
                            "log-pause"
                        })
                        .test_support()
                        .aria_label(text)
                        .pl(px(6.))
                        .child(ui::icon(icon, 14., icon_color))
                        .child(text)
                        .on_click(cx.listener(|this, _, window, cx| {
                            if let Some(logs) = this.logs_state() {
                                if logs.view.snapshot() {
                                    this.restart_logs(window, cx);
                                    return;
                                }
                                logs.toggle_pause();
                            }
                            cx.notify();
                        })),
                ),
        )
}

fn filters(logs: &LogsState, layout: LogLayout, cx: &mut Context<Inspector>) -> Div {
    let counts = logs.buffer.counts();
    let toggle = |shown: bool| {
        if shown {
            Tokens::foreground()
        } else {
            Tokens::muted_foreground()
        }
    };
    let chips = logs.buffer.has_levels().then(|| {
        div()
            .flex()
            .gap(px(4.))
            .children(LogLevel::ALL.iter().map(|level| {
                let level = *level;
                let shown = !logs.hidden[level.index()];
                let (border, background, foreground) = if shown {
                    chip_colors(level)
                } else {
                    (
                        Tokens::border(),
                        Tokens::input().opacity(0.3),
                        Tokens::muted_foreground().opacity(0.7),
                    )
                };
                button_frame(Variant::Outline, 28., false)
                    .id(SharedString::from(format!("log-level-{}", level.label())))
                    .test_support()
                    .aria_label(level.label())
                    .gap(px(6.))
                    .px(px(6.))
                    .border_color(border)
                    .child(Variant::Outline.fill_over(background, RADIUS))
                    .text_color(foreground)
                    .font_family(MONO)
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(level.label())
                    .child(
                        div()
                            .font_weight(FontWeight::NORMAL)
                            .opacity(0.85)
                            .child(counts[level.index()].to_string()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(logs) = this.logs_state() {
                            logs.hidden[level.index()] = !logs.hidden[level.index()];
                            logs.refilter();
                        }
                        cx.notify();
                    }))
            }))
    });
    let count = logs.filtering().then(|| {
        ui::muted(ui::text(
            format!("{}/{}", logs.visible.len(), logs.buffer.len()),
            11.,
            16.,
        ))
    });
    div()
        .flex()
        .flex_none()
        .flex_wrap()
        .items_center()
        .gap(px(6.))
        .when(!logs.is_aggregate(), |row| {
            let variant = if logs.view.previous {
                Variant::Default
            } else {
                Variant::Outline
            };
            row.child(
                button(variant, 28., false)
                    .id("log-previous")
                    .test_support()
                    .aria_label("Previous container")
                    .max_w_full()
                    .px(px(2.))
                    .child("Previous container")
                    .tooltip(|window, cx| {
                        Tooltip::new("Read the last terminated instance of this container")
                            .build(window, cx)
                    })
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_previous(window, cx))),
            )
        })
        .child(
            // `flex-[1_1_12rem]`.
            div()
                .flex_grow(1.)
                .flex_shrink(1.)
                .flex_basis(px(192.))
                .child(
                    Input::new(&logs.filter)
                        .id("log-filter")
                        .aria_label("Filter log lines")
                        .prefix(ui::icon("search", 12., Tokens::muted_foreground()))
                        .when_some(count, |input, count| input.suffix(count))
                        .bg(Tokens::input().opacity(0.3))
                        .text_xs()
                        .max_h(px(28.))
                        .w_full(),
                ),
        )
        .child(
            div()
                .ml_auto()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(4.))
                .children(
                    [
                        ("log-copy-view", "copy", "Copy visible logs", true),
                        ("log-download", "download", "Download visible logs", false),
                    ]
                    .into_iter()
                    .map(|(id, icon, label, copy)| {
                        let enabled = !logs.visible.is_empty() && (copy || !logs.view.saving);
                        icon_button(icon, Tokens::muted_foreground())
                            .id(id)
                            .test_support()
                            .aria_label(label)
                            .tooltip(move |window, cx| Tooltip::new(label).build(window, cx))
                            .when(!enabled, |control| control.opacity(0.5).cursor_default())
                            .when(enabled, |control| {
                                control.on_click(cx.listener(move |this, _, window, cx| {
                                    this.export_log_view(copy, window, cx);
                                }))
                            })
                    }),
                )
                .children(chips)
                // Only the one-line layout has rows to expand, as in `LogsTab.svelte`.
                .children((layout == LogLayout::OneLine).then(|| {
                    icon_button("chevrons-up-down", toggle(logs.expand_all))
                        .id("log-expand-all")
                        .test_support()
                        .aria_label(if logs.expand_all {
                            "Collapse all"
                        } else {
                            "Expand all"
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(logs) = this.logs_state() {
                                logs.toggle_expand_all();
                                logs.list.remeasure();
                            }
                            cx.notify();
                        }))
                }))
                // Wrap applies only to the other layouts, as in `LogsTab.svelte`.
                .when(layout != LogLayout::OneLine, |row| {
                    row.child(
                        icon_button("wrap-text", toggle(logs.wrap))
                            .id("log-wrap")
                            .test_support()
                            .aria_label("Wrap lines")
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(logs) = this.logs_state() {
                                    logs.wrap = !logs.wrap;
                                    logs.list.reset(logs.visible.len());
                                }
                                cx.notify();
                            })),
                    )
                })
                .child(
                    icon_button("arrow-down-up", toggle(logs.latest_first))
                        .id("log-order")
                        .test_support()
                        .aria_label(if logs.latest_first {
                            "Latest first"
                        } else {
                            "Oldest first"
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(logs) = this.logs_state() {
                                let latest_first = !logs.latest_first;
                                logs.set_latest_first(latest_first);
                            }
                            cx.notify();
                        })),
                )
                .child(
                    icon_button("rotate-ccw", Tokens::muted_foreground())
                        .id("log-clear")
                        .test_support()
                        .aria_label("Clear")
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(logs) = this.logs_state() {
                                logs.clear();
                            }
                            cx.notify();
                        })),
                ),
        )
}

fn viewport(logs: &LogsState, connecting: bool, cx: &mut Context<Inspector>) -> impl IntoElement {
    let before_scroll = std::rc::Rc::new(std::cell::Cell::new(None));
    let capture = before_scroll.clone();
    let list_state = logs.list.clone();
    let frame = div()
        .id("log-viewport")
        .test_support()
        .relative()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(96.))
        .overflow_hidden()
        .rounded(px(8.))
        .border_1()
        .border_color(Tokens::border())
        .bg(Tokens::background().opacity(0.5))
        // Several wheel events can arrive between renders. Sample each one
        // in capture, before the list changes its offset during bubbling.
        .child(
            gpui_kit::canvas(
                |_, _, _| (),
                move |_, _, window, _| {
                    window.on_mouse_event(move |_: &gpui_kit::ScrollEvent, phase, _, _| {
                        if phase == gpui_kit::DispatchPhase::Capture {
                            capture.set(Some(list_state.logical_scroll_top()));
                        }
                    });
                },
            )
            .absolute(),
        )
        // The list handles the wheel first. Let the outer inspector scroll
        // only at the list boundary, so it cannot hide rows as they move.
        .on_scroll(cx.listener(move |this, _: &gpui_kit::ScrollEvent, _, cx| {
            let Some(logs) = this.logs_state() else {
                return;
            };
            if before_scroll
                .take()
                .is_some_and(|offset| offset != logs.list.logical_scroll_top())
            {
                cx.stop_propagation();
            }
            if logs.unseen > 0 && logs.pinned() {
                logs.unseen = 0;
                cx.notify();
            }
        }));
    let body = if logs.buffer.is_empty() {
        let text = if logs.paused {
            "Paused. New lines are held until you resume.".to_owned()
        } else if logs.message.is_empty() {
            "Waiting for log lines...".to_owned()
        } else {
            logs.message.clone()
        };
        div()
            .id("log-waiting")
            .test_support()
            .aria_label(text.clone())
            .flex()
            .items_center()
            .gap(px(8.))
            .p(px(12.))
            .when(connecting, |row| {
                row.child(ui::spinner(14., Tokens::muted_foreground()))
            })
            .child(ui::muted(ui::sm(text)))
            .into_any_element()
    } else if logs.visible.is_empty() {
        ui::muted(ui::sm("No log lines match the current filters."))
            .id("log-no-match")
            .test_support()
            .aria_label("No log lines match the current filters.")
            .p(px(12.))
            .into_any_element()
    } else {
        list(
            logs.list.clone(),
            cx.processor(|this: &mut Inspector, position: usize, _, cx| {
                let layout = this.persisted.preferences.log_layout;
                let timezone = this.persisted.preferences.timestamp_timezone;
                let Some(logs) = this.logs_state() else {
                    return div().into_any_element();
                };
                let line = logs
                    .visible
                    .get(position)
                    .and_then(|index| logs.buffer.line(*index));
                match line {
                    Some(line) => {
                        log_row(line, logs, position, layout, timezone, cx).into_any_element()
                    }
                    None => div().into_any_element(),
                }
            }),
        )
        .size_full()
        .into_any_element()
    };
    let jump = (logs.unseen > 0).then(|| {
        let count = logs.unseen;
        let text = format!("{count} new line{}", if count == 1 { "" } else { "s" });
        div()
            .absolute()
            .left_0()
            .right_0()
            .when(logs.latest_first, |row| row.top(px(12.)))
            .when(!logs.latest_first, |row| row.bottom(px(12.)))
            .flex()
            .justify_center()
            .child(
                button_frame(Variant::Default, 28., false)
                    .id("log-jump")
                    .test_support()
                    .aria_label(text.clone())
                    .rounded_full()
                    // Half the button's height, as `rounded-full` resolves.
                    .child(Variant::Default.fill(14.))
                    .px(px(12.))
                    .shadow_lg()
                    .child(ui::icon(
                        if logs.latest_first {
                            "arrow-up"
                        } else {
                            "arrow-down"
                        },
                        14.,
                        Tokens::primary_foreground(),
                    ))
                    .child(text)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(logs) = this.logs_state() {
                            logs.jump_to_latest();
                        }
                        cx.notify();
                    })),
            )
    });
    frame.child(body).children(jump)
}

pub(super) fn logs_tab(
    detail: &ResourceDetail,
    preferences: &Preferences,
    loading: &super::loading::LoadingDelays,
    motion: &OverlayMotion,
    cx: &mut Context<Inspector>,
) -> AnyElement {
    let Some(logs) = detail.logs.as_ref() else {
        return div().into_any_element();
    };
    let connecting = loading.phase("logs-connecting", logs.connecting()).shown();
    if detail.data.summary.kind == "Pod" && logs.containers.is_empty() {
        return empty(
            "No containers found",
            "Container status has not loaded for this Pod yet.",
            128.,
        )
        .id("logs-empty")
        .test_support()
        .aria_label("No containers found")
        .into_any_element();
    }
    let error = logs.error.as_ref().map(|error| {
        div()
            .id("log-error")
            .test_support()
            .aria_label(format!("Log stream failed: {error}"))
            .aria_description(error.clone())
            .role(gpui_kit::Role::Alert)
            .flex_none()
            .p(px(12.))
            .rounded(px(8.))
            .border_1()
            .border_color(Tokens::destructive().opacity(0.3))
            .bg(Tokens::destructive().opacity(0.1))
            .child(ui::semibold(ui::xs("Log stream failed")))
            .child(ui::muted(ui::xs(error.clone())).mt(px(4.)))
    });
    div()
        .flex()
        .flex_col()
        .flex_grow_1()
        .flex_shrink_0()
        .gap(px(6.))
        .child(toolbar(
            logs,
            preferences.timestamp_timezone,
            connecting,
            motion,
            cx,
        ))
        .child(filters(logs, preferences.log_layout, cx))
        .when_some(logs.view.notice.as_ref(), |panel, notice| {
            panel.child(ui::muted(ui::xs(notice.clone())))
        })
        .children(error)
        .child(viewport(logs, connecting, cx))
        .into_any_element()
}
