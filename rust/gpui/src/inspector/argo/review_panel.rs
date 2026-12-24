//! What the user confirms before an Argo CD operation, and how a refused one can be tried again.
use super::super::{
    Inspector,
    controls::{Variant, button},
};
use super::operations::{Evidence, Phase, Reviewed};
use super::{recorded_retry, resource_actions, terminate};
use crate::targets::TestSupportExt;
use crate::{
    theme::{Palette, Tokens},
    ui,
};
use gpui_kit::{AnyElement, Context, SharedString, div, prelude::*, px};
use kubecove_lib::models::ArgoOperationRequest;

/// The facts of a review as `Label: value` rows, and the consequence below them.
pub(super) struct Facts {
    pub(super) section: &'static str,
    pub(super) rows: Vec<(String, String)>,
    pub(super) note: &'static str,
}

pub(super) fn enabled(value: bool) -> String {
    if value { "Enabled" } else { "Disabled" }.into()
}

pub(super) fn object_label(
    kind: Option<&str>,
    namespace: Option<&str>,
    name: Option<&str>,
) -> String {
    let kind = kind.unwrap_or("Resource");
    let name = name.unwrap_or("*");
    match namespace.filter(|namespace| !namespace.is_empty()) {
        Some(namespace) => format!("{kind} {namespace}/{name}"),
        None => format!("{kind} {name}"),
    }
}

fn evidence(review: &Reviewed) -> AnyElement {
    let Facts {
        section,
        rows,
        note,
    } = match &review.evidence {
        Evidence::Settings => return settings(&review.request, review.sync_options.as_deref()),
        Evidence::RecordedSync(recorded) => recorded_retry::facts(recorded),
        Evidence::ActiveOperation(active) => terminate::facts(active),
        Evidence::ResourceAction => resource_actions::facts(&review.request),
    };
    div()
        .id("argo-review-facts")
        .test_support()
        .aria_label(section)
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(ui::medium(ui::xs(section)))
        .children(rows.into_iter().enumerate().map(|(index, (label, value))| {
            div()
                .id(SharedString::from(format!("argo-review-fact:{index}")))
                .test_support()
                .aria_label(format!("{label}: {value}"))
                .flex()
                .gap(px(8.))
                .child(ui::muted(ui::xs(label)).flex_none().w(px(96.)))
                .child(ui::xs(value).flex_1().min_w_0())
        }))
        .child(
            ui::muted(ui::xs(note))
                .id("argo-review-note")
                .test_support()
                .aria_label(note),
        )
        .into_any_element()
}

/// Argo CD combines the sync's Replace with a resource's own Force.
const REPLACE_WARNING: &str = "Replace is on. Argo CD deletes and recreates every resource whose own sync options include Force=true.";

fn replaces(sync_options: Option<&[String]>) -> bool {
    sync_options.is_some_and(|options| options.iter().any(|option| option == "Replace=true"))
}

fn settings(request: &ArgoOperationRequest, sync_options: Option<&[String]>) -> AnyElement {
    let summary = format!(
        "Revision: {}. History: {}. Prune: {}. Dry run: {}. Replace: {}.",
        request.revision.as_deref().unwrap_or("Application default"),
        request
            .history_id
            .map_or_else(|| "none".into(), |id| id.to_string()),
        flag(request.prune),
        flag(request.dry_run),
        replace_text(request, sync_options)
    );
    let options = sync_options.map(|options| {
        let options = if options.is_empty() {
            "none".into()
        } else {
            options.join(", ")
        };
        format!("Sync options: {options}.")
    });
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            ui::xs(summary.clone())
                .id("argo-review-options")
                .test_support()
                .aria_label(summary),
        )
        .children(options.map(|options| {
            ui::xs(options.clone())
                .id("argo-review-sync-options")
                .test_support()
                .aria_label(options)
        }))
        .into_any_element()
}

/// Whether the sync will replace, which the Application's own sync options can turn on.
fn replace_text(request: &ArgoOperationRequest, sync_options: Option<&[String]>) -> &'static str {
    if replaces(sync_options) && request.replace != Some(true) {
        "true (set by the Application)"
    } else {
        flag(request.replace)
    }
}

fn flag(value: Option<bool>) -> &'static str {
    match value {
        Some(true) => "true",
        Some(false) => "false",
        None => "not applicable",
    }
}

pub(super) fn panel(phase: &Phase, cx: &mut Context<Inspector>) -> AnyElement {
    let body = div().flex().flex_col().gap(px(8.));
    match phase {
        Phase::Idle => body.into_any_element(),
        Phase::Checking { .. } => body
            .child(ui::xs("Checking exact Application and authorization…"))
            .child(
                button(Variant::Outline, 24., false)
                    .id("argo-review-cancel")
                    .test_support()
                    .child("Cancel review")
                    .on_click(cx.listener(|this, _, _, cx| this.cancel_argo_review(cx))),
            )
            .into_any_element(),
        Phase::Submitting(_) => body
            .child(ui::xs("Submitting reviewed operation…"))
            .into_any_element(),
        Phase::Failed {
            outcome, message, ..
        } => body
            .child(
                ui::xs(*outcome)
                    .id("argo-operation-refusal")
                    .test_support()
                    .aria_label(*outcome),
            )
            .child(
                ui::xs(message.clone())
                    .id("argo-operation-result")
                    .test_support()
                    .aria_label(message.clone())
                    .text_color(Tokens::destructive()),
            )
            .child(
                button(Variant::Outline, 24., false)
                    .id("argo-operation-retry")
                    .test_support()
                    .child("Retry operation")
                    .on_click(
                        cx.listener(|this, _, window, cx| this.retry_argo_operation(window, cx)),
                    ),
            )
            .into_any_element(),
        Phase::Review(review) => {
            let request = &review.request;
            let target = format!(
                "{} {} {} Application {} {}",
                review.action,
                review.transport,
                request.application.context.as_deref().unwrap_or_default(),
                request.application.namespace.as_deref().unwrap_or_default(),
                request.application.name
            );
            body.id("argo-review")
                .test_support()
                .aria_label(target.clone())
                .p(px(12.))
                .rounded(px(10.))
                .border_1()
                .border_color(Tokens::border())
                .child(ui::sm("Review Argo CD operation"))
                .child(ui::xs(target))
                .child(evidence(review))
                .when(replaces(review.sync_options.as_deref()), |panel| {
                    panel.child(
                        ui::xs(REPLACE_WARNING)
                            .id("argo-review-replace")
                            .test_support()
                            .aria_label(REPLACE_WARNING)
                            .text_color(Palette::amber300()),
                    )
                })
                .children(review.unobserved.as_ref().map(|error| {
                    let warning = format!(
                        "Recovery evidence is unavailable, so KubeCove cannot confirm the result: {}",
                        error.message
                    );
                    ui::xs(warning.clone())
                        .id("argo-review-unobserved")
                        .test_support()
                        .aria_label(warning)
                        .text_color(Tokens::destructive())
                }))
                .when(review.unobserved.is_some(), |panel| {
                    panel.child(ui::xs(
                        "Nothing was submitted. Confirm to submit it without this evidence.",
                    ))
                })
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(8.))
                        .child(
                            button(Variant::Default, 24., false)
                                .id("argo-review-confirm")
                                .test_support()
                                .child("Confirm Argo CD operation")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.confirm_argo_review(window, cx)
                                })),
                        )
                        .child(
                            button(Variant::Outline, 24., false)
                                .id("argo-review-cancel")
                                .test_support()
                                .child("Cancel review")
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.cancel_argo_review(cx)),
                                ),
                        ),
                )
                .into_any_element()
        }
    }
}
