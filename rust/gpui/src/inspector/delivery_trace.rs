//! The Delivery section of the Details tab, mirroring `DeliveryTrace.svelte`: what runs, which
//! controller owns it, what holds the next change and which object to inspect next.
//!
//! The read belongs to the open detail, so closing it or opening another object cancels the read.

pub(super) mod compare;
mod model;
mod objects;
mod pointer;

pub(super) use model::zoned_timestamp;
pub(super) use objects::{object_resource, workload_version};

use super::Inspector;
use super::controls::{Variant, button};
use super::copyable::copy_button;
use super::detail::{Detail, DetailTab, ResourceDetail};
use super::details_tab::{ControlFocus, Evidence, SectionId, evidence_disclosure, section_link};
use super::friendly_error;
use super::navigation_state::same_resource;
use super::overlay_motion::Tooltip;
use super::request::Query;
use super::resource_observation::Patch;
use crate::model::watch_lists;
use crate::preferences::TimestampTimezone;
use crate::targets::TestSupportExt;
use crate::theme::{MONO, Palette, Tokens};
use crate::ui::{self, Tone};
use gpui_kit::{AnyElement, Context, Div, SharedString, div, prelude::*, px};
use kubecove_lib::models::{
    DeliveryIdentity, DeliveryState, DeliveryTargetRole, DeliveryTrace, DeliveryTraceTarget,
    ResourceSummary,
};
use model::{Badge, BlockerView, Fact, FullText, Inspect, Open, Section, View};
use std::{cell::RefCell, rc::Rc};

pub(super) struct Delivery {
    target: DeliveryTraceTarget,
    query: Query<DeliveryTrace>,
    /// A change arrived while a read ran or another tab was open, so the trace must be read again.
    stale: bool,
    /// The rendered text, rebuilt after a read or when the timezone preference changes.
    view: RefCell<Option<(TimestampTimezone, Rc<View>)>>,
    /// Whether a workload's facts are shown. A controller's always are.
    evidence_open: bool,
}

impl Delivery {
    pub(super) fn new(detail: &ResourceDetail) -> Option<Self> {
        Some(Self {
            target: objects::target(&detail.data.summary, opened_uid(detail))?,
            query: Query::default(),
            stale: true,
            view: RefCell::default(),
            evidence_open: false,
        })
    }

    pub(super) fn data(&self) -> Option<&DeliveryTrace> {
        self.query.data()
    }

    fn view(&self, trace: &DeliveryTrace, timezone: TimestampTimezone) -> Rc<View> {
        let mut cached = self.view.borrow_mut();
        match &*cached {
            Some((zone, view)) if *zone == timezone => view.clone(),
            _ => {
                let view = Rc::new(model::view(trace, timezone));
                *cached = Some((timezone, view.clone()));
                view
            }
        }
    }
}

/// The UID to trace a loaded detail by: the one the user opened, or the details read's when the
/// opened row had none.
pub(super) fn opened_uid(detail: &ResourceDetail) -> Option<String> {
    detail.listed_uid.clone().or_else(|| live_uid(detail))
}

pub(super) fn live_uid(detail: &ResourceDetail) -> Option<String> {
    let metadata = detail.data.metadata["uid"].as_str().map(str::to_owned);
    detail.data.summary.uid.clone().or(metadata)
}

impl Inspector {
    /// Marks the trace stale after a change to the open object, and reads it again while it shows.
    pub(super) fn refresh_delivery(&mut self, cx: &mut Context<Self>) {
        if let Detail::Ready(detail) = &mut self.detail
            && let Some(delivery) = &mut detail.delivery
        {
            delivery.stale = true;
        }
        self.load_delivery(cx);
    }

    /// Whether a live patch, not yet applied, changes the open object while its trace or its Flux
    /// operations depend on it. A Pod can become ready and a Flux object can be suspended without
    /// an Event, so its Events alone do not show every change.
    pub(super) fn changes_open_object(&self, patch: &Patch) -> bool {
        let Detail::Ready(detail) = &self.detail else {
            return false;
        };
        let open = &detail.data.summary;
        let used = detail.delivery.is_some() || detail.flux_operations.is_some();
        if !used || !watch_lists(&patch.scope.context, &patch.key, open) {
            return false;
        }
        if let Some(names) = &patch.names {
            return names
                .iter()
                .any(|(namespace, name)| *namespace == open.namespace && *name == open.name);
        }
        // A catch-up list names no change and can repeat, and a trace costs many reads.
        let row = |rows: &[ResourceSummary]| {
            let row = rows.iter().find(|row| same_resource(row, open))?;
            let mut row = serde_json::to_value(row).ok()?;
            row["age"].take();
            Some(row)
        };
        row(self.observation.rows()) != row(&patch.rows)
    }

