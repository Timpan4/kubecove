//! The tail and time window popover, `LogWindow.svelte`.
use super::super::Inspector;
use super::super::controls::{Variant, button, segment as segment_text, segment_pill};
use super::super::logs_state::{LogsState, SINCE};
use crate::control_motion;
use crate::preferences::TimestampTimezone;
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui;
use gpui_kit::component::input::Input;
use gpui_kit::{Context, Div, SharedString, Stateful, div, prelude::*, px};

pub(super) fn tail_menu(
    logs: &LogsState,
    timezone: TimestampTimezone,
    cx: &mut Context<Inspector>,
) -> Stateful<Div> {
    let id = logs.id;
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
                    if let Some(logs) = this.logs_state(id) {
                        let restart = logs.view.range.take().is_some() || logs.since != seconds;
                        for field in [&logs.view.from, &logs.view.until] {
                            field.update(cx, |input, cx| input.set_value("", window, cx));
                        }
                        logs.view.invalid = false;
                        logs.since = seconds;
                        if restart {
                            this.restart_logs(id, window, cx);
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
        .on_mouse_down_out(cx.listener(move |this, _, _, cx| {
            if let Some(logs) = this.logs_state(id) {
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
                .on_click(
                    cx.listener(move |this, _, window, cx| this.apply_log_range(id, window, cx)),
                ),
        )
}
