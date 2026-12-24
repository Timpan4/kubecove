//! The open review of a Flux operation, in the place of the operation list. It says what the
//! operation writes and what to weigh first, and submits once.

use super::super::Inspector;
use super::super::controls::{Variant, button};
use super::super::delivery_trace::object_resource;
use super::model::{self, Section};
use super::state::{FluxOperations, Refusal, Review, Step};
use crate::preferences::TimestampTimezone;
use crate::targets::TestSupportExt;
use crate::theme::{Palette, Tokens};
use crate::ui;
use gpui_kit::{AnyElement, Context, Div, Hsla, SharedString, div, prelude::*, px};
use kubecove_lib::models::{AppError, FluxOperationKind, FluxOperationPreview, ResourceSummary};

/// A muted line with its own accessible text.
pub(super) fn note(id: &'static str, text: String) -> impl IntoElement + use<> {
    line(id, text, Tokens::muted_foreground())
}

fn line(id: &'static str, text: String, color: Hsla) -> impl IntoElement + use<> {
    let text = SharedString::from(text);
    ui::xs(text.clone())
        .w_full()
        .min_w_0()
        .text_color(color)
        .id(id)
        .test_support()
        .aria_label(text)
}

pub(super) fn alert(id: &'static str, text: String) -> impl IntoElement + use<> {
    let text = SharedString::from(text);
    ui::xs(text.clone())
        .w_full()
        .min_w_0()
        .p(px(12.))
        .rounded(px(8.))
        .border_1()
        .border_color(Tokens::destructive().opacity(0.4))
        .bg(Tokens::destructive().opacity(0.1))
        .text_color(Tokens::destructive())
        .id(id)
        .test_support()
        .role(gpui_kit::Role::Alert)
        .aria_label(text)
}

/// The open review or its refusal, or `None` while the operation list shows.
pub(super) fn step(
    inspector: &Inspector,
    flux: &FluxOperations,
    cx: &mut Context<Inspector>,
) -> Option<AnyElement> {
    match &flux.step {
        Step::Idle | Step::Checking { .. } => None,
        Step::Refused(refusal) => Some(refused(flux, refusal, cx)),
        Step::Review(review) => {
            let timezone = inspector.persisted.preferences.timestamp_timezone;
            Some(open_review(flux, review, timezone, cx))
        }
    }
}

fn panel(
    flux: &FluxOperations,
    operation: FluxOperationKind,
    children: Vec<AnyElement>,
    controls: Vec<AnyElement>,
) -> AnyElement {
    let title = model::review_title(operation, &flux.target);
    let context = format!("Context: {}", flux.target.cluster_context);
    div()
        .id("flux-review")
        .test_support()
        .role(gpui_kit::Role::Group)
        .aria_label(title.clone())
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(ui::semibold(ui::sm(title)).w_full().min_w_0())
        .child(line(
            "flux-review-context",
            context,
            Tokens::muted_foreground(),
        ))
        .children(children)
        .child(
            div()
                .flex()
                .flex_wrap()
                .justify_end()
                .gap(px(8.))
                .children(controls),
        )
        .into_any_element()
}

fn refused(flux: &FluxOperations, refusal: &Refusal, cx: &mut Context<Inspector>) -> AnyElement {
    let operation = refusal.operation;
    let mut controls = vec![cancel_button(cx).into_any_element()];
    // The refusal can come with a reason that still holds, such as a lost permission.
    if flux.available(operation) {
        controls.push(
            button(Variant::Default, 28., false)
                .id("flux-review-again")
                .test_support()
                .role(gpui_kit::Role::Button)
                .aria_label("Review again")
                .child("Review again")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.review_flux_operation(operation, cx);
                }))
                .into_any_element(),
        );
    }
    let error = alert("flux-review-error", refusal.message.clone()).into_any_element();
    panel(flux, operation, vec![error], controls)
}

