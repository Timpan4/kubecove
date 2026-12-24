//! The comparison panel: one resource read beside a loaded copy of the same
//! kind. Both copies are read on the user's Compare or Refresh click, never on
//! selection. A copy must be the requested object, by identity and UID
//! (ADR 0033). A cancelled read leaves the panel idle (ADR 0009), and Secrets
//! are never compared (ADR 0014).

mod outcome;
mod path;

use super::Inspector;
use super::controls::{Variant, button, diff_pre};
use super::delivery_trace::compare::DeliveryComparison;
use super::detail::{Detail, ResourceDetail};
use super::request::Fetch;
use crate::preferences::TimestampTimezone;
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui;
use crate::unified_diff::{self, DiffLine};
use gpui_kit::{Context, Div, SharedString, div, prelude::*, px};
use kubecove_lib::models::{AppError, AppErrorKind, ResourceCompareSide, ResourceSummary};

const CANDIDATE_LIMIT: usize = 6;

/// What the panel says about how its copies are compared. The backend
/// normalizes each document before it reaches the panel.
const NORMALIZATION_NOTE: &str =
    "Excludes status, volatile metadata and the last-applied annotation. Owner UIDs are retained.";

/// Why one copy is not shown. Only `Cancelled` leaves the panel idle.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Unavailable {
    Denied,
    Missing,
    Stale(&'static str),
    Failed(String),
    Cancelled,
}

impl Unavailable {
    fn message(&self) -> String {
        match self {
            Self::Denied => "Permission denied to get this copy.".to_owned(),
            Self::Missing => "This copy no longer exists.".to_owned(),
            Self::Stale(reason) => (*reason).to_owned(),
            Self::Failed(message) => message.clone(),
            Self::Cancelled => "Cancelled.".to_owned(),
        }
    }
}

type SideRead = Result<ResourceCompareSide, Unavailable>;

/// Both copies of one comparison, with their diff when both were read.
struct Pair {
    left: SideRead,
    right: SideRead,
    diff: Vec<DiffLine>,
    identical: bool,
}

/// One open comparison. Its reads live in `reads`, so choosing another copy or
/// closing the panel cancels them.
pub(super) struct Comparison {
    focus: ResourceSummary,
    candidates: Vec<ResourceSummary>,
    offset: usize,
    more: bool,
    chosen: Option<usize>,
    reads: Fetch<Box<Pair>>,
    /// Both copies' delivery, which settles apart from their documents.
    delivery: Option<DeliveryComparison>,
    /// Both copies' configured path, for a Service or Ingress.
    path: Option<path::PathComparison>,
}

/// Accepts `side` only when it is the requested object: the same context, API
/// version, kind, namespace and name, and the same UID when the listed row had
/// one. A replaced object keeps its name but gets a new UID.
fn guard(side: ResourceCompareSide, expected: &ResourceSummary) -> SideRead {
    if side.kind == "Secret" {
        return Err(Unavailable::Failed(
            "Secret copies are not compared.".to_owned(),
        ));
    }
    let same_object = side.cluster == expected.cluster
        && side.kind == expected.kind
        && side.namespace == expected.namespace
        && side.name == expected.name
        && expected
            .api_version
            .as_deref()
            .is_none_or(|version| version == side.api_version);
    if !same_object {
        return Err(Unavailable::Stale(
            "The copy returned is a different object.",
        ));
    }
    match expected.uid.as_deref() {
        Some(uid) if uid != side.uid => Err(Unavailable::Stale(
            "The object was replaced since this list loaded. Refresh the list.",
        )),
        _ if side.uid.trim().is_empty()
            || side.api_version.trim().is_empty()
            || side.document.trim().is_empty()
            || chrono::DateTime::parse_from_rfc3339(&side.read_at).is_err() =>
        {
            Err(Unavailable::Failed(
                "The copy is incomplete and cannot be verified.".to_owned(),
            ))
        }
        _ => Ok(side),
    }
}

fn side(result: Result<ResourceCompareSide, AppError>, expected: &ResourceSummary) -> SideRead {
    match result {
        Ok(side) => guard(side, expected),
        Err(error) => Err(match error.kind {
            AppErrorKind::Forbidden => Unavailable::Denied,
            AppErrorKind::NotFound => Unavailable::Missing,
            AppErrorKind::Cancelled => Unavailable::Cancelled,
            _ => Unavailable::Failed(error.message),
        }),
    }
}

/// The line diff of two copies. `compact` names its headers for dry runs, so
/// they are renamed to the two copies here.
fn diff_lines(focus: &str, compared: &str) -> Vec<DiffLine> {
    let mut lines = unified_diff::compact(focus, compared);
    for (line, label) in lines
        .iter_mut()
        .zip(["--- focused copy", "+++ compared copy"])
    {
        line.text = label.into();
    }
    lines
}

