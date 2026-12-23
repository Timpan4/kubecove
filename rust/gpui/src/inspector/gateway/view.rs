//! Draws the evidence as `GatewayInspection.svelte` does.

use super::super::Inspector;
use super::super::controls::{Variant, button};
use super::super::detail::ResourceDetail;
use super::super::friendly_error;
use super::super::request::Fetch;
use super::sections::{self, Card, Section};
use super::{Evidence, supported};
use crate::model::exact_timestamp;
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui::{self, Tone};
use gpui_kit::base::A11yDisabledExt;
use gpui_kit::{Context, Div, SharedString, div, prelude::*, px};
use kubecove_lib::models::{GatewayCondition, GatewayTarget, GatewayTone};

fn tone(tone: GatewayTone) -> Tone {
    match tone {
        GatewayTone::Success => Tone::Success,
        GatewayTone::Warning => Tone::Warning,
        GatewayTone::Error => Tone::Error,
        GatewayTone::Neutral => Tone::Neutral,
    }
}

fn column(gap: f32) -> Div {
    div().flex().flex_col().min_w_0().gap(px(gap))
}

fn message(
    id: &'static str,
    text: impl Into<SharedString>,
    color: gpui_kit::Hsla,
) -> impl IntoElement {
    let text = text.into();
    ui::xs(text.clone())
        .text_color(color)
        .id(id)
        .test_support()
        .aria_label(text)
}

fn condition(condition: &GatewayCondition) -> Div {
    div()
        .pt(px(8.))
        .border_t_1()
        .border_color(Tokens::border())
        .child(ui::semibold(ui::xs(sections::condition_title(condition))))
        .children(
            condition
                .message
                .clone()
                .map(|message| ui::muted(ui::xs(message))),
        )
        .child(ui::muted(ui::xs(sections::condition_detail(condition))))
}

/// Everything a card says, for assistive technology and the shared scenarios.
fn description(card: &Card) -> String {
    let mut lines = vec![card.verdict.text.clone()];
    lines.extend(
        card.rows
            .iter()
            .map(|row| format!("{}: {}", row.label, row.value)),
    );
    for condition in &card.conditions {
        lines.push(sections::condition_title(condition));
        lines.extend(condition.message.clone());
        lines.push(sections::condition_detail(condition));
    }
    lines.join("\n")
}

