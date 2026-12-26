//! "API compatibility": what a Kubernetes version changes for each context. Nothing is read before
//! the user asks for it.

use super::model::Slot;
use super::{api_model, parts, rows};
use crate::inspector::Inspector;
use crate::targets::TestSupportExt;
use crate::theme::{MONO, Palette, Tokens};
use crate::ui::{self, Tone};
use gpui_kit::component::input::Input;
use gpui_kit::{AnyElement, Context, Role, SharedString, div, prelude::*, px};
use kubecove_lib::models::{FleetApi, FleetApiChange, FleetApiEvidence, FleetApiReport};

const EVIDENCE: &str =
    "A served API version or a stored object is no evidence of use, and evidence can be old.";

impl Inspector {
    pub(super) fn fleet_apis_region(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let form = div()
            .flex()
            .flex_wrap()
            .items_end()
            .gap(px(8.))
            .child(
                parts::stack(4.)
                    .child(ui::medium(ui::xs("Target version")))
                    .w(px(160.))
                    .max_w_full()
                    .child(
                        Input::new(&self.fleet.target_version)
                            .id("fleet-target-version")
                            .aria_label("Target version")
                            .h(px(28.))
                            .text_xs(),
                    ),
            )
            .child(
                parts::action("fleet-check-apis", None, "Check API versions")
                    .h(px(28.))
                    .on_click(cx.listener(|this, _, _, cx| this.check_fleet_apis(cx))),
            );
        let introduction = if self.fleet.apis.is_some() {
            EVIDENCE.to_owned()
        } else {
            format!("Nothing is read before you check. {EVIDENCE}")
        };
        let mut body = parts::stack(12.).child(form).child(parts::text(
            "fleet-apis-introduction",
            introduction,
            Tokens::muted_foreground(),
        ));
        if let Some(check) = &self.fleet.apis {
            let shown = self.shown_fleet();
            let slots = check
                .contexts
                .iter()
                .filter(|slot| shown.iter().any(|shown| shown.context == slot.context));
            for slot in slots {
                body = body.child(fleet_api_context(slot, width, cx));
            }
        }
        parts::region(
            "API compatibility",
            "API compatibility".into(),
            vec![],
            body,
        )
    }
}

fn fleet_api_context(
    slot: &Slot<FleetApiReport>,
    width: f32,
    cx: &mut Context<Inspector>,
) -> AnyElement {
    let context = &slot.context;
    let group = parts::stack(8.)
        .id(SharedString::from(format!("fleet-apis:{context}")))
        .test_support()
        .role(Role::Group)
        .aria_label(format!("API versions of {context}"))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(ui::medium(ui::sm(context.clone())).min_w_0().truncate())
                .when(slot.fetching(), |header| {
                    header.child(ui::spinner(12., Tokens::muted_foreground()))
                }),
        );
    let summary = format!("fleet-api-summary:{context}");
    let Some(report) = slot.report() else {
        return group
            .child(parts::no_report(summary, context, slot.failure()))
            .into_any_element();
    };
    let mut cards = Vec::with_capacity(report.apis.len());
    for api in &report.apis {
        cards.push(fleet_api(context, api, &report.target_version, cx));
    }
    group
        .child(parts::text(
            summary,
            api_model::api_summary(report),
            Tokens::foreground(),
        ))
        .children(api_model::table_note(report).map(|note| {
            parts::text(
                format!("fleet-api-table:{context}"),
                note,
                Palette::amber300(),
            )
        }))
        .children(parts::gaps(
            &format!("fleet-api-gaps:{context}"),
            report.gaps.iter().map(|gap| gap.message.as_str()),
        ))
        .child(parts::cards(width, cards))
        .into_any_element()
}

fn fleet_api(
    context: &str,
    api: &FleetApi,
    target: &str,
    cx: &mut Context<Inspector>,
) -> AnyElement {
    let name = format!("{} {}", api.api_version, api.kind);
    let key = format!("{context}:{name}");
    let (tone, change) = match api.change {
        FleetApiChange::Removed => (Tone::Error, "Removed"),
        FleetApiChange::Deprecated => (Tone::Warning, "Deprecated"),
    };
    let mut evidence = Vec::with_capacity(api.evidence.len());
    for (index, entry) in api.evidence.iter().enumerate() {
        evidence.push(fleet_evidence(format!("{key}:{index}"), entry, cx));
    }
    parts::card(format!("fleet-api:{key}"), format!("{name} on {context}"))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .child(ui::xs(name).font_family(MONO).min_w_0())
                .child(ui::status_badge(tone, change)),
        )
        .child(parts::facts(
            &format!("fleet-api-fact:{key}"),
            api_model::api_facts(api, target),
        ))
        .when(!evidence.is_empty(), |card| {
            card.child(parts::list(
                format!("fleet-evidence:{key}"),
                "Evidence of use".into(),
                evidence,
            ))
        })
        .children(api_model::evidence_note(api).map(|note| {
            parts::text(
                format!("fleet-evidence-note:{key}"),
                note,
                Tokens::muted_foreground(),
            )
        }))
        .into_any_element()
}

fn fleet_evidence(
    key: String,
    evidence: &FleetApiEvidence,
    cx: &mut Context<Inspector>,
) -> AnyElement {
    let line = api_model::evidence_line(evidence);
    let object = evidence.object.clone();
    parts::item(format!("fleet-evidence-line:{key}"), line.clone())
        .child(
            div()
                .id(SharedString::from(format!("fleet-evidence-open:{key}")))
                .test_support()
                .role(Role::Button)
                .aria_label(format!("Open {}", rows::object_title(&object)))
                .cursor_pointer()
                .min_w_0()
                .px(px(4.))
                .py(px(2.))
                .rounded(px(4.))
                .hover(|row| row.bg(Tokens::muted().opacity(0.4)))
                .child(ui::xs(line))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_fleet_object(&object, window, cx);
                })),
        )
        .into_any_element()
}