/// Both copies with their diff. `None` when a read was cancelled, so the panel
/// returns to idle rather than showing a partial result.
fn pair(left: SideRead, right: SideRead) -> Option<Pair> {
    if matches!(left, Err(Unavailable::Cancelled)) || matches!(right, Err(Unavailable::Cancelled)) {
        return None;
    }
    let (diff, identical) = match (&left, &right) {
        (Ok(a), Ok(b)) if a.document == b.document => (Vec::new(), true),
        (Ok(a), Ok(b)) => (diff_lines(&a.document, &b.document), false),
        _ => (Vec::new(), false),
    };
    Some(Pair {
        left,
        right,
        diff,
        identical,
    })
}

/// Two objects are the same when they share a context, namespace and name.
fn is_same_object(a: &ResourceSummary, b: &ResourceSummary) -> bool {
    a.cluster == b.cluster && a.kind == b.kind && a.namespace == b.namespace && a.name == b.name
}

fn eligible(row: &ResourceSummary) -> bool {
    row.dynamic != Some(true)
        && row.kind != "Secret"
        && crate::backend::APPLICATION_KINDS.contains(&row.kind.as_str())
}

impl Inspector {
    fn comparison_mut(&mut self) -> Option<&mut Comparison> {
        let Detail::Ready(detail) = &mut self.detail else {
            return None;
        };
        detail.compare.as_mut()
    }

    pub(super) fn delivery_comparison_mut(&mut self) -> Option<&mut DeliveryComparison> {
        self.comparison_mut()?.delivery.as_mut()
    }

    fn open_comparison(&mut self, offset: usize, cx: &mut Context<Self>) {
        let Detail::Ready(detail) = &self.detail else {
            return;
        };
        let resource = &detail.data.summary;
        if !eligible(resource) {
            return;
        }
        let (candidates, more) = {
            let mut seen = std::collections::HashSet::new();
            let rows = || {
                self.observation
                    .rows()
                    .iter()
                    .chain(self.workspace_rows())
                    .filter(|row| {
                        eligible(row)
                            && row.kind == resource.kind
                            && row.api_version == resource.api_version
                            && !is_same_object(row, resource)
                    })
            };
            let same_namespace = |row: &&ResourceSummary| row.namespace == resource.namespace;
            let same_target =
                |row: &&ResourceSummary| same_namespace(row) && row.name == resource.name;
            let mut page = rows()
                .filter(same_target)
                .chain(rows().filter(|row| same_namespace(row) && !same_target(row)))
                .chain(rows().filter(|row| !same_namespace(row)))
                .filter(|row| seen.insert((&row.cluster, &row.namespace, &row.name)))
                .skip(offset);
            let candidates = page.by_ref().take(CANDIDATE_LIMIT).cloned().collect();
            let more = page.next().is_some();
            (candidates, more)
        };
        let mut focus = resource.clone();
        if let Some(uid) = &detail.listed_uid {
            focus.uid = Some(uid.clone());
        }
        let Detail::Ready(detail) = &mut self.detail else {
            return;
        };
        detail.compare = Some(Comparison {
            focus,
            candidates,
            offset,
            more,
            chosen: None,
            reads: Fetch::Idle,
            delivery: None,
            path: None,
        });
        cx.notify();
    }

    /// Picks the copy to compare with. A different choice cancels the reads of
    /// the previous choice and clears its result.
    pub(super) fn choose_comparison(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(state) = self.comparison_mut() else {
            return;
        };
        if state.chosen == Some(index) || index >= state.candidates.len() {
            return;
        }
        state.chosen = Some(index);
        state.reads = Fetch::Idle;
        state.delivery = None;
        state.path = None;
        cx.notify();
    }

    /// Reads both copies on an explicit Compare or Refresh click. Dropping the
    /// previous state cancels any read still running.
    pub(super) fn start_comparison(&mut self, cx: &mut Context<Self>) {
        let backend = self.backend.clone();
        let Some(state) = self.comparison_mut() else {
            return;
        };
        let Some(candidate) = state
            .chosen
            .and_then(|index| state.candidates.get(index))
            .cloned()
        else {
            return;
        };
        if state.reads.loading() {
            return;
        }
        let focus = state.focus.clone();
        let delivery = self.read_delivery_comparison(&focus, &candidate, cx);
        let path = self.read_path_comparison(&focus, &candidate, cx);
        let focus_read = backend.compare_side(focus.clone());
        let candidate_read = backend.compare_side(candidate.clone());
        let task = cx.spawn(async move |this, cx| {
            let (left, right) = futures_util::future::join(focus_read, candidate_read).await;
            let prepared = cx
                .background_executor()
                .spawn(async move { pair(side(left, &focus), side(right, &candidate)) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(state) = this.comparison_mut() else {
                    return;
                };
                state.reads = match prepared {
                    Some(pair) => Fetch::Ready(Box::new(pair)),
                    None => {
                        state.delivery = None;
                        state.path = None;
                        Fetch::Idle
                    }
                };
                cx.notify();
            });
        });
        let Some(state) = self.comparison_mut() else {
            return;
        };
        state.reads = Fetch::start(task);
        state.delivery = delivery;
        state.path = path;
        cx.notify();
    }

