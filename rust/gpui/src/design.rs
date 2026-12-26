//! Shared visual roles. Callers own labels, tooltip semantics and interaction.
use crate::ui;
use gpui_kit::{Div, SharedString, Styled, div, prelude::*, px, rgb};

pub mod tokens;
use tokens::*;

#[derive(Clone, Copy)]
pub enum State {
    Healthy,
    Warning,
    Danger,
    Unknown,
    Pending,
}

pub fn indicator(state: State, label: impl Into<SharedString>) -> Div {
    let color = rgb(match state {
        State::Healthy => SUCCESS,
        State::Warning => WARNING,
        State::Danger => DANGER,
        State::Unknown | State::Pending => QUIET,
    });
    let exception = matches!(state, State::Warning | State::Danger);
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(GAP))
        .py(px(2.))
        .rounded(px(RADIUS))
        .when(exception, |el| {
            el.px(px(INSET))
                .bg(gpui_kit::Hsla::from(color).opacity(0.09))
                .text_color(color)
        })
        .when(matches!(state, State::Unknown | State::Pending), |el| {
            el.text_color(color)
        })
        .when(!matches!(state, State::Pending), |el| {
            el.child(div().flex_none().size(px(DOT)).rounded_full().bg(color))
        })
        .child(ui::medium(ui::text(label, LABEL, LINE)).whitespace_nowrap())
}

pub fn partial() -> Div {
    ui::text("Partial", LABEL, LINE)
        .flex_none()
        .px(px(INSET))
        .py(px(2.))
        .rounded(px(RADIUS))
        .bg(gpui_kit::Hsla::from(rgb(QUIET)).opacity(0.10))
        .text_color(rgb(QUIET))
}

pub fn restart_count(count: impl Into<SharedString>, critical: bool) -> Div {
    ui::medium(ui::text(count, BODY, BODY_LINE)).text_color(rgb(if critical {
        DANGER
    } else {
        WARNING
    }))
}

pub fn fact(label: impl Into<SharedString>, color: gpui_kit::Hsla) -> Div {
    ui::medium(ui::text(label, LABEL, LINE))
        .min_w_0()
        .px(px(INSET))
        .py(px(2.))
        .rounded(px(RADIUS))
        .bg(color.opacity(0.07))
        .text_color(color)
}
