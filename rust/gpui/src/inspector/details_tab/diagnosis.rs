//! Why a Pod is Pending, why a controller has no Pods and why a Job failed, mirroring
//! `WorkloadDiagnosis.svelte`. The read starts once the details show such a state, and its rows
//! open the exact objects they name.

mod blocks;

use super::super::Inspector;
use super::super::controls::{Variant, button};
use super::super::detail::{Detail, DetailTab, ResourceDetail};
use super::super::loading::LoadingDelays;
use super::super::log_view::LogRun;
use super::super::partial;
use super::super::request::{Fetch, Query};
use crate::model::exact_timestamp;
use crate::preferences::TimestampTimezone;
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui;
use blocks::{Block, Row, applies, blocks};
use gpui_kit::{AnyElement, Context, Div, Role, SharedString, Window, div, prelude::*, px};
use kubecove_lib::commands::builtin_kinds::builtin_kind;
use kubecove_lib::models::{
    AppErrorKind, CapacityChain, DeliveryObjectRef, LogTimeRange, WorkloadDiagnosis,
    redact_sensitive_detail,
};

#[derive(Default)]
pub(in crate::inspector) struct DiagnosisState {
    read: Query<Box<WorkloadDiagnosis>, String>,
    /// The read of the object a row opens. It fails when that object is gone or replaced.
    target: Fetch<()>,
    /// The object that `target` reads.
    asked: Option<DeliveryObjectRef>,
    /// The section with the button that asked, which reports a failure. Empty for a path link.
    asked_in: &'static str,
}

/// The ID prefixes of the two sections that show these blocks.
const DIAGNOSIS: &str = "diagnosis";
const CAPACITY: &str = "capacity";

impl DiagnosisState {
    /// Why the object that a Capacity row names did not open.
    pub(in crate::inspector) fn capacity_target_failure(&self) -> Option<&str> {
        self.target.failure().filter(|_| self.asked_in == CAPACITY)
    }

    /// The object that a path link names and that did not open, and why.
    pub(super) fn target_failure(&self) -> Option<(&DeliveryObjectRef, &str)> {
        self.asked.as_ref().zip(self.target.failure())
    }

    pub(in crate::inspector) fn opening(&self) -> bool {
        self.target.loading()
    }
}

/// The tab that an opened object shows first.
#[derive(Clone)]
pub(super) enum OpenOn {
    Details,
    Events(Option<LogTimeRange>),
    Logs(LogRun),
    /// The logs of this period, of the container that the tab picks.
    LogsDuring(Option<LogTimeRange>),
    Revisions,
}

impl Inspector {
    /// Reads the diagnosis when the open resource shows a state it explains.
    pub(in crate::inspector) fn load_diagnosis(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Detail::Ready(detail) = &mut self.detail else {
            return;
        };
        if !applies(&detail.data) {
            return;
        }
        let mut resource = detail.data.summary.clone();
        if let Some(uid) = detail.data.metadata["uid"].as_str() {
            resource.uid = Some(uid.to_owned());
        }
        let read = self.backend.workload_diagnosis(resource);
        let read = self.timings.measure("get_workload_diagnosis", read);
        detail
            .diagnosis
            .read
            .start(cx.spawn_in(window, async move |this, cx| {
                let result = read.await;
                let _ = this.update(cx, |this, cx| {
                    if let Detail::Ready(detail) = &mut this.detail {
                        let result = result.map(Box::new);
                        let result =
                            result.map_err(|error| redact_sensitive_detail(&error.message));
                        detail.diagnosis.read.settle(result);
                        cx.notify();
                    }
                });
            }));
        cx.notify();
    }

    /// Reads the exact object first, so a replaced or deleted one is reported here instead of
    /// opened.
    pub(super) fn open_exact_target(
        &mut self,
        target: DeliveryObjectRef,
        on: OpenOn,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Detail::Ready(detail) = &mut self.detail else {
            return;
        };
        if detail.diagnosis.target.loading() {
            return;
        }
        let read = self.backend.event_target(
            target.cluster.clone(),
            target.kind.clone(),
            target.name.clone(),
            target.namespace.clone(),
        );
        let read = self.timings.measure("get_resource_details", read);
        detail.diagnosis.asked = Some(target.clone());
        detail.diagnosis.asked_in = "";
        detail.diagnosis.target = Fetch::start(cx.spawn_in(window, async move |this, cx| {
            let result = read.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Detail::Ready(detail) = &mut this.detail else {
                    return;
                };
                let DeliveryObjectRef { kind, name, .. } = &target;
                let replaced = |uid: &Option<String>| target.uid.is_some() && *uid != target.uid;
                detail.diagnosis.target = match result {
                    Ok(data) if replaced(&data.summary.uid) => {
                        Fetch::Failed(format!("{kind} {name} has been replaced."))
                    }
                    Ok(data) => {
                        detail.diagnosis.target = Fetch::Idle;
                        this.navigate_or_defer(window, cx, move |this, window, cx| {
                            let resource = data.summary.clone();
                            this.close_detail(cx);
                            this.visit_resource(&resource, cx);
                            this.show_loaded_detail(resource, None, Ok(data), window, cx);
                            let Detail::Ready(detail) = &mut this.detail else {
                                return;
                            };
                            let tab = match on {
                                OpenOn::Details => return,
                                OpenOn::Events(range) => {
                                    detail.set_period(range);
                                    DetailTab::Events
                                }
                                OpenOn::Logs(run) => {
                                    detail.log_target = Some(run);
                                    DetailTab::Logs
                                }
                                OpenOn::LogsDuring(range) => {
                                    detail.set_period(range);
                                    DetailTab::Logs
                                }
                                OpenOn::Revisions => DetailTab::Revisions,
                            };
                            this.set_tab(tab, window, cx);
                        });
                        return;
                    }
                    Err(error) => Fetch::Failed(match error.kind {
                        AppErrorKind::NotFound => format!("{kind} {name} no longer exists."),
                        AppErrorKind::Forbidden => format!("Permission denied for {kind} {name}."),
                        _ => format!("Could not read {kind} {name}."),
                    }),
                };
                cx.notify();
            });
        }));
        cx.notify();
    }
}

