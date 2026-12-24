//! The "Flux operations" section, which is the Actions tab of a Flux object: what the last request
//! did, then the operations with the reason each one is blocked, or the open review in their place.

use super::super::Inspector;
use super::super::controls::{Variant, button};
use super::super::detail::ResourceDetail;
use super::model;
use super::review::{alert, note, step};
use super::state::{Answer, FluxOperations, Step};
use crate::targets::TestSupportExt;
use crate::theme::{Palette, Tokens};
use crate::ui::{self, Tone};
use gpui_kit::base::A11yDisabledExt;
use gpui_kit::{AnyElement, Context, Div, SharedString, div, prelude::*, px};
use kubecove_lib::models::{FluxOperationAvailability, FluxOperationState};

const LOADING: &str = "Reading what Flux allows";

impl Inspector {
    /// The section, or `None` for an object that is not one of Flux's own.
    pub(in crate::inspector) fn flux_operations_section(
        &self,
        detail: &ResourceDetail,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let flux = detail.flux_operations.as_ref()?;
        let query = &flux.state;
        let loading = self.loading.phase("flux-operations", query.pending());
        let state = query.data().filter(|_| loading.ready());
        let key = flux.key();
        let mut section = div()
            .id("flux-operations")
            .test_support()
            .aria_label("Flux operations")
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(header(state));
        if loading.shown() {
            section = section.child(note("flux-operations-loading", LOADING.into()));
        } else if loading.ready()
            && let Some(error) = query.failure().or(query.refresh_error())
        {
            let text = format!("Flux operations could not be read. {}", error.message);
            section = section.child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(8.))
                    .child(alert("flux-operations-error", text))
                    .child(retry_button(query.fetching(), cx)),
            );
        }
        // The review has the section to itself, as the web shows it in a dialog.
        if let Some(review) = step(self, flux, cx) {
            return Some(section.child(review).into_any_element());
        }
        // An earlier result would read as the result of the request that is being sent.
        if self.flux_submitting(&key).is_none() {
            section = section
                .children(self.flux_answer(&key).map(|lost| {
                    // A report can find a request whose answer was lost.
                    let found = lost.unconfirmed && self.recovery_stored(&key);
                    answer(lost, found)
                }))
                .children(self.recovery_panel(&key, cx));
        }
        Some(
            section
                .children(state.map(|state| self.flux_operation_rows(flux, state, cx)))
                .into_any_element(),
        )
    }

    fn flux_operation_rows(
        &self,
        flux: &FluxOperations,
        state: &FluxOperationState,
        cx: &mut Context<Self>,
    ) -> Div {
        let body = div().flex().flex_col();
        if let Some(reason) = &state.unsupported_reason {
            return body.child(note("flux-unsupported", reason.clone()));
        }
        let key = flux.key();
        let source = model::is_source(&flux.target);
        let submitting = self.flux_submitting(&key);
        // The last request may have been stored, so its state has to be read before another one.
        let locked = submitting.is_some()
            || flux.checking()
            || flux.state.refresh_error().is_some()
            || self.recovery_unconfirmed(&key);
        let progress = match &flux.step {
            _ if submitting.is_some() => Some("Sending the request"),
            Step::Checking { .. } => Some("Checking this object with the API server"),
            _ => None,
        };
        body.children(progress.map(|text| note("flux-progress", text.into())))
            .children(rows(&model::listed(state), source, locked, cx))
    }
}

fn header(state: Option<&FluxOperationState>) -> Div {
    let badge = state
        .filter(|state| state.unsupported_reason.is_none())
        .map(|state| {
            let (tone, label) = if state.suspended {
                (Tone::Warning, "Suspended")
            } else {
                (Tone::Neutral, "Active")
            };
            ui::status_badge(tone, label)
                .id("flux-status")
                .test_support()
                .aria_label(label)
        });
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(8.))
        .pb(px(12.))
        .border_b_1()
        .border_color(Tokens::border())
        .child(ui::semibold(ui::muted(ui::caps("Flux operations", 12.))))
        .children(badge)
}