    /// Closes the panel. Dropping its state cancels any read still running.
    pub(super) fn close_comparison(&mut self, cx: &mut Context<Self>) {
        if let Detail::Ready(detail) = &mut self.detail {
            detail.compare = None;
        }
        cx.notify();
    }
}

pub(super) fn panel(
    detail: &ResourceDetail,
    timezone: TimestampTimezone,
    cx: &mut Context<Inspector>,
) -> Option<Div> {
    if !eligible(&detail.data.summary) {
        return None;
    }
    let Some(state) = &detail.compare else {
        return Some(
            div().flex().child(
                button(Variant::Outline, 24., false)
                    .id("compare-open")
                    .test_support()
                    .aria_label("Compare resources")
                    .child("Compare resources")
                    .on_click(cx.listener(|this, _, _, cx| this.open_comparison(0, cx))),
            ),
        );
    };
    let compare_enabled = state.chosen.is_some() && !state.reads.loading();
    Some(
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .p(px(8.))
            .rounded(px(8.))
            .border_1()
            .border_color(Tokens::border())
            .child(ui::medium(ui::sm("Compare with")))
            .child(candidate_list(state, cx))
            .child(actions(state, compare_enabled, cx))
            .children(
                state
                    .delivery
                    .as_ref()
                    .map(|delivery| delivery.section(timezone, cx)),
            )
            .children(state.path.as_ref().map(path::PathComparison::section))
            .child(outcome::body(state))
            .child(ui::muted(ui::xs(NORMALIZATION_NOTE))),
    )
}

fn candidate_list(state: &Comparison, cx: &mut Context<Inspector>) -> Div {
    if let Some(selected) = state.chosen.and_then(|index| state.candidates.get(index)) {
        return div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(ui::sm(candidate_title(selected)))
            .child(
                button(Variant::Outline, 24., false)
                    .id("compare-change")
                    .test_support()
                    .aria_label("Change")
                    .child("Change")
                    .on_click(cx.listener(|this, _, _, cx| this.open_comparison(0, cx))),
            );
    }
    let empty = state.candidates.is_empty();
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .when(empty, |list| {
            list.child(ui::muted(ui::sm("No other loaded copies of this kind.")))
        })
        .children(
            state
                .candidates
                .iter()
                .enumerate()
                .map(|(index, candidate)| candidate_row(index, candidate, cx)),
        )
        .when(state.offset > 0, |list| {
            list.child(page_button(
                "Previous",
                state.offset.saturating_sub(CANDIDATE_LIMIT),
                cx,
            ))
        })
        .when(state.more, |list| {
            list.child(page_button("Next", state.offset + CANDIDATE_LIMIT, cx))
        })
}

fn page_button(
    label: &'static str,
    offset: usize,
    cx: &mut Context<Inspector>,
) -> impl IntoElement {
    button(Variant::Outline, 24., false)
        .id(if label == "Next" {
            "compare-next"
        } else {
            "compare-previous"
        })
        .test_support()
        .role(gpui_kit::Role::Button)
        .aria_label(label)
        .child(label)
        .on_click(cx.listener(move |this, _, _, cx| this.open_comparison(offset, cx)))
}

fn candidate_title(candidate: &ResourceSummary) -> String {
    let place = match &candidate.namespace {
        Some(namespace) => format!("{namespace}/{}", candidate.name),
        None => candidate.name.clone(),
    };
    format!("{} · {place}", candidate.cluster)
}

fn candidate_row(
    index: usize,
    candidate: &ResourceSummary,
    cx: &mut Context<Inspector>,
) -> impl IntoElement + use<> {
    let title = candidate_title(candidate);
    div()
        .id(SharedString::from(format!("compare-candidate:{index}")))
        .test_support()
        .aria_label(title.clone())
        .flex()
        .flex_col()
        .cursor_pointer()
        .p(px(8.))
        .rounded(px(8.))
        .border_1()
        .border_color(Tokens::border())
        .hover(|row| row.bg(Tokens::muted().opacity(0.5)))
        .child(ui::sm(title))
        .child(ui::muted(ui::xs(candidate.kind.clone())).mt(px(2.)))
        .on_click(cx.listener(move |this, _, _, cx| this.choose_comparison(index, cx)))
}

fn actions(state: &Comparison, compare_enabled: bool, cx: &mut Context<Inspector>) -> Div {
    let (run_id, run_label) = if state.reads.ready().is_some() {
        ("compare-refresh", "Refresh comparison")
    } else {
        ("compare-run", "Compare")
    };
    let run = button(Variant::Default, 24., !compare_enabled)
        .id(run_id)
        .test_support()
        .aria_label(run_label)
        .child(run_label)
        .on_click(cx.listener(|this, _, _, cx| this.start_comparison(cx)));
    let close = button(Variant::Ghost, 24., false)
        .id("compare-close")
        .test_support()
        .aria_label("Close comparison")
        .child("Close comparison")
        .on_click(cx.listener(|this, _, _, cx| this.close_comparison(cx)));
    div().flex().flex_wrap().gap(px(8.)).child(run).child(close)
}
