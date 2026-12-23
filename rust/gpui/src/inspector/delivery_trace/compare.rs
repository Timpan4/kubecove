//! The delivery of two copies side by side, above their YAML diff, mirroring
//! `DeliveryCompare.svelte` and `delivery-compare.ts`: what each side runs, what its controller
//! applied and which object holds the next change.
//!
//! Each side keeps its own trace, read by the exact context and UID of the copy the user picked.
//! The comparison owns both reads, so choosing another copy or closing the panel cancels them.

mod images;
mod sources;

use super::super::Inspector;
use super::super::request::Fetch;
use super::model::{self, Badge, Fact, Inspect, Open, short_hashes};
use super::objects::{self, object_label, object_resource};
use super::{copy, evidence, inspect_action, state_badge};
use crate::preferences::TimestampTimezone;
use crate::targets::TestSupportExt;
use crate::theme::{MONO, Palette, Tokens};
use crate::ui;
use gpui_kit::{Context, Div, SharedString, div, prelude::*, px};
use kubecove_lib::models::{
    AppError, AppErrorKind, DeliveryClaimConfirmation, DeliveryIdentity, DeliveryState,
    DeliveryTrace, DeliveryTraceTarget, ResourceSummary, redact_sensitive_detail,
};
use std::{cell::RefCell, rc::Rc};

pub(in crate::inspector) struct DeliveryComparison {
    sides: [Side; 2],
    /// The rendered text, rebuilt after a reply or when the timezone preference changes.
    view: RefCell<Option<(TimestampTimezone, Rc<View>)>>,
}

struct Side {
    row: ResourceSummary,
    read: Fetch<DeliveryTrace>,
}

/// What is known about one side now.
#[derive(Clone, Copy)]
enum SideRead<'a> {
    Loading,
    Failed(&'a str),
    Read(&'a DeliveryTrace),
}

impl Side {
    fn known(&self) -> SideRead<'_> {
        match &self.read {
            Fetch::Ready(trace) => SideRead::Read(trace),
            Fetch::Failed(message) => SideRead::Failed(message),
            Fetch::Idle | Fetch::Loading { .. } => SideRead::Loading,
        }
    }
}

/// One side under the name its sentences use.
#[derive(Clone, Copy)]
struct Named<'a> {
    name: &'a str,
    read: SideRead<'a>,
}

#[derive(Debug, PartialEq)]
struct Statement {
    headline: String,
    lines: Vec<String>,
}

impl Statement {
    fn new(headline: String) -> Self {
        Self {
            headline,
            lines: Vec::new(),
        }
    }
}

struct View {
    images: Statement,
    sources: Statement,
    sides: [SideView; 2],
}

struct SideView {
    title: String,
    object: String,
    identity: String,
    state: Option<DeliveryState>,
    loading: bool,
    failure: Option<String>,
    notes: Vec<String>,
    controllers: Vec<ControllerView>,
    blockers: Vec<model::BlockerView>,
    gaps: Vec<String>,
}

struct ControllerView {
    title: String,
    /// The controller's own state, when it is not the side's.
    state: Option<&'static str>,
    revisions: Vec<Fact>,
}

fn is_identified(trace: &DeliveryTrace) -> bool {
    matches!(
        trace.identity,
        DeliveryIdentity::Verified | DeliveryIdentity::NameOnly
    )
}

fn failure(error: AppError) -> String {
    match error.kind {
        AppErrorKind::Forbidden => {
            "Access denied. You have no permission to read this copy's delivery.".into()
        }
        AppErrorKind::NotFound => "Not found. This copy no longer exists.".into(),
        AppErrorKind::Cancelled => {
            "The read was cancelled. Compare again to read this copy.".into()
        }
        _ => format!(
            "The read failed: {}",
            redact_sensitive_detail(&error.message)
        ),
    }
}

/// Accepts a trace only for the copy it was requested for. A replaced copy is a result of its own.
fn accept(
    row: &ResourceSummary,
    result: Result<DeliveryTrace, AppError>,
) -> Result<DeliveryTrace, String> {
    let trace = result.map_err(failure)?;
    let target = &trace.target;
    let same = trace.cluster == row.cluster
        && target.kind == row.kind
        && target.namespace == row.namespace
        && target.name == row.name;
    let other_uid =
        trace.identity == DeliveryIdentity::Verified && row.uid.is_some() && target.uid != row.uid;
    if same && !other_uid {
        Ok(trace)
    } else {
        Err("The reply describes a different object, so it is not shown.".into())
    }
}

