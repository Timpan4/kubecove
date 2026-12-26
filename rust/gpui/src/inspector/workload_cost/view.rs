//! Both cost sections. `CostAllocation.svelte`, `WorkloadCost.svelte` and `CostReport.svelte`.

use super::model::{self, Range};
use super::{Place, Report};
use crate::inspector::Inspector;
use crate::inspector::detail::ResourceDetail;
use crate::inspector::external_providers::controls as external;
use crate::metrics;
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui;
use gpui_kit::{AnyElement, Context, Div, Role, SharedString, div, prelude::*, px};
use kubecove_lib::models::{
    CostAllocation, CostAllocationRow, CostGrouping, MetricCoverage, ResourceSummary,
};

/// Below this the Overview table scrolls sideways, so a number never wraps apart from its unit. The
/// Details pane is always narrower, so there the name has its own line above the numbers.
const TABLE_WIDTH: f32 = 560.;
const CELL_WIDTH: f32 = 104.;

impl Place {
    fn id(self) -> &'static str {
        match self {
            Self::Overview => "cost",
            Self::Detail => "workload-cost",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Overview => "Cost allocation",
            Self::Detail => "Workload cost",
        }
    }
}

impl Inspector {
    /// "Cost allocation" in the workspace overview.
    pub(in crate::inspector) fn cost_allocation_section(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let report = self.overview_ui.cost.report.as_ref()?;
        Some(self.cost_section(Place::Overview, report, None, cx))
    }

    pub(in crate::inspector) fn workload_cost_section(
        &self,
        detail: &ResourceDetail,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let state = detail.workload_cost.as_ref()?;
        Some(self.cost_section(Place::Detail, &state.report, Some(&state.target), cx))
    }

    fn cost_section(
        &self,
        place: Place,
        report: &Report,
        workload: Option<&ResourceSummary>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut body = vec![external::disclosure(
            format!("{}-toggle", place.id()),
            place.title(),
            report.open,
            move |this, cx| this.toggle_cost(place, cx),
            cx,
        )];
        if report.open {
            body.extend(self.cost_body(place, report, workload, cx));
        }
        external::region(place.title(), body)
    }

    fn cost_body(
        &self,
        place: Place,
        report: &Report,
        workload: Option<&ResourceSummary>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let id = place.id();
        let provider = report.chosen();
        let mut body = Vec::new();
        let contexts = &self.overview_ui.cost.scope.contexts;
        if place == Place::Overview && contexts.len() > 1 {
            body.push(external::choice(
                "cost-context",
                "Context",
                contexts
                    .iter()
                    .map(|context| (context.clone(), context.clone()))
                    .collect(),
                &report.context,
                |this, context, _, cx| this.choose_cost_context(context, cx),
                cx,
            ));
        }
        body.push(self.cost_controls(place, report, cx));
        if provider.is_none() && report.providers.data().is_some() {
            body.push(external::note(
                format!("{id}-none"),
                format!(
                    "No cost provider is registered for {}. Use shows in CPU and memory units.",
                    report.context
                ),
            ));
            if let Some(live) = workload.and_then(|target| self.resource_metric(target)) {
                body.push(external::note(
                    format!("{id}-live"),
                    format!(
                        "Live usage now: CPU {}, memory {}.",
                        metrics::cpu(live.cpu_millicores),
                        metrics::memory(live.memory_bytes)
                    ),
                ));
            }
        }
        if let Some(error) = report
            .providers
            .failure()
            .or(report.providers.refresh_error())
        {
            body.push(external::read_error(
                &format!("{id}-providers-error"),
                "Metrics providers could not be read",
                error,
                report.providers.fetching(),
                move |this, cx| this.read_cost_providers(place, cx),
                cx,
            ));
        }
        if provider.is_some() {
            if let Some(error) = report.cost.failure().or(report.cost.refresh_error()) {
                body.push(external::read_error(
                    &format!("{id}-error"),
                    "Cost could not be read",
                    error,
                    report.cost.fetching(),
                    move |this, cx| this.read_cost(place, cx),
                    cx,
                ));
            }
            if let Some(cost) = report.cost.data() {
                body.extend(self.cost_result(id, report.grouping, cost, workload));
            }
        }
        let pending = (report.providers.pending() && report.providers.fetching())
            || (report.cost.pending() && report.cost.fetching());
        if self.loading.phase(id, pending).shown() {
            body.push(external::note(format!("{id}-loading"), "Loading cost…"));
        }
        body
    }