/// What Kubernetes answered. `recovery_panel` below it says what Flux did.
fn answer(answer: &Answer, found: bool) -> impl IntoElement + use<> {
    let message = if found { model::FOUND } else { &answer.message };
    let unobserved = answer.unobserved.as_deref().map(model::unobserved);
    let (title, border, background) = if answer.unconfirmed && !found {
        (
            "Request unconfirmed",
            Palette::amber500(0.35),
            Palette::amber500(0.05),
        )
    } else {
        (
            "Request accepted",
            Tokens::border(),
            Tokens::background().opacity(0.7),
        )
    };
    div()
        .id("flux-submission")
        .test_support()
        .role(gpui_kit::Role::Status)
        .aria_label(title)
        .aria_description(message.to_owned())
        .flex()
        .flex_col()
        .gap(px(4.))
        .p(px(12.))
        .rounded(px(8.))
        .border_1()
        .border_color(border)
        .bg(background)
        .child(ui::semibold(ui::xs(title)))
        .child(ui::xs(message.to_owned()).w_full().min_w_0())
        .children(unobserved.map(|text| {
            ui::xs(text.clone())
                .w_full()
                .min_w_0()
                .id("flux-submission-unobserved")
                .test_support()
                .aria_label(text)
        }))
}

fn rows(
    items: &[&FluxOperationAvailability],
    source: bool,
    locked: bool,
    cx: &mut Context<Inspector>,
) -> Vec<AnyElement> {
    let last = items.len().saturating_sub(1);
    items
        .iter()
        .enumerate()
        .map(|(index, item)| row(item, source, locked, index < last, cx).into_any_element())
        .collect()
}

fn row(
    item: &FluxOperationAvailability,
    source: bool,
    locked: bool,
    divided: bool,
    cx: &mut Context<Inspector>,
) -> impl IntoElement + use<> {
    let operation = item.operation;
    let text = model::text(operation, source);
    let blocked = model::blocked(item);
    let line = SharedString::from(blocked.unwrap_or(text.description).to_owned());
    let disabled = locked || !item.available;
    let review = button(Variant::Outline, 24., disabled)
        .id(SharedString::from(format!("flux-review:{}", text.id)))
        .test_support()
        .role(gpui_kit::Role::Button)
        .aria_label(format!("Review {}", text.label))
        .aria_description(line.clone())
        .child("Review")
        .when(!disabled, |button| {
            button.on_click(
                cx.listener(move |this, _, _, cx| this.review_flux_operation(operation, cx)),
            )
        })
        .a11y_disabled(disabled);
    div()
        .id(SharedString::from(format!("flux-operation:{}", text.id)))
        .test_support()
        .aria_label(text.label)
        .aria_description(line.clone())
        .flex()
        .items_start()
        .justify_between()
        .gap(px(12.))
        .py(px(12.))
        .pl(px(4.))
        .when(divided, |row| {
            row.border_b_1().border_color(Tokens::border())
        })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(ui::medium(ui::sm(text.label)))
                .child(
                    div()
                        .mt(px(4.))
                        .flex()
                        .items_start()
                        .gap(px(4.))
                        .when(blocked.is_some(), |row| {
                            row.child(
                                ui::icon("lock-keyhole", 14., Tokens::muted_foreground())
                                    .mt(px(2.)),
                            )
                        })
                        .child(ui::muted(ui::xs(line)).flex_1().min_w_0()),
                ),
        )
        .child(review)
}

fn retry_button(fetching: bool, cx: &mut Context<Inspector>) -> impl IntoElement + use<> {
    button(Variant::Outline, 24., fetching)
        .id("flux-operations-retry")
        .test_support()
        .role(gpui_kit::Role::Button)
        .aria_label("Retry")
        .child("Retry")
        .when(!fetching, |button| {
            button.on_click(cx.listener(|this, _, _, cx| this.load_flux_operations(cx)))
        })
        .a11y_disabled(fetching)
}