/// The context of each side, with its namespace and name when both are in one context.
fn side_name(row: &ResourceSummary, other: &ResourceSummary) -> String {
    if row.cluster == other.cluster {
        let namespace = row.namespace.as_deref().unwrap_or_default();
        format!("{} {namespace}/{}", row.cluster, row.name)
    } else {
        row.cluster.clone()
    }
}

fn view(sides: &[Side; 2], timezone: TimestampTimezone) -> View {
    let [left, right] = sides;
    let (left_name, right_name) = (
        side_name(&left.row, &right.row),
        side_name(&right.row, &left.row),
    );
    let (a, b) = (
        Named {
            name: &left_name,
            read: left.known(),
        },
        Named {
            name: &right_name,
            read: right.known(),
        },
    );
    View {
        images: images::compare(a, b),
        sources: sources::compare(a, b),
        sides: [
            side_view("This copy", left, false, timezone),
            side_view("Selected copy", right, true, timezone),
        ],
    }
}

fn side_view(role: &str, side: &Side, open_target: bool, timezone: TimestampTimezone) -> SideView {
    let row = &side.row;
    let known = side.known();
    let trace = match known {
        SideRead::Read(trace) => Some(trace),
        _ => None,
    };
    let uid = row
        .uid
        .as_ref()
        .or_else(|| trace.and_then(|trace| trace.target.uid.as_ref()));
    let mut shown = SideView {
        title: format!("{role} · {}", row.cluster),
        object: objects::label(&row.kind, row.namespace.as_deref(), &row.name),
        identity: uid.map_or_else(
            || "Matched by name only. No UID was available to verify this object.".into(),
            |uid| format!("UID {uid}"),
        ),
        state: None,
        loading: matches!(known, SideRead::Loading),
        failure: match known {
            SideRead::Failed(message) => Some(message.to_owned()),
            _ => None,
        },
        notes: Vec::new(),
        controllers: Vec::new(),
        blockers: Vec::new(),
        gaps: Vec::new(),
    };
    let Some(trace) = trace else {
        return shown;
    };
    let text = model::view(trace, timezone);
    shown.state = Some(trace.state);
    shown.notes = notes(trace);
    shown.gaps = text
        .gaps
        .into_iter()
        .map(|(reason, detail)| format!("{reason}{detail}"))
        .collect();
    shown.controllers = text
        .sections
        .into_iter()
        // Only a controller's own section has a badge. Its parents have a section without one.
        .filter_map(|section| {
            let label = match section.badge? {
                Badge::State(state) => model::state_label(state),
                Badge::ReportsDelivered => "Reports delivered",
            };
            let differs = label != model::state_label(trace.state);
            Some(ControllerView {
                state: (differs || trace.controllers.len() > 1).then_some(label),
                revisions: applied_and_available(section.facts),
                title: section.title,
            })
        })
        .collect();
    let raw = trace.controllers.iter().flat_map(|item| &item.blockers);
    shown.blockers = text
        .blockers
        .into_iter()
        .zip(raw)
        .map(|(mut blocker, raw)| {
            // The trace's own target is already open for this copy, and not for the selected one.
            if open_target && matches!(blocker.inspect, Inspect::Here) {
                let label = format!("Inspect {}", object_label(&raw.inspect));
                blocker.inspect = match object_resource(&raw.inspect) {
                    Some(resource) => Inspect::Open(Open { label, resource }),
                    None => Inspect::Named(label),
                };
            }
            blocker
        })
        .collect();
    shown
}

fn notes(trace: &DeliveryTrace) -> Vec<String> {
    let mut notes = Vec::new();
    if trace.controllers.is_empty() {
        notes.push(trace.summary.clone());
    }
    if trace.claims_conflict {
        notes.push(
            "More than one controller claims this object. Each can overwrite the other.".into(),
        );
    }
    for claim in &trace.claims {
        let owner = objects::label(&claim.kind, claim.namespace.as_deref(), &claim.name);
        match claim.confirmation {
            DeliveryClaimConfirmation::Confirmed => {}
            DeliveryClaimConfirmation::NotReported => {
                notes.push(format!("{owner} does not list this object."));
            }
            DeliveryClaimConfirmation::Unknown => notes.push(format!(
                "Whether {owner} lists this object could not be checked."
            )),
        }
    }
    if trace.state == DeliveryState::Unverified && images::runs_ready(trace) {
        notes.push("Ready Pods do not prove that a revision was delivered.".into());
    }
    notes
}