/// What the last read found, while the open object still shows the state it explains.
pub(super) fn data(detail: &ResourceDetail) -> Option<&WorkloadDiagnosis> {
    let read = detail.diagnosis.read.data()?;
    applies(&detail.data).then_some(read)
}

/// The section, or `None` when the resource needs no explanation or the read found nothing.
pub(super) fn section(
    detail: &ResourceDetail,
    timezone: TimestampTimezone,
    loading: &LoadingDelays,
    cx: &mut Context<Inspector>,
) -> Option<Div> {
    if !applies(&detail.data) {
        return None;
    }
    let state = &detail.diagnosis;
    let phase = loading.phase("diagnosis", state.read.pending());
    if !phase.ready() {
        return phase
            .shown()
            .then(|| div().child(ui::muted(ui::xs("Reading diagnosis"))));
    }
    let time = |value: &str| exact_timestamp(value, timezone).unwrap_or_else(|| value.to_owned());
    let data = state.read.data();
    let blocks = data.map_or_default(|diagnosis| blocks(diagnosis, &time));
    let failure = match (state.read.failure(), state.read.refresh_error()) {
        (Some(error), _) => Some(format!("Diagnosis unavailable: {error}")),
        (_, Some(error)) => Some(format!("Diagnosis refresh failed: {error}")),
        _ => None,
    };
    if blocks.is_empty() && failure.is_none() {
        return None;
    }
    let read_at = data.map(|diagnosis| format!("Read {}", time(&diagnosis.read_at)));
    let fetching = state.read.fetching();
    let refresh = button(Variant::Outline, 24., fetching)
        .id("diagnosis-refresh")
        .test_support()
        .aria_label("Refresh diagnosis")
        .child(ui::xs("Refresh"))
        .when(!fetching, |control| {
            control.on_click(cx.listener(|this, _, window, cx| this.load_diagnosis(window, cx)))
        });
    let opening = state.target.loading();
    Some(
        div()
            .id("diagnosis")
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.))
                            .child(label(
                                "diagnosis-title".into(),
                                "Diagnosis",
                                ui::muted(ui::caps("Diagnosis", 12.)),
                            ))
                            .children(
                                data.and_then(|diagnosis| partial::workload(&diagnosis.gaps))
                                    .map(|text| partial::badge("diagnosis-partial", text)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .children(read_at.map(|text| ui::muted(ui::xs(text))))
                            .child(refresh),
                    ),
            )
            .children(failure.map(|text| problem("diagnosis-failure", text)))
            .children(
                blocks
                    .into_iter()
                    .enumerate()
                    .map(|(index, block)| card(DIAGNOSIS, index, block, opening, cx)),
            )
            .children(
                state
                    .target
                    .failure()
                    .filter(|_| state.asked_in != CAPACITY)
                    .map(|text| problem("diagnosis-target-failure", text.to_owned())),
            ),
    )
    .map(|section| div().child(section))
}

/// Text the reader and the tests find by its words.
fn label(id: String, text: &str, element: Div) -> impl IntoElement + use<> {
    element
        .id(SharedString::from(id))
        .test_support()
        .aria_label(text.to_owned())
}

fn problem(id: &str, text: String) -> impl IntoElement + use<> {
    let element = ui::xs(text.clone()).text_color(Tokens::destructive());
    label(id.to_owned(), &text, element)
}

/// The Capacity section below its status row.
pub(in crate::inspector) struct CapacityCards {
    /// The findings, the chain and what is not known.
    pub lead: Vec<AnyElement>,
    /// The start of the line that links to the Diagnosis section.
    pub stated: Option<String>,
    pub has_evidence: bool,
    /// The other cards, once the user opens them.
    pub evidence: Option<Div>,
}

