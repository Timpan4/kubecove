//! "Fleet contexts": one card for each context, with its facts, what could not be read and how it
//! differs from the baseline.

use super::model::{self, Grouping, Slot};
use super::parts;
use crate::control_motion;
use crate::inspector::{Inspector, controls};
use crate::targets::TestSupportExt;
use crate::theme::{Palette, Tokens};
use crate::ui;
use gpui_kit::{AnyElement, Context, Div, Role, SharedString, div, prelude::*, px};
use kubecove_lib::models::{FleetContextReport, FleetDifferenceState, compare_fleet};

impl Inspector {
    pub(super) fn fleet_contexts_region(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let (complete, headline) = model::headline(&self.fleet.contexts);
        let color = if complete {
            Tokens::muted_foreground()
        } else {
            Palette::amber300()
        };
        let toolbar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(ui::muted(ui::xs("Group by")))
            .child(self.fleet_grouping(cx))
            .children(self.fleet_group_select())
            .child(ui::muted(ui::xs("Compare with")))
            .child(self.fleet_baseline_select());
        let unread = self
            .fleet
            .baseline
            .as_ref()
            .filter(|baseline| self.fleet.report(baseline).is_none());
        let body = parts::stack(12.)
            .child(parts::text("fleet-headline", headline, color))
            .child(toolbar)
            .children(unread.map(|baseline| {
                parts::text(
                    "fleet-baseline-unread",
                    format!("Nothing is compared, because the baseline {baseline} has no report."),
                    Palette::amber300(),
                )
            }))
            .children(self.fleet_context_groups(width, cx));
        parts::region("Fleet contexts", "Fleet contexts".into(), vec![], body)
    }

    /// `SegmentedControl` with the three groupings.
    fn fleet_grouping(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.fleet.grouping;
        let slide = control_motion::Slide::new();
        let selected = Grouping::ALL
            .iter()
            .position(|(grouping, _)| *grouping == active)
            .unwrap_or_default();
        div()
            .id("fleet-grouping")
            .test_support()
            .role(Role::Group)
            .aria_label("Group contexts")
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .p(px(2.))
            .rounded(px(10.))
            .bg(Tokens::background())
            .border_1()
            .border_color(Tokens::border().opacity(0.6))
            .child(controls::segment_pill(
                &slide,
                "segment-pill:fleet",
                selected,
            ))
            .children(Grouping::ALL.map(|(grouping, label)| {
                let on = grouping == active;
                let segment = div()
                    .id(SharedString::from(format!("fleet-group-by:{label}")))
                    .test_support()
                    .role(Role::Button)
                    .aria_label(label)
                    .aria_selected(on)
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .h(px(24.))
                    .px(px(8.))
                    .rounded(px(8.))
                    .child(ui::medium(ui::xs(label)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.fleet.grouping = grouping;
                        // The groups of the other label are not these.
                        this.fleet.shown_group = None;
                        cx.notify();
                    }));
                let segment = control_motion::eased(
                    SharedString::from(format!("segment:fleet:{label}")),
                    on,
                    move |on| controls::segment(segment, on),
                );
                slide.option(on, segment)
            }))
    }

    fn fleet_context_groups(&self, width: f32, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let shown = self.shown_fleet();
        let groups = self.fleet_groups();
        if groups.is_empty() {
            let cards = shown.iter().map(|slot| self.fleet_context(slot, cx));
            let cards = parts::cards(width, cards.collect())
                .id("fleet-context-list")
                .test_support()
                .role(Role::List)
                .aria_label("Contexts");
            return vec![cards.into_any_element()];
        }
        let mut sections = Vec::with_capacity(groups.len());
        for group in &groups {
            let cards: Vec<_> = shown
                .iter()
                .filter(|slot| group.contexts.contains(&slot.context))
                .map(|slot| self.fleet_context(slot, cx))
                .collect();
            if cards.is_empty() {
                continue;
            }
            let heading = format!("{} {}", group.label, group.contexts.len());
            sections.push(
                parts::stack(8.)
                    .child(
                        ui::semibold(ui::xs(heading.clone()))
                            .id(SharedString::from(format!("fleet-group:{}", group.key)))
                            .test_support()
                            .role(Role::Heading)
                            .aria_label(heading),
                    )
                    .child(
                        parts::cards(width, cards)
                            .id(SharedString::from(format!(
                                "fleet-group-list:{}",
                                group.key
                            )))
                            .test_support()
                            .role(Role::List)
                            .aria_label(group.label.clone()),
                    )
                    .into_any_element(),
            );
        }
        sections
    }

    fn fleet_context(&self, slot: &Slot<FleetContextReport>, cx: &mut Context<Self>) -> AnyElement {
        let context = &slot.context;
        let card = parts::card(
            format!("fleet-context:{context}"),
            format!("Context {context}"),
        );
        let card = card.child(self.fleet_context_header(slot, cx));
        let Some(report) = slot.report() else {
            let id = format!("fleet-context-state:{context}");
            return card
                .child(parts::no_report(id, context, slot.failure()))
                .into_any_element();
        };
        let reading_tls = self.reading_fleet_tls(slot);
        let labels = self.persisted.context_labels.get(context);
        card.child(parts::facts(
            &format!("fleet-fact:{context}"),
            model::context_facts(report, labels, reading_tls),
        ))
        .children(parts::gaps(
            &format!("fleet-gaps:{context}"),
            report.gaps.iter().map(|gap| gap.message.as_str()),
        ))
        .children(self.fleet_comparison(context, report))
        .children(self.exact_timestamp_seconds(&report.read_at).map(|time| {
            let read = if slot.fetching() {
                "Reading again. Last read"
            } else {
                "Read"
            };
            ui::muted(ui::xs(format!("{read} {time}")))
        }))
        .into_any_element()
    }

    fn fleet_context_header(&self, slot: &Slot<FleetContextReport>, cx: &mut Context<Self>) -> Div {
        let context = slot.context.clone();
        let baseline = self.fleet.baseline.as_ref() == Some(&context);
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                ui::medium(ui::sm(context.clone()))
                    .flex_1()
                    .min_w_0()
                    .truncate(),
            )
            .when(slot.fetching(), |header| {
                header.child(ui::spinner(12., Tokens::muted_foreground()))
            })
            .when(baseline, |header| {
                header.child(ui::outline_badge("Baseline"))
            })
            .child(
                parts::action(format!("fleet-labels:{context}"), Some("pencil"), "Labels")
                    .aria_label(format!("Edit labels of {context}"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.edit_fleet_labels(&context, window, cx);
                    })),
            )
    }

    /// The context against the baseline the user chose, when both have a report.
    fn fleet_comparison(&self, context: &str, report: &FleetContextReport) -> Option<AnyElement> {
        let name = self
            .fleet
            .baseline
            .as_deref()
            .filter(|baseline| *baseline != context)?;
        let baseline = self.fleet.report(name)?;
        let items = compare_fleet(baseline, report)
            .iter()
            .enumerate()
            .map(|(index, row)| {
                let line = model::comparison_line(row, baseline, report);
                let color = match row.state {
                    FleetDifferenceState::Same => Tokens::muted_foreground(),
                    FleetDifferenceState::Unknown => Palette::amber300(),
                    _ => Tokens::foreground(),
                };
                parts::item(format!("fleet-difference:{context}:{index}"), line.clone())
                    .child(ui::xs(line).text_color(color))
                    .into_any_element()
            })
            .collect();
        Some(parts::list(
            format!("fleet-comparison:{context}"),
            format!("Compared with {name}"),
            items,
        ))
    }
}