    /// Reads a stale trace while the Details tab or the Argo CD tab's pointer shows it. One read runs at a time.
    pub(super) fn load_delivery(&mut self, cx: &mut Context<Self>) {
        let Detail::Ready(detail) = &mut self.detail else {
            return;
        };
        let context = detail.data.summary.cluster.clone();
        let shown = matches!(detail.tab, DetailTab::Details | DetailTab::Argo);
        let Some(delivery) = &mut detail.delivery else {
            return;
        };
        if !shown || !delivery.stale || delivery.query.fetching() {
            return;
        }
        delivery.stale = false;
        let read = self.timings.measure(
            "get_delivery_trace",
            self.backend
                .delivery_trace(context, delivery.target.clone()),
        );
        delivery.query.start(cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                // The detail owns this read, so it only settles the detail that started it.
                if let Detail::Ready(detail) = &mut this.detail
                    && let Some(delivery) = &mut detail.delivery
                {
                    delivery.view.take();
                    delivery.query.settle(result);
                }
                this.load_delivery(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// The section, or `None` for a kind that no delivery trace covers.
    pub(super) fn delivery_section(
        &self,
        detail: &ResourceDetail,
        evidence: &Evidence,
        stacked: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let delivery = detail.delivery.as_ref()?;
        let query = &delivery.query;
        let loading = self.loading.phase("delivery", query.pending());
        let trace = query.data().filter(|_| loading.ready());
        let mut header = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .min_h(px(28.))
            .child(ui::muted(ui::caps("Delivery", 12.)));
        if let Some(trace) = trace {
            header = header
                .child(state_badge(trace.state, "delivery-state".into()))
                .child(div().flex_1())
                .child(refresh_button("delivery-refresh", query.fetching(), cx));
        }
        let mut section = div()
            .flex()
            .flex_col()
            // Header, two summary lines and the collapsed evidence disclosure.
            .min_h(px(152.))
            .gap(px(12.))
            .p(px(12.))
            .rounded(px(8.))
            .border_1()
            .border_color(Tokens::border())
            .bg(Tokens::evidence())
            .child(header);
        if loading.shown() {
            section = section.child(
                ui::muted(ui::xs("Loading delivery"))
                    .id("delivery-loading")
                    .test_support()
                    .aria_label("Loading delivery"),
            );
        } else if loading.ready()
            && let Some(error) = query.failure().or(query.refresh_error())
        {
            section = section
                .child(self.app_error_failure(
                    "delivery-error",
                    error,
                    friendly_error::Context {
                        operation: Some(friendly_error::Operation::Details),
                        fallback_title: Some(if trace.is_some() {
                            "Failed to refresh delivery"
                        } else {
                            "Failed to load delivery"
                        }),
                        compact: trace.is_some(),
                        ..Default::default()
                    },
                    cx,
                ))
                .child(
                    div().flex().child(
                        button(Variant::Outline, 24., query.fetching())
                            .id("delivery-retry")
                            .test_support()
                            .aria_label("Retry delivery")
                            .child("Retry delivery")
                            .on_click(cx.listener(|this, _, _, cx| this.refresh_delivery(cx))),
                    ),
                );
        }
        if let Some(trace) = trace {
            let view = delivery.view(trace, self.persisted.preferences.timestamp_timezone);
            let summary = model::summary(trace);
            // `model::view` lists the blockers in the same order.
            let blockers = trace
                .controllers
                .iter()
                .flat_map(|controller| &controller.blockers);
            let blockers: Vec<_> = view
                .blockers
                .iter()
                .zip(blockers)
                .enumerate()
                .map(|(index, (blocker, source))| {
                    let elsewhere = evidence
                        .rollout_states(source)
                        .then_some(&evidence.controls);
                    blocker_card(index, blocker, elsewhere, cx)
                })
                .collect();
            let controller = delivery.target.role == DeliveryTargetRole::Controller;
            // Who competes explains the state, so it is not behind the disclosure.
            // A remote server can report a conflict without anything to list.
            let lead = usize::from(trace.claims_conflict && !controller).min(view.sections.len());
            let claims: Vec<_> = view.sections[..lead]
                .iter()
                .map(|section| facts(0, section, stacked, cx))
                .collect();
            let content = (controller || delivery.evidence_open).then(|| {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .children(
                        view.sections
                            .iter()
                            .enumerate()
                            .skip(lead)
                            .map(|(index, section)| facts(index, section, stacked, cx)),
                    )
                    .child(ui::muted(ui::xs(view.read_at.clone())))
            });
            let content = if controller {
                content
            } else {
                let toggle = |this: &mut Inspector| {
                    if let Detail::Ready(detail) = &mut this.detail
                        && let Some(delivery) = &mut detail.delivery
                    {
                        delivery.evidence_open = !delivery.evidence_open;
                    }
                };
                Some(evidence_disclosure(
                    "delivery-evidence".into(),
                    SectionId::Delivery.title(),
                    content,
                    toggle,
                    &evidence.controls,
                    cx,
                ))
            };
            section = section
                .child(
                    ui::sm(summary.clone())
                        .w_full()
                        .min_w_0()
                        .id("delivery-summary")
                        .test_support()
                        .aria_label(summary),
                )
                .children(described_notice(detail, trace, "delivery-described"))
                .when(trace.identity == DeliveryIdentity::NameOnly, |section| {
                    section.child(ui::muted(ui::xs(
                        "Matched by name only. No UID was available to verify this object.",
                    )))
                })
                .children(claims)
                .children(blockers)
                .children(gaps(&view))
                .children(content);
        }
        Some(section.into_any_element())
    }
}

/// The UID the trace is about, when another object now has the opened name.
fn described_uid<'a>(detail: &'a ResourceDetail, trace: &DeliveryTrace) -> Option<&'a str> {
    let target = detail.delivery.as_ref()?.target.uid.as_deref()?;
    let replaced = trace.identity == DeliveryIdentity::Replaced
        || live_uid(detail).is_some_and(|live| live != target);
    replaced.then_some(target)
}

/// Says which object the trace is about, when another one now has its name.
fn described_notice(
    detail: &ResourceDetail,
    trace: &DeliveryTrace,
    id: &'static str,
) -> Option<AnyElement> {
    let uid = described_uid(detail, trace)?;
    let text = format!(
        "This describes the object you opened, UID {uid}, not the one that now has its name."
    );
    Some(
        ui::xs(text.clone())
            .w_full()
            .min_w_0()
            .id(id)
            .test_support()
            .aria_label(text)
            .into_any_element(),
    )
}

/// Says so when the live object is not the one the user opened by UID.
pub(super) fn replaced_notice(detail: &ResourceDetail) -> Option<AnyElement> {
    let opened = detail.listed_uid.as_ref()?;
    let live = live_uid(detail).filter(|live| live != opened)?;
    let text =
        format!("A different object now has this name. Opened UID {opened}, live UID {live}.");
    Some(
        div()
            .p(px(12.))
            .rounded(px(8.))
            .border_1()
            .border_color(Palette::amber500(0.35))
            .bg(Palette::amber500(0.05))
            .child(ui::xs(text.clone()))
            .id("detail-replaced")
            .test_support()
            .aria_label(text)
            .into_any_element(),
    )
}

fn state_badge(state: DeliveryState, id: SharedString) -> AnyElement {
    let tone = match state {
        DeliveryState::Delivered => Tone::Success,
        DeliveryState::Blocked => Tone::Warning,
        DeliveryState::Failed => Tone::Error,
        DeliveryState::Held | DeliveryState::Progressing | DeliveryState::Unverified => {
            Tone::Neutral
        }
    };
    labeled_badge(tone, model::state_label(state), id)
}

fn labeled_badge(tone: Tone, label: &'static str, id: SharedString) -> AnyElement {
    ui::status_badge(tone, label)
        .id(id)
        .test_support()
        .aria_label(label)
        .into_any_element()
}

fn refresh_button(
    id: &'static str,
    fetching: bool,
    cx: &mut Context<Inspector>,
) -> impl IntoElement {
    ui::ghost_icon_spinning("refresh-cw", 24., 14., fetching)
        .id(id)
        .test_support()
        .aria_label("Refresh delivery")
        .when(!fetching, |button| {
            button
                .cursor_pointer()
                .hover(|button| button.bg(Tokens::muted().opacity(0.5)))
                .on_click(cx.listener(|this, _, _, cx| this.refresh_delivery(cx)))
        })
}

fn open_button(id: SharedString, open: &Open, cx: &mut Context<Inspector>) -> impl IntoElement {
    let label = open.label.clone();
    let resource = open.resource.clone();
    ui::ghost_icon("external-link", 24., 14.)
        .id(id)
        .test_support()
        .aria_label(label.clone())
        .cursor_pointer()
        .hover(|button| button.bg(Tokens::muted().opacity(0.5)))
        .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
        .on_click(cx.listener(move |this, _, window, cx| {
            this.open_from_delivery(resource.clone(), window, cx)
        }))
}

/// Copies the full text behind a short form.
fn copy(
    copy: &Option<FullText>,
    id: String,
    cx: &mut Context<Inspector>,
) -> Option<impl IntoElement> {
    copy.as_ref()
        .map(|full| copy_button(id, full.label, full.value.clone(), cx))
}

/// `text-[0.6875rem] text-muted-foreground`: the basis, object and field behind a fact.
fn evidence(line: &str) -> Div {
    ui::muted(ui::text(
        line.to_owned(),
        crate::design::tokens::LABEL,
        16.5,
    ))
    .w_full()
    .min_w_0()
}

/// `elsewhere`: Rollout diagnosis states the cause that the blocker's message names. It holds the
/// focus of the link that goes there.
fn blocker_card(
    index: usize,
    blocker: &BlockerView,
    elsewhere: Option<&ControlFocus>,
    cx: &mut Context<Inspector>,
) -> AnyElement {
    let (border, background) = if blocker.neutral {
        (Tokens::border(), Tokens::background())
    } else {
        (
            Tokens::destructive().opacity(0.3),
            Tokens::destructive().opacity(0.05),
        )
    };
    let message = elsewhere.is_none().then_some(&blocker.message);
    let cause = elsewhere.map(|controls| {
        section_link(
            format!("delivery-cause:{index}"),
            "The cause is in",
            SectionId::Rollout,
            controls,
            cx,
        )
    });
    let description = message
        .into_iter()
        .chain(&blocker.note)
        .chain(&blocker.next_eligible)
        .chain(&blocker.evidence)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join("\n");
    div()
        .flex()
        .flex_col()
        .items_start()
        .gap(px(8.))
        .p(px(12.))
        .rounded(px(8.))
        .border_1()
        .border_color(border)
        .bg(background)
        .child(ui::semibold(ui::xs(blocker.title.clone())))
        .children(message.map(|message| ui::xs(message.clone()).w_full().min_w_0()))
        .children(cause)
        .when_some(blocker.note.clone(), |card, note| {
            card.child(ui::muted(ui::xs(note)).w_full().min_w_0())
        })
        .when_some(blocker.next_eligible.clone(), |card, text| {
            card.child(ui::semibold(ui::xs(text)))
        })
        .children(blocker.evidence.iter().map(|line| evidence(line)))
        .children(inspect_action(
            format!("delivery-inspect:{index}").into(),
            &blocker.inspect,
            cx,
        ))
        .id(SharedString::from(format!("delivery-blocker:{index}")))
        .test_support()
        .aria_label(blocker.title.clone())
        .aria_description(description)
        .into_any_element()
}

/// Opens the next object to inspect, or names it when it cannot be opened from here.
fn inspect_action(
    id: SharedString,
    inspect: &Inspect,
    cx: &mut Context<Inspector>,
) -> Option<AnyElement> {
    let open = match inspect {
        Inspect::Here => return None,
        Inspect::Named(label) => {
            let text = ui::xs(label.clone()).w_full().min_w_0();
            return Some(text.into_any_element());
        }
        Inspect::Open(open) => open,
    };
    let resource = open.resource.clone();
    // The label names the whole object, so the button grows instead of clipping it.
    Some(
        button(Variant::Outline, 24., false)
            .h_auto()
            .min_h(px(24.))
            .max_w_full()
            .flex_shrink_1()
            .whitespace_normal()
            .id(id)
            .test_support()
            .aria_label(open.label.clone())
            .child(div().min_w_0().child(open.label.clone()))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_from_delivery(resource.clone(), window, cx)
            }))
            .into_any_element(),
    )
}

