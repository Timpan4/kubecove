//! Details tab of the resource detail panel, mirroring `DetailsTab.svelte`
//! and `HealthAssessmentBadge.svelte`. The rest of the inspector uses
//! `details_tab` and the `MetadataDisclosure` state it keeps on the detail.

mod composition;
mod containers;
mod diagnosis;
mod flux_automation;
mod image_pull;
mod metadata;
mod request_path;
mod status;

pub(super) use composition::{
    ControlFocus, Evidence, SectionAnchors, SectionId, evidence_disclosure, section_link,
};
pub(super) use diagnosis::{DiagnosisState, capacity_cards};
pub(super) use metadata::MetadataDisclosure;
pub(super) use request_path::can_follow;

use super::Inspector;
use super::detail::ResourceDetail;
use super::loading::LoadingDelays;
use super::timeline::{incident_signals, timeline};
use crate::model::health_source;
use crate::preferences::TimestampTimezone;
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui::{self, Tone};
use gpui_kit::{AnyElement, Context, Div, SharedString, div, prelude::*, px};
use kubecove_lib::models::{HealthAssessmentCompleteness, ResourceDetailSection};

/// `grid grid-cols-[7rem_minmax(0,1fr)] gap-2 py-1.5`; `metadata_card` adds the row borders.
pub(super) fn row(label: &str, value: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .py(px(6.))
        .child(ui::muted(ui::xs(label.to_owned())).w(px(112.)).flex_none())
        .child(div().flex().flex_1().min_w_0().child(value))
}

pub(super) fn value(text: impl Into<SharedString>) -> Div {
    ui::semibold(ui::xs(text)).truncate()
}

/// `rounded-md border bg-background/70 p-3` with a muted `mb-2` title.
pub(super) fn metadata_card(title: &str, rows: Vec<Div>) -> Div {
    div()
        .p(px(12.))
        .rounded(px(8.))
        .border_1()
        .border_color(Tokens::border())
        .bg(Tokens::evidence())
        .child(
            ui::muted(ui::semibold(ui::xs(title.to_owned())))
                .mb(px(8.))
                .id(format!("metadata-card:{title}"))
                .test_support()
                .aria_label(title.to_owned()),
        )
        .children({
            // `border-b last:border-b-0`
            let last = rows.len().saturating_sub(1);
            rows.into_iter().enumerate().map(move |(index, row)| {
                row.when(index < last, |row| {
                    row.border_b_1().border_color(Tokens::border())
                })
            })
        })
}

/// Incident summary from `DetailsTab.svelte`; the signal cards are in `timeline`.
fn incident_summary(
    detail: &ResourceDetail,
    evidence: &Evidence,
    timezone: TimestampTimezone,
    loading: &LoadingDelays,
) -> Div {
    let summary = &detail.data.summary;
    let resource_label = format!("{}/{}", summary.kind, summary.name);
    let inventory = super::table_status::inventory_status(summary);
    div()
        .p(px(12.))
        .rounded(px(8.))
        .border_1()
        .border_color(Tokens::primary().opacity(0.3))
        .bg(Tokens::primary().opacity(0.05))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_start()
                .justify_between()
                .gap(px(8.))
                .child(
                    div()
                        .min_w_0()
                        .child(ui::muted(ui::caps("Incident summary", 12.)))
                        .child(
                            ui::semibold(ui::sm(resource_label.clone()))
                                .id("detail-incident-summary")
                                .test_support()
                                .aria_label(format!("Incident summary for {resource_label}"))
                                .mt(px(4.)),
                        )
                        .children(inventory.map(|status| {
                            ui::xs(status.to_owned())
                                .id("detail-inventory-status")
                                .test_support()
                                .aria_label(status.to_owned())
                                .mt(px(4.))
                        })),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .justify_end()
                        .gap(px(6.))
                        // Inventory facts are too long for a badge, which does not wrap.
                        .when_some(
                            summary.status.clone().filter(|_| inventory.is_none()),
                            |row, status| row.child(ui::status_badge(Tone::Neutral, status)),
                        )
                        .when_some(summary.ready.clone(), |row, ready| {
                            row.child(ui::status_badge(Tone::Neutral, format!("Ready {ready}")))
                        })
                        .when(summary.restarts.unwrap_or(0) > 0, |row| {
                            row.child(ui::status_badge(
                                Tone::Warning,
                                format!("Restarts {}", summary.restarts.unwrap_or(0)),
                            ))
                        }),
                ),
        )
        .child(incident_signals(detail, evidence, timezone, loading))
}