    fn cost_controls(&self, place: Place, report: &Report, cx: &mut Context<Self>) -> AnyElement {
        let id = place.id();
        let provider = report.chosen();
        let mut controls = Vec::new();
        if let Some((list, provider)) = report.providers.data().zip(provider) {
            controls.push(external::radio_group(
                &format!("{id}-range"),
                "Time range",
                Range::ALL
                    .into_iter()
                    .map(|range| (range, range.label().into()))
                    .collect(),
                &report.range,
                move |this, range, _, cx| {
                    this.choose_cost(
                        place,
                        |report| std::mem::replace(&mut report.range, range) != range,
                        cx,
                    );
                },
                cx,
            ));
            if place == Place::Overview {
                controls.push(external::radio_group(
                    "cost-grouping",
                    "Group by",
                    vec![
                        (CostGrouping::Namespace, "Namespace".into()),
                        (CostGrouping::Workload, "Workload".into()),
                    ],
                    &report.grouping,
                    move |this, grouping, _, cx| {
                        this.choose_cost(
                            place,
                            |report| std::mem::replace(&mut report.grouping, grouping) != grouping,
                            cx,
                        );
                    },
                    cx,
                ));
            }
            controls.extend(external::provider_choice(
                &format!("{id}-provider"),
                list,
                provider,
                move |this, provider, _, cx| {
                    this.choose_cost(
                        place,
                        |report| {
                            let changed = report.source.as_ref() != Some(&provider);
                            report.provider = Some(provider);
                            changed
                        },
                        cx,
                    );
                },
                cx,
            ));
        }
        controls.push(external::section_actions(
            id,
            report.context.clone(),
            provider.map(|_| report.cost.fetching()),
            move |this, cx| this.read_cost(place, cx),
            cx,
        ));
        external::controls(controls)
    }

    fn cost_result(
        &self,
        id: &str,
        grouping: CostGrouping,
        cost: &CostAllocation,
        workload: Option<&ResourceSummary>,
    ) -> Vec<AnyElement> {
        let timezone = self.persisted.preferences.timestamp_timezone;
        let time = |seconds| external::time_text(seconds, timezone);
        let mut body = vec![external::note(
            format!("{id}-source"),
            format!(
                "Allocation from {}, {} to {}.",
                cost.provider_name,
                time(cost.start),
                time(cost.end)
            ),
        )];
        if cost.coverage != MetricCoverage::Complete {
            let badge = external::coverage_badge(format!("{id}-coverage"), cost.coverage);
            body.push(div().flex().child(badge).into_any_element());
        }
        if let Some(message) = &cost.message {
            body.push(external::note(format!("{id}-message"), message.clone()));
        }
        for (index, gap) in cost.gaps.iter().enumerate() {
            body.push(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_x(px(4.))
                    .child(ui::muted(ui::xs(format!(
                        "{} to {}:",
                        time(gap.start),
                        time(gap.end)
                    ))))
                    .child(external::note(
                        format!("{id}-gap:{index}"),
                        gap.message.clone(),
                    ))
                    .into_any_element(),
            );
        }
        let (rows, note) = match workload {
            Some(target) => model::workload_rows(cost, target),
            None => (cost.rows.iter().collect(), None),
        };
        let note = note.map(|note| external::note(format!("{id}-owner"), note));
        if rows.is_empty() {
            const TEXT: &str = "Cost unavailable";
            body.push(
                ui::medium(ui::xs(TEXT))
                    .id(SharedString::from(format!("{id}-unavailable")))
                    .test_support()
                    .aria_label(TEXT)
                    .into_any_element(),
            );
            body.extend(note);
        } else {
            body.extend(note);
            let currency = cost.currency.as_deref();
            body.push(cost_table(
                id,
                grouping,
                workload.is_some(),
                &rows,
                currency,
            ));
        }
        if cost.currency.is_none() {
            body.push(external::note(
                format!("{id}-currency"),
                "Currency not reported by OpenCost.",
            ));
        }
        if workload.is_none() {
            body.push(external::note(format!("{id}-idle"), model::idle_text(cost)));
        }
        if let Some(method) = &cost.method {
            body.push(external::note(format!("{id}-method"), method.clone()));
        }
        body
    }
}