pub(in crate::inspector) fn capacity_cards(
    chain: &CapacityChain,
    detail: &ResourceDetail,
    timezone: TimestampTimezone,
    evidence_open: bool,
    cx: &mut Context<Inspector>,
) -> CapacityCards {
    let time = |value: &str| exact_timestamp(value, timezone).unwrap_or_else(|| value.to_owned());
    let view = blocks::capacity::view(chain, data(detail), &time);
    let opening = detail.diagnosis.opening();
    let limited = !chain.findings.is_empty();
    let mut card = |index: usize, block: Block| {
        let title = block.title.clone();
        let card = card(CAPACITY, index, block, opening, cx).when(index == 0 && limited, |card| {
            card.border_color(Tokens::destructive().opacity(0.3))
                .bg(Tokens::destructive().opacity(0.05))
        });
        div()
            .id(SharedString::from(format!("{CAPACITY}-block:{index}")))
            .test_support()
            .role(Role::Group)
            .aria_label(title)
            .child(card)
            .into_any_element()
    };
    let lead: Vec<_> = std::iter::once(view.findings)
        .chain(view.lead)
        .enumerate()
        .map(|(index, block)| card(index, block))
        .collect();
    let has_evidence = !view.evidence.is_empty();
    let evidence = (evidence_open && has_evidence).then(|| {
        let blocks = view.evidence.into_iter().enumerate();
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .children(blocks.map(|(index, block)| card(lead.len() + index, block)))
    });
    CapacityCards {
        lead,
        stated: view.stated,
        has_evidence,
        evidence,
    }
}

fn card(
    section: &'static str,
    index: usize,
    Block { title, note, rows }: Block,
    opening: bool,
    cx: &mut Context<Inspector>,
) -> Div {
    let last = rows.len().saturating_sub(1);
    div()
        .p(px(12.))
        .rounded(px(8.))
        .border_1()
        .border_color(Tokens::border())
        .bg(Tokens::background().opacity(0.7))
        .child(label(
            format!("{section}-title:{index}"),
            &title,
            ui::semibold(ui::xs(title.clone())),
        ))
        .children(note.map(|note| {
            label(
                format!("{section}-note:{index}"),
                &note,
                ui::muted(ui::xs(note.clone())).mt(px(4.)),
            )
        }))
        .child(
            div()
                .mt(px(4.))
                .children(rows.into_iter().enumerate().map(|(position, row)| {
                    let id = format!("{index}:{position}");
                    row_line(section, &id, row, opening, cx).when(position < last, |line| {
                        line.border_b_1().border_color(Tokens::border())
                    })
                })),
        )
}

fn row_line(
    section: &'static str,
    id: &str,
    row: Row,
    opening: bool,
    cx: &mut Context<Inspector>,
) -> Div {
    let Row {
        label: name,
        value,
        open,
        logs,
    } = row;
    let control = open
        .filter(can_open)
        .map(|target| open_button(section, id, target, logs, opening, cx));
    div()
        .flex()
        .items_start()
        .gap(px(8.))
        .py(px(6.))
        .child(label(
            format!("{section}-label:{id}"),
            &name,
            ui::muted(ui::xs(name.clone())).w(px(112.)).flex_none(),
        ))
        .child(label(
            format!("{section}-value:{id}"),
            &value,
            ui::semibold(ui::xs(value.clone())).flex_1().min_w_0(),
        ))
        .children(control)
}

/// Only a built-in kind of the same API group opens in the detail panel.
fn can_open(target: &DeliveryObjectRef) -> bool {
    builtin_kind(&target.kind).is_some_and(|kind| {
        kind.table && target.api_version.as_deref() == Some(kind.api_version().as_str())
    })
}

fn open_button(
    section: &'static str,
    id: &str,
    target: DeliveryObjectRef,
    logs: Option<LogRun>,
    opening: bool,
    cx: &mut Context<Inspector>,
) -> impl IntoElement + use<> {
    let (text, name) = match &logs {
        Some(LogRun {
            container,
            previous: true,
        }) => (
            "Previous logs",
            format!("Open previous logs of {container} in {}", target.name),
        ),
        Some(LogRun { container, .. }) => (
            "Logs",
            format!("Open logs of {container} in {}", target.name),
        ),
        None => ("Open", format!("Open {} {}", target.kind, target.name)),
    };
    button(Variant::Outline, 24., opening)
        .id(SharedString::from(format!("{section}-open:{id}")))
        .test_support()
        .aria_label(name)
        .child(ui::xs(text))
        .when(!opening, |control| {
            control.on_click(cx.listener(move |this, _, window, cx| {
                let on = logs.clone().map_or(OpenOn::Details, OpenOn::Logs);
                this.open_exact_target(target.clone(), on, window, cx);
                if let Detail::Ready(detail) = &mut this.detail {
                    detail.diagnosis.asked_in = section;
                }
            }))
        })
}