fn gaps(view: &View) -> Option<Div> {
    if view.gaps.is_empty() {
        return None;
    }
    Some(
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .p(px(12.))
            .rounded(px(8.))
            .border_1()
            .border_color(Palette::amber500(0.35))
            .bg(Palette::amber500(0.05))
            .child(ui::semibold(ui::xs("Missing evidence")))
            .children(
                view.gaps
                    .iter()
                    .enumerate()
                    .map(|(index, (reason, detail))| {
                        let text = format!("{reason}{detail}");
                        ui::xs(text.clone())
                            .w_full()
                            .min_w_0()
                            .id(SharedString::from(format!("delivery-gap:{index}")))
                            .test_support()
                            .aria_label(text)
                    }),
            ),
    )
}

fn facts(index: usize, section: &Section, stacked: bool, cx: &mut Context<Inspector>) -> Div {
    // One column is too narrow for the title and a badge in one line. A lone button stays beside it.
    let title_above = stacked && section.badge.is_some();
    let last = section.facts.len().saturating_sub(1);
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .pt(px(12.))
        .border_t_1()
        .border_color(Tokens::border())
        .child(
            div()
                .flex()
                .when(title_above, |row| row.flex_wrap())
                .items_center()
                .gap(px(8.))
                .child(
                    ui::semibold(ui::xs(section.title.clone()))
                        .min_w_0()
                        .when(title_above, |title| title.w_full())
                        .id(SharedString::from(format!("delivery-section:{index}")))
                        .test_support()
                        .aria_label(section.title.clone()),
                )
                .when_some(section.badge, |row, badge| {
                    let id = format!("delivery-section-state:{index}").into();
                    row.child(match badge {
                        Badge::State(state) => state_badge(state, id),
                        Badge::ReportsDelivered => {
                            labeled_badge(Tone::Neutral, "Reports delivered", id)
                        }
                    })
                })
                .when_some(section.open.as_ref(), |row, open| {
                    row.child(open_button(
                        format!("delivery-open:{index}").into(),
                        open,
                        cx,
                    ))
                }),
        )
        .when_some(section.note, |column, note| {
            column.child(ui::muted(ui::xs(note)).w_full().min_w_0())
        })
        .children(section.facts.iter().enumerate().map(|(row, fact)| {
            fact_row((index, row), fact, stacked, cx).when(row < last, |row| {
                row.border_b_1().border_color(Tokens::border())
            })
        }))
}