fn open_review(
    flux: &FluxOperations,
    review: &Review,
    timezone: TimestampTimezone,
    cx: &mut Context<Inspector>,
) -> AnyElement {
    let preview = &review.preview;
    let operation = preview.operation;
    let permission = flux.state.data().and_then(|state| {
        let mut items = state.operations.iter();
        let item = items.find(|item| item.operation == operation)?;
        Some(&item.permission)
    });
    // First, because the review comes back at its top and the next submit goes ahead without it.
    let mut children: Vec<_> = review.unobserved.iter().map(unobserved).collect();
    children.push(
        line(
            "flux-review-effect",
            preview.effect.clone(),
            Tokens::foreground(),
        )
        .into_any_element(),
    );
    children.extend(model::sections(preview, permission).iter().map(|part| {
        section(part)
            .when(part.title == model::SOURCE, |section| {
                section.children(source_notes(preview, timezone, cx))
            })
            .id(SharedString::from(format!(
                "flux-review-section:{}",
                part.title
            )))
            .test_support()
            .role(gpui_kit::Role::Group)
            .aria_label(part.title)
            .aria_description(part.lines.join("\n"))
            .into_any_element()
    }));
    let submit = submit_button(operation, cx).into_any_element();
    let controls = vec![cancel_button(cx).into_any_element(), submit];
    panel(flux, operation, children, controls)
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

/// What the lines of the Source section do not say: how old the artifact is, that this operation
/// does not renew it, and a button for each object that can.
fn source_notes(
    preview: &FluxOperationPreview,
    timezone: TimestampTimezone,
    cx: &mut Context<Inspector>,
) -> Vec<AnyElement> {
    let mut notes = Vec::new();
    if let Some(text) = model::fetched_at(preview, timezone) {
        notes.push(note("flux-review-fetched", text).into_any_element());
    }
    if model::uses_old_artifact(preview) {
        let text = model::OLD_ARTIFACT.to_owned();
        notes.push(line("flux-review-artifact", text, Tokens::foreground()).into_any_element());
    }
    notes.extend(model::source_objects(preview).enumerate().filter_map(
        |(index, (label, object))| {
            let resource = object_resource(object)?;
            Some(open_button(index, label, resource, cx).into_any_element())
        },
    ));
    notes
}

/// Leaves the review, because opening another object drops it.
fn open_button(
    index: usize,
    label: String,
    resource: ResourceSummary,
    cx: &mut Context<Inspector>,
) -> impl IntoElement + use<> {
    // The label names the whole object, so the button grows instead of clipping it.
    div().flex().child(
        button(Variant::Outline, 24., false)
            .h_auto()
            .min_h(px(24.))
            .max_w_full()
            .flex_shrink_1()
            .whitespace_normal()
            .id(SharedString::from(format!("flux-review-open:{index}")))
            .test_support()
            .role(gpui_kit::Role::Button)
            .aria_label(label.clone())
            .child(div().min_w_0().child(label))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_resource_on(resource.clone(), None, window, cx);
            })),
    )
}

/// Why the review came back: the result cannot be followed, which must be known before the write.
fn unobserved(error: &AppError) -> AnyElement {
    let text = SharedString::from(format!(
        "Nothing was written yet. {}",
        model::unobserved(&error.message)
    ));
    ui::xs(text.clone())
        .w_full()
        .min_w_0()
        .p(px(12.))
        .rounded(px(8.))
        .border_1()
        .border_color(Palette::amber500(0.35))
        .bg(Palette::amber500(0.05))
        .id("flux-review-unobserved")
        .test_support()
        .role(gpui_kit::Role::Status)
        .aria_label(text)
        .into_any_element()
}

fn submit_button(
    operation: FluxOperationKind,
    cx: &mut Context<Inspector>,
) -> impl IntoElement + use<> {
    let label = model::label(operation);
    button(Variant::Default, 28., false)
        .id("flux-review-submit")
        .test_support()
        .role(gpui_kit::Role::Button)
        .aria_label(label)
        .child(label)
        .on_click(cx.listener(|this, _, _, cx| this.confirm_flux_review(cx)))
}

fn cancel_button(cx: &mut Context<Inspector>) -> impl IntoElement + use<> {
    button(Variant::Outline, 28., false)
        .id("flux-review-cancel")
        .test_support()
        .role(gpui_kit::Role::Button)
        .aria_label("Cancel")
        .child("Cancel")
        .on_click(cx.listener(|this, _, _, cx| this.cancel_flux_review(cx)))
}