fn cost_table(
    id: &str,
    grouping: CostGrouping,
    stacked: bool,
    rows: &[&CostAllocationRow],
    currency: Option<&str>,
) -> AnyElement {
    let first = match grouping {
        CostGrouping::Namespace => "Namespace",
        CostGrouping::Workload => "Workload",
    };
    let line = || {
        div()
            .flex()
            .when(stacked, Div::flex_col)
            .min_w_0()
            .items_center()
            .gap(px(8.))
            .px(px(6.))
            .py(px(8.))
            .border_b_1()
            .border_color(Tokens::border())
    };
    let named = |text: Div| match stacked {
        true => text.w_full(),
        false => text.flex_1().min_w_0(),
    };
    let metrics = || {
        div()
            .flex()
            .gap(px(8.))
            .when(stacked, |row| row.w_full().min_w_0())
            .when(!stacked, Div::flex_none)
    };
    let cell = |text: Div| match stacked {
        true => text.flex_1().min_w_0(),
        false => text.flex_none().w(px(CELL_WIDTH)),
    };
    let header = line()
        .id(SharedString::from(format!("{id}-header")))
        .test_support()
        .role(Role::Row)
        .child(
            named(ui::medium(ui::xs(first)))
                .id(SharedString::from(format!("{id}-column:{first}")))
                .test_support()
                .role(Role::ColumnHeader)
                .aria_label(first),
        )
        .child(
            metrics().children(["CPU", "Memory", "Cost", "Covered"].map(|column| {
                cell(ui::medium(ui::xs(column)))
                    .text_right()
                    .id(SharedString::from(format!("{id}-column:{column}")))
                    .test_support()
                    .role(Role::ColumnHeader)
                    .aria_label(column)
            })),
        );
    let rows = rows.iter().map(|row| {
        let name = model::row_name(row);
        let cells = model::cells(row, currency)
            .into_iter()
            .enumerate()
            .map(|(column, text)| {
                cell(ui::xs(text.clone()))
                    .text_right()
                    .id(SharedString::from(format!("{id}-cell:{name}:{column}")))
                    .test_support()
                    .role(Role::Cell)
                    .aria_label(text)
            })
            .collect::<Vec<_>>();
        line()
            .id(SharedString::from(format!("{id}-row:{name}")))
            .test_support()
            .role(Role::Row)
            .aria_label(name.clone())
            .child(
                named(ui::medium(ui::xs(name.clone())))
                    .id(SharedString::from(format!("{id}-name:{name}")))
                    .test_support()
                    .role(Role::RowHeader)
                    .aria_label(name),
            )
            .child(metrics().children(cells))
    });
    let table = div()
        .flex()
        .flex_col()
        .w_full()
        .when(!stacked, |table| table.min_w(px(TABLE_WIDTH)))
        .id(SharedString::from(format!("{id}-table")))
        .test_support()
        .role(Role::Table)
        .aria_label("Cost")
        .child(header)
        .children(rows);
    div()
        .id(SharedString::from(format!("{id}-scroll")))
        .test_support()
        .w_full()
        .min_w_0()
        .when(!stacked, |container| container.overflow_x_scroll())
        .child(table)
        .into_any_element()
}
