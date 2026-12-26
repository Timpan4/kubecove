//! The review dialog of one container file transfer: the exact target, what the copy does, what to
//! weigh first, and one button that names it.

use super::super::Inspector;
use super::super::controls::{Variant, button};
use super::super::detail::Detail;
use super::super::launcher_form::check_row;
use super::state::{Review, Stage, Step};
use super::{model, view};
use crate::targets::TestSupportExt;
use crate::theme::{Palette, Tokens};
use crate::ui;
use gpui_kit::base::A11yDisabledExt;
use gpui_kit::component::WindowExt;
use gpui_kit::{AnyElement, Context, Div, Entity, SharedString, Window, div, prelude::*, px};
use kubecove_lib::models::{ContainerTransferDirection, ContainerTransferReview};

fn text_line(id: SharedString, text: String) -> impl IntoElement {
    ui::xs(text.clone())
        .w_full()
        .min_w_0()
        .id(id)
        .test_support()
        .aria_label(text)
}

fn fact(label: &'static str, value: String) -> AnyElement {
    div()
        .id(SharedString::from(format!("container-review-fact:{label}")))
        .test_support()
        .aria_label(format!("{label}: {value}"))
        .flex()
        .gap(px(12.))
        .child(ui::muted(ui::xs(label)).w(px(96.)).flex_none())
        // A path or a digest has no spaces to wrap at, so it gets the whole width.
        .child(ui::xs(value).flex_1().min_w_0())
        .into_any_element()
}

fn warnings(texts: &[String]) -> AnyElement {
    let lines = texts.iter().enumerate().map(|(index, text)| {
        text_line(
            format!("container-review-warning:{index}").into(),
            text.clone(),
        )
    });
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .w_full()
        .p(px(12.))
        .rounded(px(8.))
        .border_1()
        .border_color(Palette::amber500(0.35))
        .bg(Palette::amber500(0.05))
        .children(lines)
        .into_any_element()
}

/// The consent to replace the file. A change asks Rust for a new review.
fn overwrite(review: &Review, busy: bool, entity: &Entity<Inspector>) -> AnyElement {
    let entity = entity.clone();
    check_row(
        "container-review-overwrite".into(),
        "Replace the existing file",
        review.request.overwrite,
        busy,
    )
    .role(gpui_kit::Role::CheckBox)
    .when(!busy, |row| {
        row.on_click(move |_, window, cx| {
            entity.update(cx, |this, cx| this.toggle_container_overwrite(window, cx));
        })
    })
    .into_any_element()
}

fn checked(
    open: &Review,
    review: &ContainerTransferReview,
    busy: bool,
    problem: Option<&str>,
    entity: &Entity<Inspector>,
) -> Vec<AnyElement> {
    let mut children = vec![
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .p(px(12.))
            .rounded(px(8.))
            .border_1()
            .border_color(Tokens::border())
            .children(
                model::facts(review)
                    .into_iter()
                    .map(|(label, value)| fact(label, value)),
            )
            .into_any_element(),
    ];
    if !review.warnings.is_empty() {
        children.push(warnings(&review.warnings));
    }
    if review.existing.is_some() {
        children.push(overwrite(open, busy, entity));
    }
    children.extend(problem.map(|text| {
        view::alert(
            "container-review-problem",
            "Could not open the save dialog".to_owned(),
            text.to_owned(),
        )
        .into_any_element()
    }));
    children
}

fn confirm_button(
    review: &ContainerTransferReview,
    busy: bool,
    entity: &Entity<Inspector>,
) -> impl IntoElement + use<> {
    let label = model::confirm_label(review);
    let disabled = busy || review.review_id.is_none();
    let entity = entity.clone();
    let variant = if review.existing.is_some() {
        Variant::Destructive
    } else {
        Variant::Default
    };
    button(variant, 28., disabled)
        .id("container-review-confirm")
        .test_support()
        .role(gpui_kit::Role::Button)
        .aria_label(label)
        .child(label)
        .when(!disabled, |button| {
            button.on_click(move |_, window, cx| {
                entity.update(cx, |this, cx| this.confirm_container_review(window, cx));
            })
        })
        .a11y_disabled(disabled)
}

fn body(open: &Review, entity: &Entity<Inspector>) -> Div {
    let mut confirm = None;
    let effect: &str = match &open.stage {
        Stage::Checking { .. } => "Nothing is copied until you confirm.",
        Stage::Refused(_) => "This transfer could not be reviewed. Nothing was copied.",
        Stage::Ready { review, .. } => &review.effect,
    };
    let context = format!("Context: {}", open.request.target.cluster_context);
    let children = match &open.stage {
        Stage::Checking { .. } => {
            let text = match open.request.direction {
                ContainerTransferDirection::Download => "Checking the container".to_owned(),
                ContainerTransferDirection::Upload => {
                    format!("Checking {} and the container", open.file_name)
                }
            };
            vec![view::busy("container-review-checking", text).into_any_element()]
        }
        Stage::Refused(message) => vec![
            view::alert(
                "container-review-error",
                open.file_name.clone(),
                message.clone(),
            )
            .into_any_element(),
        ],
        Stage::Ready {
            review,
            work,
            problem,
        } => {
            let busy = work.is_some();
            confirm = Some(confirm_button(review, busy, entity));
            checked(open, review, busy, problem.as_deref(), entity)
        }
    };
    let close = entity.clone();
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(text_line(
            "container-review-effect".into(),
            effect.to_owned(),
        ))
        .child(text_line("container-review-context".into(), context))
        .children(children)
        .child(
            div()
                .flex()
                .flex_wrap()
                .justify_end()
                .gap(px(8.))
                .child(
                    button(Variant::Outline, 28., false)
                        .id("container-review-cancel")
                        .test_support()
                        .role(gpui_kit::Role::Button)
                        .aria_label("Cancel")
                        .child("Cancel")
                        .on_click(move |_, window, cx| {
                            close.update(cx, |this, cx| this.close_container_review(window, cx));
                        }),
                )
                .children(confirm),
        )
}

impl Inspector {
    /// The dialog reads the review from the inspector each time it renders, so review changes
    /// call `window.refresh()`.
    pub(super) fn open_container_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let entity = cx.entity();
        window.open_dialog(cx, move |dialog, _, cx| {
            // Keep closing immediate even after the review state has been cleared.
            let dialog = dialog.entrance(gpui_kit::component::dialog::DialogEntrance::None);
            let Detail::Ready(detail) = &entity.read(cx).detail else {
                return dialog;
            };
            let Some(files) = &detail.container_files else {
                return dialog;
            };
            let Step::Review(review) = &files.step else {
                return dialog;
            };
            let title = format!(
                "Review {} of {}",
                model::direction(review.request.direction),
                review.file_name
            );
            let close = entity.clone();
            dialog
                .w(px(640.))
                .title(
                    ui::semibold(ui::text(title.clone(), 16., 24.))
                        .id("container-review-title")
                        .test_support()
                        .aria_label(title),
                )
                // The dialog binds Enter to its own OK, which would close the review without an
                // answer. Enter only presses the focused button.
                .on_ok(|_, _, _| false)
                .on_close(move |_, window, cx| {
                    close.update(cx, |this, cx| this.close_container_review(window, cx));
                })
                .child(body(review, &entity))
        });
    }
}
