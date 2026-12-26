//! The pieces the form, the review and the run are built from.

use super::task::HelmTask;
use crate::inspector::controls::{Variant, button};
use crate::targets::TestSupportExt;
use crate::theme::{Palette, Tokens};
use crate::ui::{self, Tone};
use gpui_kit::accesskit::Toggled;
use gpui_kit::base::A11yDisabledExt;
use gpui_kit::{
    AnyElement, ClickEvent, Context, Div, Hsla, Role, SharedString, Window, div, prelude::*, px,
};

pub(super) fn column(gap: f32) -> Div {
    div().flex().flex_col().gap(px(gap)).min_w_0()
}

/// Items beside each other that wrap in a narrow window.
pub(super) fn wrap(children: Vec<AnyElement>) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(8.))
        .children(children)
}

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

pub(super) fn warning(id: impl Into<SharedString>, text: impl Into<SharedString>) -> AnyElement {
    line(id, text, Palette::amber300(), Role::Note)
}

pub(super) fn alert(id: impl Into<SharedString>, text: impl Into<SharedString>) -> AnyElement {
    line(id, text, Tokens::destructive(), Role::Alert)
}

pub(super) fn loading(id: &'static str, text: &'static str) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(ui::spinner(14., Tokens::muted_foreground()))
        .child(note(id, text))
        .into_any_element()
}

/// A control below its visible label. The control has the same accessible name.
pub(super) fn field(label: &'static str, control: impl IntoElement) -> Div {
    column(4.)
        .child(ui::medium(ui::xs(label)))
        .child(control.into_any_element())
}

/// A named group. Its description holds the lines it shows, one per row.
pub(super) fn group(
    id: impl Into<SharedString>,
    title: &'static str,
    lines: &[String],
    body: Vec<AnyElement>,
) -> AnyElement {
    column(6.)
        .child(ui::caps(title, 11.))
        .children(body)
        .id(id.into())
        .test_support()
        .role(Role::Group)
        .aria_label(title)
        .aria_description(lines.join("\n"))
        .into_any_element()
}

/// One row of a list: its place in the order when it has one, what it is and its state.
pub(super) fn row(
    first: bool,
    place: Option<usize>,
    id: SharedString,
    title: String,
    state: Option<(Tone, &'static str)>,
    body: Vec<AnyElement>,
) -> AnyElement {
    div()
        .flex()
        .gap(px(8.))
        .p(px(10.))
        .when(!first, |row| {
            row.border_t_1().border_color(Tokens::border())
        })
        .id(id)
        .test_support()
        .role(Role::ListItem)
        .aria_label(title.clone())
        .when_some(state, |row, (_, state)| row.aria_description(state))
        .when_some(place, |row, place| {
            row.child(
                ui::muted(ui::xs((place + 1).to_string()))
                    .min_w(px(20.))
                    .flex_none(),
            )
        })
        .child(
            column(4.)
                .flex_1()
                .child(
                    div()
                        .flex()
                        .items_start()
                        .justify_between()
                        .gap(px(8.))
                        .child(ui::medium(ui::xs(title)).flex_1().min_w_0())
                        .children(
                            state.map(|(tone, state)| ui::status_badge(tone, state).flex_none()),
                        ),
                )
                .children(body),
        )
        .into_any_element()
}

pub(super) fn list(rows: Vec<AnyElement>) -> AnyElement {
    ui::panel().children(rows).into_any_element()
}

/// A button for the next step, which often removes the button itself. The view takes the focus
/// first, so the next Tab starts inside it.
pub(super) fn step(
    id: &'static str,
    label: impl Into<SharedString>,
    variant: Variant,
    enabled: bool,
    run: fn(&mut HelmTask, &mut Window, &mut Context<HelmTask>),
    cx: &mut Context<HelmTask>,
) -> AnyElement {
    press(
        id,
        label,
        variant,
        28.,
        enabled,
        cx,
        move |this, window, cx| {
            this.focus.focus(window, cx);
            run(this, window, cx);
        },
    )
}

/// A button that stays where it is.
pub(super) fn press(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    variant: Variant,
    height: f32,
    enabled: bool,
    cx: &mut Context<HelmTask>,
    run: impl Fn(&mut HelmTask, &mut Window, &mut Context<HelmTask>) + 'static,
) -> AnyElement {
    let label = label.into();
    button(variant, height, !enabled)
        .id(id.into())
        .test_support()
        .role(Role::Button)
        .aria_label(label.clone())
        .child(label)
        .when(enabled, |button| {
            button.on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                run(this, window, cx);
            }))
        })
        .a11y_disabled(!enabled)
        .into_any_element()
}