impl Inspector {
    /// The evidence panel, or `None` for a kind it does not cover.
    pub(in crate::inspector) fn gateway_panel(
        &self,
        detail: &ResourceDetail,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if !supported(&detail.data.summary) {
            return None;
        }
        let evidence = &detail.gateway.evidence;
        let phase = self.loading.phase("gateway-inspection", evidence.pending());
        let fetching = evidence.fetching();
        let refresh = button(Variant::Outline, 28., fetching)
            .id("gateway-refresh")
            .test_support()
            .role(gpui_kit::Role::Button)
            .aria_label("Refresh evidence")
            .track_focus(&detail.gateway.focus_handle("gateway-refresh", cx))
            .focus_visible(|style| style.border_color(Tokens::ring()))
            .child("Refresh evidence")
            .when(!fetching, |button| {
                button.on_click(cx.listener(|this, _, _, cx| this.read_gateway(cx)))
            })
            .a11y_disabled(fetching);
        let panel = column(12.)
            .p(px(12.))
            .rounded(px(8.))
            .border_1()
            .border_color(Tokens::border())
            .bg(Tokens::background().opacity(0.3))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(ui::caps("Gateway API evidence", 12.))
                    .child(refresh),
            );
        if !phase.ready() {
            return Some(panel.when(phase.shown(), |panel| {
                panel.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(ui::spinner(16., Tokens::muted_foreground()))
                        .child(message(
                            "gateway-loading",
                            "Reading Gateway API objects",
                            Tokens::muted_foreground(),
                        )),
                )
            }));
        }
        if let Some(error) = evidence.failure() {
            return Some(panel.child(self.friendly_failure(
                "gateway-error",
                Some(error.kind),
                &error.message,
                friendly_error::Context {
                    operation: Some(friendly_error::Operation::Details),
                    fallback_title: Some("Failed to read Gateway API objects"),
                    credential: error.credential.as_deref(),
                    ..Default::default()
                },
                None,
                cx,
            )));
        }
        let Some(data) = evidence.data() else {
            return Some(panel);
        };
        Some(self.gateway_evidence(panel, detail, data, cx))
    }

    fn gateway_evidence(
        &self,
        panel: Div,
        detail: &ResourceDetail,
        evidence: &Evidence,
        cx: &mut Context<Self>,
    ) -> Div {
        let muted = Tokens::muted_foreground();
        let inspection = &evidence.inspection;
        let stale = detail.gateway.evidence.refresh_error().map(|_| {
            message(
                "gateway-refresh-error",
                "Could not refresh this evidence. Showing the last successful read.",
                muted,
            )
        });
        if !inspection.installed {
            return panel.children(stale).child(message(
                "gateway-not-installed",
                format!(
                    "Not installed. This cluster does not serve {} in gateway.networking.k8s.io.",
                    inspection.kind
                ),
                Tokens::foreground(),
            ));
        }
        let shown_uid = detail
            .data
            .summary
            .uid
            .as_deref()
            .or_else(|| detail.data.metadata["uid"].as_str());
        let replaced =
            matches!((&inspection.uid, shown_uid), (Some(read), Some(shown)) if read != shown);
        let timezone = self.persisted.preferences.timestamp_timezone;
        let header = format!(
            "{} · Generation {} · Read {}",
            inspection
                .api_version
                .as_deref()
                .unwrap_or("Unknown version"),
            inspection
                .generation
                .map_or("unknown".to_owned(), |generation| generation.to_string()),
            exact_timestamp(&inspection.read_at, timezone)
                .unwrap_or_else(|| inspection.read_at.clone()),
        );
        let sections: Vec<_> = evidence
            .sections
            .iter()
            .enumerate()
            .map(|(index, section)| self.gateway_section(detail, index, section, cx))
            .collect();
        panel
            .children(stale)
            .when(replaced, |panel| {
                panel.child(message(
                    "gateway-replaced",
                    "This evidence is for a replacement object with a different UID.",
                    Tokens::destructive(),
                ))
            })
            .child(message("gateway-identity", header, muted))
            .children(sections)
            .child(message(
                "gateway-reachability",
                "Reachability is not tested. Accepted status and ready endpoints do not prove that requests reach a backend.",
                muted,
            ))
    }

    fn gateway_section(
        &self,
        detail: &ResourceDetail,
        index: usize,
        section: &Section,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let cards: Vec<_> = section
            .cards
            .iter()
            .enumerate()
            .map(|(card_index, card)| {
                self.gateway_card(detail, &format!("{index}:{card_index}"), card, cx)
            })
            .collect();
        column(8.)
            .id(SharedString::from(format!("gateway-section:{index}")))
            .test_support()
            .aria_label(section.title.clone())
            .aria_description(section.notes.join("\n"))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_x(px(4.))
                    .child(ui::semibold(ui::xs(section.title.clone())))
                    .child(ui::muted(ui::xs(section.source))),
            )
            .children(section.notes.iter().map(|note| ui::xs(note.clone())))
            .children(cards)
    }

    fn gateway_card(
        &self,
        detail: &ResourceDetail,
        key: &str,
        card: &Card,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let rows = card.rows.iter().map(|row| {
            div()
                .flex()
                .gap(px(12.))
                .child(ui::muted(ui::xs(row.label.clone())).w(px(112.)).flex_none())
                .child(ui::xs(row.value.clone()).flex_1().min_w_0())
        });
        // A refresh can move cards, so the title names one. The UID ends a failure
        // once a refresh finds the replacement.
        let buttons: Vec<_> = card
            .similar
            .iter()
            .chain(&card.next)
            .map(|target| {
                let name = sections::target_name(target);
                let uid = target.uid.as_deref().unwrap_or_default();
                format!("{}:{name}:{uid}", card.title)
            })
            .collect();
        let failure = match &detail.gateway.opening {
            Fetch::Failed(failure) if buttons.contains(&failure.button) => Some(message(
                "gateway-open-error",
                failure.text.clone(),
                Tokens::destructive(),
            )),
            _ => None,
        };
        let mut similar: Vec<_> = buttons
            .into_iter()
            .zip(card.similar.iter().chain(&card.next))
            .enumerate()
            .map(|(index, (button, target))| {
                let id = format!("gateway-open:{key}:{index}:{button}");
                self.gateway_open_button(detail, id, button, target, cx)
            })
            .collect();
        let next = similar.split_off(card.similar.len());
        let button_row = || div().flex().flex_wrap().items_center().gap(px(8.));
        column(8.)
            .p(px(12.))
            .rounded(px(8.))
            .border_1()
            .border_color(Tokens::border())
            .bg(Tokens::background().opacity(0.7))
            .id(SharedString::from(format!("gateway-card:{key}")))
            .test_support()
            .aria_label(card.title.clone())
            .aria_description(description(card))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(ui::semibold(ui::xs(card.title.clone())).min_w_0())
                    .child(
                        ui::status_badge(tone(card.verdict.tone), card.verdict.text.clone())
                            .max_w_full(),
                    ),
            )
            .when(!card.rows.is_empty(), |view| {
                view.child(column(4.).children(rows))
            })
            .children(card.conditions.iter().map(condition))
            // Above the buttons it takes the place of the clicked one, so it is in view.
            .children(failure)
            .when(!similar.is_empty(), |view| {
                view.child(
                    button_row()
                        .child(ui::muted(ui::xs("Similar objects:")))
                        .children(similar),
                )
            })
            .when(!next.is_empty(), |view| {
                view.child(button_row().children(next))
            })
    }

    fn gateway_open_button(
        &self,
        detail: &ResourceDetail,
        id: String,
        failure_key: String,
        target: &GatewayTarget,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let label = format!("Open {}", sections::target_name(target));
        let disabled = detail.gateway.opening.loading();
        let focus = detail.gateway.focus_handle(&id, cx);
        let target = target.clone();
        button(Variant::Outline, 28., disabled)
            .h_auto()
            .min_h(px(28.))
            .max_w_full()
            .whitespace_normal()
            .id(SharedString::from(id))
            .test_support()
            .role(gpui_kit::Role::Button)
            .aria_label(label.clone())
            .track_focus(&focus)
            .focus_visible(|style| style.border_color(Tokens::ring()))
            .child(div().min_w_0().child(label))
            .when(!disabled, |button| {
                button.on_click(cx.listener(move |this, _, window, cx| {
                    this.open_gateway_target(failure_key.clone(), target.clone(), window, cx)
                }))
            })
            .a11y_disabled(disabled)
    }
}