/// `grid grid-cols-[7rem_minmax(0,1fr)]`, or one column in a narrow panel.
fn fact_row(
    (section, index): (usize, usize),
    fact: &Fact,
    stacked: bool,
    cx: &mut Context<Inspector>,
) -> Div {
    let description = fact
        .note
        .iter()
        .chain(&fact.evidence)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join("\n");
    let label = ui::muted(ui::xs(fact.label.clone()));
    let value = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .child(
            div()
                .flex()
                .items_start()
                .gap(px(4.))
                .child(
                    ui::semibold(ui::xs(fact.value.clone()))
                        .font_family(MONO)
                        .min_w_0(),
                )
                .children(copy(
                    &fact.copy_value,
                    format!("delivery-copy:{section}:{index}"),
                    cx,
                ))
                .when_some(fact.open.as_ref(), |row, open| {
                    row.child(open_button(
                        format!("delivery-open:{section}:{index}").into(),
                        open,
                        cx,
                    ))
                }),
        )
        .when_some(fact.note.clone(), |column, note| {
            column.child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(4.))
                    .child(ui::xs(note).min_w_0())
                    .children(copy(
                        &fact.copy_note,
                        format!("delivery-copy-note:{section}:{index}"),
                        cx,
                    )),
            )
        })
        .children(fact.evidence.iter().map(|line| evidence(line)))
        .id(SharedString::from(format!(
            "delivery-fact:{section}:{index}"
        )))
        .test_support()
        .aria_label(format!("{}: {}", fact.label, fact.value))
        .aria_description(description);
    div()
        .flex()
        .py(px(6.))
        .when(stacked, |row| row.flex_col())
        .when(!stacked, |row| row.gap(px(8.)))
        .child(if stacked {
            label
        } else {
            label.w(px(112.)).flex_none()
        })
        .child(value)
}