fn evidence_card((index, section): (usize, &ResourceDetailSection)) -> Div {
    let rows = section
        .rows
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let label = ui::muted(ui::xs(item.label.clone()))
                .w(px(112.))
                .flex_none()
                .id(format!("evidence-label:{index}:{i}"))
                .test_support()
                .aria_label(item.label.clone());
            let value = ui::semibold(ui::xs(item.value.clone()))
                .flex_1()
                .min_w_0()
                .id(format!("evidence-value:{index}:{i}"))
                .test_support()
                .aria_label(item.value.clone());
            div()
                .flex()
                .gap(px(8.))
                .py(px(6.))
                .child(label)
                .child(value)
        })
        .collect();
    metadata_card(&section.title, rows)
}

/// One section where the order puts it, or `None` when it has nothing to show for this object.
fn section(
    inspector: &Inspector,
    detail: &ResourceDetail,
    evidence: &Evidence,
    id: SectionId,
    width: f32,
    stacked: bool,
    cx: &mut Context<Inspector>,
) -> Option<AnyElement> {
    let timezone = inspector.persisted.preferences.timestamp_timezone;
    let loading = &inspector.loading;
    let content = match id {
        SectionId::Storage => super::storage::section(detail, loading, timezone, cx)?,
        SectionId::ImagePull => {
            image_pull::image_pull_section(&evidence.image_pull)?.into_any_element()
        }
        SectionId::Diagnosis => {
            diagnosis::section(detail, timezone, loading, cx)?.into_any_element()
        }
        SectionId::Rollout => {
            let rollout = detail.rollout.as_ref();
            let slot = super::rollout::RolloutSlot::Detail;
            let card = Inspector::rollout_card(slot, rollout, Some(evidence), timezone, cx);
            let changes = Inspector::observed_changes(rollout, timezone, cx);
            if card.is_none() && changes.is_none() {
                return None;
            }
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .children(card)
                .children(changes)
                .into_any_element()
        }
        SectionId::RequestPath => {
            request_path::section(detail, timezone, loading, cx)?.into_any_element()
        }
        SectionId::Gateway => inspector.gateway_panel(detail, cx)?.into_any_element(),
        SectionId::Automation => {
            flux_automation::section(detail, timezone, loading, cx)?.into_any_element()
        }
        SectionId::Delivery => inspector.delivery_section(detail, evidence, stacked, cx)?,
        SectionId::Profile => inspector.profile_section(detail, stacked, cx)?,
        SectionId::Consumers => inspector.consumers_section(detail, cx)?,
        SectionId::Capacity => inspector.capacity_chain_section(detail, cx)?,
        SectionId::MetricHistory => inspector.metric_history_section(detail, cx)?,
        SectionId::WorkloadCost => inspector.workload_cost_section(detail, cx)?,
        SectionId::DebugContainers => inspector.debug_containers_section(detail, cx)?,
        SectionId::ContainerFiles => inspector.container_files_section(detail, width, cx)?,
    };
    Some(composition::anchored(detail, id, content).into_any_element())
}

