//! The open review, in the place of the form. It names the lasting change and submits once.

use super::super::Inspector;
use super::super::controls::{Variant, button};
use super::model::{self, Section};
use super::state::{DebugContainers, Step};
use super::view::{alert, line};
use crate::targets::TestSupportExt;
use crate::theme::{Palette, Tokens};
use crate::ui;
use gpui_kit::{AnyElement, Context, Div, SharedString, div, prelude::*, px};
use kubecove_lib::models::DebugContainerPreview;

/// The review or its refusal, or `None` while the form shows.
pub(super) fn step(
    debug: &DebugContainers,
    locked: bool,
    cx: &mut Context<Inspector>,
) -> Option<AnyElement> {
    match &debug.step {
        Step::Idle | Step::Checking { .. } => None,
        Step::Refused(message) => Some(refused(debug, message, locked, cx)),
        Step::Review(preview) => Some(open_review(preview, cx)),
    }
}

fn controls(children: Vec<AnyElement>) -> Div {
    div()
        .flex()
        .flex_wrap()
        .justify_end()
        .gap(px(8.))
        .children(children)
}

fn refused(
    debug: &DebugContainers,
    message: &str,
    locked: bool,
    cx: &mut Context<Inspector>,
) -> AnyElement {
    let replaced = message.contains("The Pod was replaced.");
    let label = if replaced { "Close" } else { "Change options" };
    let mut buttons = vec![
        button(Variant::Outline, 28., false)
            .id("debug-review-options")
            .test_support()
            .role(gpui_kit::Role::Button)
            .aria_label(label)
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                if replaced {
                    this.close_debug_form(cx);
                } else {
                    this.leave_debug_review(cx);
                }
            }))
            .into_any_element(),
    ];
    // The refusal can come with a reason that still holds, such as a lost permission.
    let available = debug.state.data().is_some_and(|state| state.available);
    let admission = message.contains("Admission refused the debug container");
    if !locked && available && debug.form.is_some() && !admission && !replaced {
        buttons.push(
            button(Variant::Default, 28., false)
                .id("debug-review-again")
                .test_support()
                .role(gpui_kit::Role::Button)
                .aria_label("Review again")
                .child("Review again")
                .on_click(
                    cx.listener(|this, _, window, cx| this.review_debug_container(window, cx)),
                )
                .into_any_element(),
        );
    }
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(alert("debug-refusal", message.to_owned()))
        .when(admission, |column| {
            column.child(super::view::note(
                "debug-admission-help",
                "Check the admission policy with your cluster administrator before trying again."
                    .into(),
            ))
        })
        .child(controls(buttons))
        .into_any_element()
}

fn open_review(preview: &DebugContainerPreview, cx: &mut Context<Inspector>) -> AnyElement {
    let title = model::review_title(&preview.target);
    let persistence = SharedString::from(preview.persistence.clone());
    let cancel = button(Variant::Outline, 28., false)
        .id("debug-review-cancel")
        .test_support()
        .role(gpui_kit::Role::Button)
        .aria_label("Cancel")
        .child("Cancel")
        .on_click(cx.listener(|this, _, _, cx| this.leave_debug_review(cx)));
    let submit = button(Variant::Default, 28., false)
        .id("debug-review-submit")
        .test_support()
        .role(gpui_kit::Role::Button)
        .aria_label("Add debug container")
        .child("Add debug container")
        .on_click(cx.listener(|this, _, window, cx| this.submit_debug_review(window, cx)));
    div()
        .id("debug-review")
        .test_support()
        .role(gpui_kit::Role::Group)
        .aria_label(title.clone())
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(ui::semibold(ui::sm(title)).w_full().min_w_0())
        .child(line(
            "debug-review-context",
            format!("Context: {}", preview.target.cluster_context),
            Tokens::muted_foreground(),
        ))
        .child(line(
            "debug-review-effect",
            preview.effect.clone(),
            Tokens::foreground(),
        ))
        .child(
            ui::xs(persistence.clone())
                .w_full()
                .min_w_0()
                .p(px(12.))
                .rounded(px(8.))
                .border_1()
                .border_color(Palette::amber500(0.35))
                .bg(Palette::amber500(0.05))
                .id("debug-review-persistence")
                .test_support()
                .aria_label(persistence),
        )
        .children(model::sections(preview).iter().map(|part| {
            section(part)
                .id(SharedString::from(format!(
                    "debug-review-section:{}",
                    part.title
                )))
                .test_support()
                .role(gpui_kit::Role::Group)
                .aria_label(part.title)
                .aria_description(part.lines.join("\n"))
        }))
        .child(controls(vec![
            cancel.into_any_element(),
            submit.into_any_element(),
        ]))
        .into_any_element()
}

fn section(section: &Section) -> Div {
    let (border, background) = if section.caution {
        (Palette::amber500(0.35), Palette::amber500(0.05))
    } else {
        (Tokens::border(), Tokens::background().opacity(0.7))
    };
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .p(px(12.))
        .rounded(px(8.))
        .border_1()
        .border_color(border)
        .bg(background)
        .child(ui::semibold(ui::muted(ui::xs(section.title))))
        .children(
            section
                .lines
                .iter()
                .map(|line| ui::xs(line.clone()).w_full().min_w_0()),
        )
}
