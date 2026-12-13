//! The delete target and what follows it, mirroring `DeleteReviewSummary.svelte`:
//! shown above the folded dry-run diff so the user can confirm the target
//! without typing its name.

use crate::targets::TestSupportExt;
use crate::theme::{MONO, Palette, Tokens};
use crate::ui;
use gpui_kit::{Div, FontWeight, div, prelude::*, px};
use kubecove_lib::models::{ResourceActionPreview, ResourceSummary};

/// The `What happens` line about the controller, shared with the web text.
fn consequence(preview: &ResourceActionPreview, resource: &ResourceSummary) -> String {
    let kind = &preview.target.kind;
    let same_target = crate::actions::target(resource) == preview.target
        && !preview.uid.is_empty()
        && resource.uid.as_ref() == Some(&preview.uid);
    let owner = crate::model::owner_ref(resource)
        .filter(|_| same_target)
        .map(|owner| owner.label());
    if let Some(controller) = &preview.controller {
        let mut warning = format!(
            "{} {} controls this {kind}. It may create a replacement if still needed.",
            controller.kind, controller.name
        );
        if let Some(label) = owner {
            warning.push(' ');
            warning.push_str(&label);
            warning.push('.');
        }
        return warning;
    }
    match owner {
        Some(label) => format!("{label}. GitOps reconciliation may recreate this resource."),
        None => "No controlling owner was found. Other automation, such as GitOps, may recreate this resource.".to_owned(),
    }
}

fn row(label: &'static str, id: &'static str, value: String, mono: bool) -> Div {
    div()
        .flex()
        .gap(px(12.))
        .child(ui::muted(ui::xs(label)).w(px(112.)).flex_none())
        .child(
            ui::xs(value.clone())
                .min_w_0()
                .when(mono, |value| value.font_family(MONO))
                .id(id)
                .test_support()
                .aria_label(value),
        )
}

fn dot(color: gpui_kit::Hsla) -> Div {
    div()
        .mt(px(5.))
        .size(px(6.))
        .flex_none()
        .rounded_full()
        .bg(color)
}

pub(super) fn delete_summary(preview: &ResourceActionPreview, resource: &ResourceSummary) -> Div {
    let target = &preview.target;
    let mut rows = vec![row(
        "Context",
        "delete-target-context",
        target.cluster_context.clone(),
        false,
    )];
    if let Some(namespace) = &target.namespace {
        rows.push(row(
            "Namespace",
            "delete-target-namespace",
            namespace.clone(),
            true,
        ));
    }
    if let Some(controller) = &preview.controller {
        rows.push(row(
            "Controlled by",
            "delete-target-controller",
            format!("{} {}", controller.kind, controller.name),
            true,
        ));
    }
    let consequence = consequence(preview, resource);
    div()
        .flex()
        .flex_col()
        .child(
            div()
                .mt(px(16.))
                .px(px(16.))
                .py(px(12.))
                .rounded(px(8.))
                .border_1()
                .border_color(Tokens::border())
                .bg(Tokens::card())
                .child(
                    div()
                        .flex()
                        .gap(px(6.))
                        .child(ui::status_badge(ui::Tone::Neutral, target.kind.clone()))
                        .child(
                            ui::outline_badge(target.cluster_context.clone())
                                .text_color(Palette::amber300()),
                        ),
                )
                .child(
                    ui::sm(target.name.clone())
                        .mt(px(8.))
                        .font_family(MONO)
                        .font_weight(FontWeight::SEMIBOLD)
                        .id("delete-target-name")
                        .test_support()
                        .aria_label(target.name.clone()),
                )
                .child(
                    div()
                        .mt(px(8.))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .children(rows),
                ),
        )
        .child(
            div()
                .mt(px(12.))
                .rounded(px(8.))
                .border_1()
                .border_color(Tokens::border())
                .bg(Tokens::muted().opacity(0.15))
                .child(
                    ui::medium(ui::xs("What happens"))
                        .px(px(12.))
                        .py(px(8.))
                        .border_b_1()
                        .border_color(Tokens::border()),
                )
                .child(
                    div()
                        .px(px(12.))
                        .py(px(8.))
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex()
                                .gap(px(8.))
                                .child(dot(Tokens::destructive()))
                                .child(ui::xs(format!(
                                    "The {} is removed from the cluster, with its dependents where Kubernetes applies them.",
                                    target.kind
                                ))),
                        )
                        .child(
                            div()
                                .flex()
                                .gap(px(8.))
                                .child(dot(Palette::amber400()))
                                .child(
                                    ui::xs(consequence.clone())
                                        .id("delete-consequence")
                                        .test_support()
                                        .aria_label(consequence),
                                ),
                        ),
                ),
        )
}