/// `width`: the detail pane's width. `stacked`: the panel is too narrow for two columns of
/// delivery facts.
pub(super) fn details_tab(
    inspector: &Inspector,
    detail: &ResourceDetail,
    width: f32,
    stacked: bool,
    cx: &mut Context<Inspector>,
) -> Div {
    let timezone = inspector.persisted.preferences.timestamp_timezone;
    let loading = &inspector.loading;
    let summary = &detail.data.summary;
    let source = health_source(&summary.health_assessment.winning_sources);
    // One wrapping badge row (the `HealthAssessmentBadge` group and its closed
    // `<details>` are flex items), the incident summary, then the metadata section.
    let fact_badge = |id: &'static str, tone: Tone, text: String| {
        ui::resource_fact(tone, text.clone())
            .id(id)
            .test_support()
            .aria_label(text)
    };
    let timeline = timeline(detail, &inspector.timeline, timezone, cx);
    let evidence = Evidence::new(detail);
    let (problems, rest) = evidence.order();
    let mut sections = Vec::new();
    for id in problems {
        sections.extend(section(
            inspector, detail, &evidence, id, width, stacked, cx,
        ));
    }
    sections.push(
        div()
            .id("details-section:Incident summary")
            .test_support()
            .child(incident_summary(detail, &evidence, timezone, loading))
            .into_any_element(),
    );
    for id in rest {
        sections.extend(section(
            inspector, detail, &evidence, id, width, stacked, cx,
        ));
    }
    let column = div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_start()
                .gap(px(8.))
                .child(ui::resource_fact(Tone::Neutral, summary.kind.clone()))
                .child(ui::resource_fact(
                    Tone::Neutral,
                    summary.namespace.clone().unwrap_or("cluster".into()),
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .min_w_0()
                        .child(super::surface::health_state_badge(
                            summary.health_assessment.state,
                        ))
                        .when(
                            summary.health_assessment.completeness
                                == HealthAssessmentCompleteness::Partial,
                            |row| row.child(crate::design::partial()),
                        )
                        .child(
                            ui::muted(ui::text(
                                format!("Source: {source}"),
                                crate::design::tokens::LABEL,
                                20.,
                            ))
                            .truncate(),
                        ),
                )
                .child(status::health_evidence(detail, cx))
                .when_some(summary.ready.clone(), |row, ready| {
                    row.child(fact_badge(
                        "detail-ready",
                        super::table_columns::ready_chip(summary)
                            .map_or(Tone::Neutral, |(tone, _)| tone),
                        format!("Ready {ready}"),
                    ))
                })
                .child(fact_badge(
                    "detail-restarts",
                    if summary.restarts.unwrap_or(0) > 0 {
                        Tone::Warning
                    } else {
                        Tone::Neutral
                    },
                    format!(
                        "Restarts {}",
                        summary
                            .restarts
                            .map_or("not reported".to_owned(), |count| count.to_string())
                    ),
                ))
                .when_some(metadata::owner_badge(summary), |row, owner| {
                    row.child(owner)
                })
                .when_some(metadata::helm_header_button(summary, cx), |row, button| {
                    row.child(button)
                }),
        )
        .children(super::gitops_definitions::edit_button(detail, cx))
        .children(super::compare::panel(detail, timezone, cx))
        .children(inspector.manifest_owner_section(detail, cx))
        .children(sections)
        .child(timeline.section);
    if !timeline.near_end {
        return column;
    }
    column
        .when_some(status::conditions(detail, timezone), |column, section| {
            column.child(section)
        })
        .children(
            detail
                .data
                .detail_sections
                .iter()
                .enumerate()
                .map(evidence_card),
        )
        .child(
            div()
                .p(px(12.))
                .rounded(px(8.))
                .border_1()
                .border_color(Tokens::border())
                .bg(Tokens::evidence())
                .child(ui::muted(ui::caps("Metadata", 12.)).mb(px(8.)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .child(metadata_card("Identity", status::identity_rows(detail)))
                        .child(metadata_card("Naming", status::naming_rows(detail)))
                        .child(metadata_card(
                            "Lifecycle",
                            status::lifecycle_rows(detail, timezone),
                        ))
                        .child(metadata::ownership_card(detail, cx))
                        .child(metadata::labels_card(detail, cx))
                        .child(metadata::annotations_card(detail, cx)),
                ),
        )
        .when_some(
            containers::containers_section(detail, timezone),
            |column, section| column.child(section),
        )
        .child(metadata::advanced_metadata(detail, cx))
        .when_some(status::status_details(detail, cx), |column, section| {
            column.child(section)
        })
}