fn applied_and_available(facts: Vec<Fact>) -> Vec<Fact> {
    let (mut applied, mut available) = (Vec::new(), Vec::new());
    for fact in facts {
        let is = |label: &str| {
            fact.label
                .strip_prefix(label)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(", source "))
        };
        if is("Applied") {
            applied.push(fact);
        } else if is("Available") {
            available.push(fact);
        }
    }
    for (label, found) in [("Applied", &mut applied), ("Available", &mut available)] {
        if found.is_empty() {
            found.push(Fact {
                label: label.into(),
                value: "Not reported".into(),
                ..Default::default()
            });
        }
    }
    applied.append(&mut available);
    applied
}

impl Inspector {
    /// Reads both copies' traces. `None` for a kind that no delivery trace covers.
    pub(in crate::inspector) fn read_delivery_comparison(
        &self,
        focus: &ResourceSummary,
        candidate: &ResourceSummary,
        cx: &mut Context<Self>,
    ) -> Option<DeliveryComparison> {
        let target = |row: &ResourceSummary| objects::target(row, row.uid.clone());
        let targets = [target(focus)?, target(candidate)?];
        let [left, right] = targets;
        Some(DeliveryComparison {
            sides: [
                self.read_delivery_side(0, focus, left, cx),
                self.read_delivery_side(1, candidate, right, cx),
            ],
            view: RefCell::default(),
        })
    }

    fn read_delivery_side(
        &self,
        index: usize,
        row: &ResourceSummary,
        target: DeliveryTraceTarget,
        cx: &mut Context<Self>,
    ) -> Side {
        let read = self.timings.measure(
            "get_delivery_trace",
            self.backend.delivery_trace(row.cluster.clone(), target),
        );
        // The side owns this task, so it can only settle the comparison that started it.
        let task = cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(comparison) = this.delivery_comparison_mut() {
                    let side = &mut comparison.sides[index];
                    side.read = match accept(&side.row, result) {
                        Ok(trace) => Fetch::Ready(trace),
                        Err(message) => Fetch::Failed(message),
                    };
                    comparison.view.take();
                    cx.notify();
                }
            });
        });
        Side {
            row: row.clone(),
            read: Fetch::start(task),
        }
    }
}

impl DeliveryComparison {
    fn view(&self, timezone: TimestampTimezone) -> Rc<View> {
        let mut cached = self.view.borrow_mut();
        match &*cached {
            Some((zone, view)) if *zone == timezone => view.clone(),
            _ => {
                let view = Rc::new(view(&self.sides, timezone));
                *cached = Some((timezone, view.clone()));
                view
            }
        }
    }

    pub(in crate::inspector) fn section(
        &self,
        timezone: TimestampTimezone,
        cx: &mut Context<Inspector>,
    ) -> impl IntoElement + use<> {
        let view = self.view(timezone);
        div()
            .id("delivery-compare")
            .test_support()
            .aria_label("Delivery comparison")
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(statement("delivery-compare-images", &view.images))
            .child(statement("delivery-compare-source", &view.sources))
            .child(
                div().flex().flex_wrap().gap(px(8.)).children(
                    view.sides
                        .iter()
                        .enumerate()
                        .map(|(index, side)| side_card(index, side, cx)),
                ),
            )
    }
}

fn line(text: &str) -> Div {
    ui::xs(text.to_owned()).w_full().min_w_0()
}

fn statement(id: &'static str, statement: &Statement) -> impl IntoElement + use<> {
    div()
        .id(id)
        .test_support()
        .aria_label(statement.headline.clone())
        .aria_description(statement.lines.join("\n"))
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            ui::medium(ui::sm(statement.headline.clone()))
                .w_full()
                .min_w_0(),
        )
        .children(statement.lines.iter().map(|text| ui::muted(line(text))))
}