/// A button that shows or hides what follows it.
pub(super) fn disclosure(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    name: impl Into<SharedString>,
    open: bool,
    cx: &mut Context<HelmTask>,
    run: impl Fn(&mut HelmTask, &mut Window, &mut Context<HelmTask>) + 'static,
) -> AnyElement {
    let icon = if open {
        "chevron-down"
    } else {
        "chevron-right"
    };
    div()
        .flex()
        .child(
            button(Variant::Outline, 24., false)
                .id(id.into())
                .test_support()
                .role(Role::Button)
                .aria_label(name.into())
                .aria_expanded(open)
                .child(ui::icon(icon, 12., Tokens::muted_foreground()))
                .child(label.into())
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    run(this, window, cx);
                })),
        )
        .into_any_element()
}

fn toggled(on: bool) -> Toggled {
    if on { Toggled::True } else { Toggled::False }
}

/// One choice of a radio group. `detail` is what tells it from the others besides its name.
pub(super) fn radio(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    detail: Option<String>,
    on: bool,
    cx: &mut Context<HelmTask>,
    run: impl Fn(&mut HelmTask, &mut Window, &mut Context<HelmTask>) + 'static,
) -> AnyElement {
    let label = label.into();
    let dot = div()
        .size(px(6.))
        .rounded(px(3.))
        .bg(Tokens::primary())
        .into_any_element();
    choice(7., on.then_some(dot), label.clone(), detail.clone())
        .when(on, |choice| choice.border_color(Tokens::primary()))
        .id(id.into())
        .test_support()
        .role(Role::RadioButton)
        .aria_label(label)
        .when_some(detail, |choice, detail| choice.aria_description(detail))
        .aria_toggled(toggled(on))
        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| run(this, window, cx)))
        .into_any_element()
}

pub(super) fn checkbox(
    id: &'static str,
    label: &'static str,
    detail: &'static str,
    on: bool,
    cx: &mut Context<HelmTask>,
    run: fn(&mut HelmTask),
) -> AnyElement {
    let check = ui::icon("check", 12., Tokens::foreground()).into_any_element();
    choice(
        4.,
        on.then_some(check),
        label.into(),
        Some(detail.to_owned()),
    )
    .border_color(gpui_kit::transparent_black())
    .px_0()
    .id(id)
    .test_support()
    .role(Role::CheckBox)
    .aria_label(label)
    .aria_description(detail)
    .aria_toggled(toggled(on))
    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
        run(this);
        cx.notify();
    }))
    .into_any_element()
}

fn choice(
    radius: f32,
    mark: Option<AnyElement>,
    label: SharedString,
    detail: Option<String>,
) -> Div {
    div()
        .flex()
        .items_start()
        .gap(px(8.))
        .min_w_0()
        .max_w_full()
        .px(px(8.))
        .py(px(5.))
        .rounded(px(8.))
        .border_1()
        .border_color(Tokens::border())
        .cursor_pointer()
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .mt(px(1.))
                .size(px(14.))
                .rounded(px(radius))
                .border_1()
                .border_color(Tokens::muted_foreground())
                .children(mark),
        )
        .child(
            column(1.)
                .child(ui::medium(ui::xs(label)))
                .children(detail.map(|detail| ui::muted(ui::xs(detail)))),
        )
}
