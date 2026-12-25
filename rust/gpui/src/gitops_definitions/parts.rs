//! The small pieces the draft dialog and the Definitions page are made of.

use crate::targets::TestSupportExt;
use crate::theme::{Palette, Tokens};
use crate::ui;
use gpui_kit::{AnyElement, Div, Hsla, Role, SharedString, div, prelude::*, px};

pub(super) fn column(gap: f32) -> Div {
    div().flex().flex_col().gap(px(gap)).min_w_0()
}

pub(super) fn row(gap: f32) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(gap))
        .min_w_0()
}

/// Text that wraps and is read as `role`.
pub(super) fn line(
    id: impl Into<SharedString>,
    text: impl Into<SharedString>,
    color: Hsla,
    role: Role,
) -> AnyElement {
    let text = text.into();
    ui::xs(text.clone())
        .text_color(color)
        .id(id.into())
        .test_support()
        .role(role)
        .aria_label(text)
        .into_any_element()
}

pub(super) fn note(id: impl Into<SharedString>, text: impl Into<SharedString>) -> AnyElement {
    line(id, text, Tokens::muted_foreground(), Role::Note)
}

pub(super) fn frame(warning: bool) -> Div {
    let frame = column(6.).p(px(12.)).rounded(px(8.)).border_1();
    if warning {
        frame
            .border_color(Palette::amber500(0.35))
            .bg(Palette::amber500(0.05))
    } else {
        frame
            .border_color(Tokens::border())
            .bg(Tokens::background().opacity(0.5))
    }
}

pub(super) fn failure(id: &'static str, text: impl Into<SharedString>) -> Div {
    row(8.)
        .justify_between()
        .p(px(12.))
        .rounded(px(8.))
        .border_1()
        .border_color(Tokens::destructive().opacity(0.4))
        .bg(Tokens::destructive().opacity(0.1))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(line(id, text, Tokens::destructive(), Role::Alert)),
        )
}

pub(super) fn reading(id: &'static str, text: &'static str) -> Div {
    row(8.)
        .child(ui::spinner(14., Tokens::muted_foreground()))
        .child(line(id, text, Tokens::muted_foreground(), Role::Status))
}

pub(super) fn group(id: impl Into<SharedString>, title: &str, frame: Div) -> AnyElement {
    frame
        .id(id.into())
        .test_support()
        .role(Role::Group)
        .aria_label(title.to_owned())
        .into_any_element()
}

pub(super) fn item(id: String, label: String, content: impl IntoElement) -> AnyElement {
    div()
        .min_w_0()
        .id(SharedString::from(id))
        .test_support()
        .role(Role::ListItem)
        .aria_label(label)
        .child(content)
        .into_any_element()
}

pub(super) fn issue_color(error: bool) -> Hsla {
    if error {
        Tokens::destructive()
    } else {
        Palette::amber300()
    }
}