fn side_card(
    index: usize,
    side: &SideView,
    cx: &mut Context<Inspector>,
) -> impl IntoElement + use<> {
    div()
        .id(SharedString::from(format!("delivery-compare-side:{index}")))
        .test_support()
        .aria_label(side.title.clone())
        .aria_description(side_text(side))
        .flex_1()
        .min_w(px(220.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .p(px(8.))
        .rounded(px(8.))
        .border_1()
        .border_color(Tokens::border())
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .child(ui::medium(ui::xs(side.title.clone())).min_w_0())
                .when_some(side.state, |row, state| {
                    row.child(state_badge(
                        state,
                        format!("delivery-compare-state:{index}").into(),
                    ))
                }),
        )
        .child(
            div()
                .child(ui::muted(line(&side.object)))
                .child(ui::muted(line(&side.identity))),
        )
        .when(side.loading, |card| {
            card.child(ui::muted(line("Reading delivery…")))
        })
        .when_some(side.failure.as_ref(), |card, text| {
            card.child(line(text).text_color(Tokens::destructive()))
        })
        .children(side.notes.iter().map(|text| line(text)))
        .children(
            side.controllers
                .iter()
                .enumerate()
                .map(|(row, controller)| controller_block((index, row), controller, cx)),
        )
        .children(
            side.blockers
                .iter()
                .enumerate()
                .map(|(row, blocker)| blocker_block((index, row), blocker, cx)),
        )
        .when(!side.gaps.is_empty(), |card| {
            card.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .p(px(8.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(Palette::amber500(0.35))
                    .bg(Palette::amber500(0.05))
                    .child(ui::semibold(line("Missing evidence")))
                    .children(side.gaps.iter().map(|text| line(text))),
            )
        })
}

fn revision_line(fact: &Fact) -> String {
    format!("{}: {}", fact.label, fact.value)
}

/// Every line of the card, for assistive technology and the shared scenarios.
fn side_text(side: &SideView) -> String {
    let mut lines = vec![side.object.clone(), side.identity.clone()];
    if side.loading {
        lines.push("Reading delivery…".into());
    }
    lines.extend(side.failure.clone());
    lines.extend(side.notes.iter().cloned());
    for controller in &side.controllers {
        lines.push(controller_title(controller));
        for fact in &controller.revisions {
            lines.push(revision_line(fact));
            lines.extend(fact.evidence.iter().cloned());
        }
    }
    for blocker in &side.blockers {
        lines.extend([blocker.title.clone(), blocker.message.clone()]);
        lines.extend(blocker.note.clone());
        lines.extend(blocker.next_eligible.clone());
        lines.extend(blocker.evidence.iter().cloned());
    }
    lines.extend(side.gaps.iter().cloned());
    lines.join("\n")
}

fn controller_title(controller: &ControllerView) -> String {
    match controller.state {
        Some(state) => format!("{} · {state}", controller.title),
        None => controller.title.clone(),
    }
}

fn controller_block(
    (side, index): (usize, usize),
    controller: &ControllerView,
    cx: &mut Context<Inspector>,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .pt(px(8.))
        .border_t_1()
        .border_color(Tokens::border())
        .child(ui::semibold(line(&controller_title(controller))))
        .children(controller.revisions.iter().enumerate().map(|(row, fact)| {
            let value = line(&fact.value)
                .flex_1()
                .when(!fact.evidence.is_empty(), |value| value.font_family(MONO));
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .gap(px(4.))
                        .child(ui::muted(ui::xs(format!("{}:", fact.label))).flex_none())
                        .child(value)
                        .children(copy(
                            &fact.copy_value,
                            format!("delivery-compare-copy:{side}:{index}:{row}"),
                            cx,
                        )),
                )
                .children(fact.evidence.iter().map(|text| evidence(text)))
        }))
}

fn blocker_block(
    (side, index): (usize, usize),
    blocker: &model::BlockerView,
    cx: &mut Context<Inspector>,
) -> Div {
    let (border, background) = if blocker.neutral {
        (Tokens::border(), Tokens::background())
    } else {
        (
            Tokens::destructive().opacity(0.3),
            Tokens::destructive().opacity(0.05),
        )
    };
    div()
        .flex()
        .flex_col()
        .items_start()
        .gap(px(6.))
        .p(px(8.))
        .rounded(px(8.))
        .border_1()
        .border_color(border)
        .bg(background)
        .child(ui::semibold(line(&blocker.title)))
        .child(line(&blocker.message))
        .children(blocker.note.iter().map(|text| ui::muted(line(text))))
        .children(
            blocker
                .next_eligible
                .iter()
                .map(|text| ui::semibold(line(text))),
        )
        .children(blocker.evidence.iter().map(|text| evidence(text)))
        .children(inspect_action(
            format!("delivery-compare-inspect:{side}:{index}").into(),
            &blocker.inspect,
            cx,
        ))
}

#[cfg(test)]
mod tests;
