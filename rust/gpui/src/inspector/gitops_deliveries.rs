//! The delivery list of every workspace context, as `DeliveryListSurface.svelte`.
//!
//! The primary context's rows come from the GitOps page's inventory. Each other context has its
//! own read, so one slow or denied context holds back no other.

use super::{Inspector, delivery_ui as dui, request::Query, surface::small_button};
use crate::deliveries::{self as model, Context as Read, ContextDeliveries, Entry, Grouping, Row};
use crate::focus_reveal::RevealFocusExt as _;
use crate::gitops_surface::Focus;
use crate::targets::TestSupportExt;
use crate::theme::{MONO, Palette, Tokens};
use crate::ui;
use crate::{control_motion, inspector::controls};
use chrono::{DateTime, Utc};
use gpui_kit::{
    AnyElement, Context, Div, FontWeight, ListAlignment, ListState, SharedString, Window, div,
    list, prelude::*, px,
};
use std::sync::Arc;

/// The web queries' `staleTime`.
const STALE_SECONDS: i64 = 15;
/// `@min-[42rem]` puts the five facts on one line.
const WIDE: f32 = 672.;

#[derive(Default)]
struct ContextRead {
    context: String,
    load: Query<Arc<ContextDeliveries>>,
    /// When the shown read settled. `None` reads again.
    read_at: Option<DateTime<Utc>>,
}

pub(super) struct Deliveries {
    /// The workspace contexts besides the primary one.
    reads: Vec<ContextRead>,
    grouping: Grouping,
    revision: u64,
    /// The inventory and read revisions `contexts`, `rows` and `entries` were built from.
    built: Option<(u64, u64, Vec<String>)>,
    contexts: Vec<Read>,
    rows: Vec<Row>,
    entries: Vec<Entry>,
    list: ListState,
    wide: bool,
}

impl Default for Deliveries {
    fn default() -> Self {
        Self {
            reads: Vec::new(),
            grouping: Grouping::default(),
            revision: 0,
            built: None,
            contexts: Vec::new(),
            rows: Vec::new(),
            entries: Vec::new(),
            list: ListState::new(0, ListAlignment::Top, px(400.)),
            wide: true,
        }
    }
}

impl Deliveries {
    /// Drops every row: a changed kubeconfig source can give a context name another cluster.
    pub(super) fn forget(&mut self) {
        self.reads.clear();
        self.revision += 1;
    }

    pub(super) fn invalidate(&mut self) {
        for read in &mut self.reads {
            read.read_at = None;
        }
    }

    pub(super) fn invalidate_stale(&mut self) {
        let now = Utc::now();
        for read in &mut self.reads {
            read.read_at = read
                .read_at
                .filter(|at| (now - *at).num_seconds() < STALE_SECONDS);
        }
    }

    /// The page opened on another sidebar node.
    pub(super) fn reopen(&mut self) {
        self.invalidate_stale();
        self.list.scroll_to(Default::default());
    }

    /// Leaving the page cancels the reads in flight, which start again on return.
    pub(super) fn cancel(&mut self) {
        for read in &mut self.reads {
            read.load.cancel();
        }
    }

    fn fetching(&self) -> bool {
        self.reads.iter().any(|read| read.load.fetching())
    }

    fn rebuild(&mut self) {
        self.rows = model::rows(&self.contexts);
        self.entries = model::entries(&self.rows, self.grouping, &self.contexts);
        // Rows differ in height, so a change measures them again and keeps the position.
        let position = self.list.logical_scroll_top();
        self.list.reset(self.entries.len() + 1);
        self.list.scroll_to(position);
    }
}

fn line(id: impl Into<SharedString>, content: String) -> Div {
    div().min_w_0().child(
        div()
            .id(id.into())
            .test_support()
            .aria_label(content.clone())
            .child(ui::xs(content)),
    )
}

fn badge(row: &Row) -> Div {
    match model::problem_style(row.facts.problem) {
        (label, Some(tone)) => ui::status_badge(tone, label),
        (label, None) => ui::badge(
            (
                Palette::sky500(0.3),
                Palette::sky500(0.15),
                Palette::sky300(),
            ),
            label,
        ),
    }
}

impl Inspector {
    /// Starts the reads a render finds missing, one per context.
    fn sync_deliveries(&mut self, cx: &mut Context<Self>) {
        let contexts = self.workspace_contexts();
        let primary = self.scope.context.clone();
        let state = &mut self.gitops_page.deliveries;
        state
            .reads
            .retain(|read| read.context != primary && contexts.contains(&read.context));
        for context in contexts.iter().filter(|context| **context != primary) {
            let index = state.reads.iter().position(|read| read.context == *context);
            let index = index.unwrap_or_else(|| {
                state.reads.push(ContextRead {
                    context: context.clone(),
                    ..Default::default()
                });
                state.reads.len() - 1
            });
            let read = &mut state.reads[index];
            if read.read_at.is_some() || read.load.fetching() {
                continue;
            }
            let context = context.clone();
            let backend = self.backend.clone();
            let task = cx.spawn(async move |this, cx| {
                let target = context.clone();
                let result = crate::read_retry::read_with_partial(
                    cx.background_executor().clone(),
                    move || backend.deliveries(target.clone()),
                    ContextDeliveries::error,
                )
                .await;
                let _ = this.update(cx, |this, cx| {
                    let state = &mut this.gitops_page.deliveries;
                    let Some(read) = state.reads.iter_mut().find(|read| read.context == context)
                    else {
                        return;
                    };
                    let result = result.map(|deliveries| match read.load.data() {
                        Some(earlier) => {
                            Arc::new(deliveries.keep_earlier(earlier.as_ref().clone()))
                        }
                        None => Arc::new(deliveries),
                    });
                    read.read_at = Some(Utc::now());
                    read.load.settle(result);
                    state.revision += 1;
                    cx.notify();
                });
            });
            read.load.start(task);
        }
        let key = (self.gitops.revision, state.revision, contexts);
        if state.built.as_ref() == Some(&key) {
            return;
        }
        let read_at = self.gitops.read_at();
        let state = &mut self.gitops_page.deliveries;
        state.contexts = key
            .2
            .iter()
            .map(|context| {
                let deliveries = if *context == primary {
                    let (data, error) = (self.gitops.inventory(), self.gitops.error());
                    (data.is_some() || error.is_some()).then(|| {
                        Arc::new(ContextDeliveries::from_inventory(
                            context, data, error, read_at,
                        ))
                    })
                } else {
                    let read = state.reads.iter().find(|read| read.context == *context);
                    read.and_then(|read| match read.load.settled()? {
                        Ok(deliveries) => Some(deliveries.clone()),
                        // The whole read failed, as when the server connection is gone.
                        Err(error) => Some(Arc::new(ContextDeliveries::from_inventory(
                            context,
                            None,
                            Some(error),
                            None,
                        ))),
                    })
                };
                (context.clone(), deliveries)
            })
            .collect();
        state.built = Some(key);
        state.rebuild();
    }

    fn refresh_deliveries(&mut self, cx: &mut Context<Self>) {
        self.gitops_page.deliveries.invalidate();
        self.load_gitops(true, cx);
        cx.notify();
    }

    pub(super) fn deliveries_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.sync_deliveries(cx);
        let wide = self.frame_width(window) >= WIDE;
        let state = &mut self.gitops_page.deliveries;
        if state.wide != wide {
            state.wide = wide;
            state.list.remeasure();
        }
        div()
            .id("gitops-list")
            .test_support()
            .size_full()
            .child(
                list(
                    state.list.clone(),
                    cx.processor(|this: &mut Inspector, index: usize, _, cx| {
                        let item = match index.checked_sub(1) {
                            None => this.deliveries_header(cx),
                            Some(entry) => this.delivery_entry(entry, cx),
                        };
                        item.w_full().px(px(20.)).into_any_element()
                    }),
                )
                .size_full(),
            )
            .reveal_focus_in_list(&state.list)
            .into_any_element()
    }

    fn deliveries_header(&self, cx: &mut Context<Self>) -> Div {
        let state = &self.gitops_page.deliveries;
        let fetching = state.fetching() || self.gitops.fetching();
        let refresh = small_button(Some("refresh-cw"), "Refresh deliveries")
            .id("deliveries-refresh")
            .test_support()
            .h(px(28.))
            .when(fetching, |button| button.opacity(0.5))
            .when(!fetching, |button| {
                button.on_click(cx.listener(|this, _, _, cx| this.refresh_deliveries(cx)))
            });
        let back = controls::button(controls::Variant::Ghost, 24., false)
            .child(ui::icon("arrow-left", 12., Tokens::foreground()))
            .child(format!("GitOps in {}", self.scope.context))
            .id("deliveries-back")
            .test_support()
            .on_click(cx.listener(|this, _, _, cx| this.open_gitops(Focus::Section, cx)));
        let actions = vec![refresh.into_any_element(), back.into_any_element()];
        let coverage: Vec<_> = state.contexts.iter().map(model::coverage).collect();
        let (complete, headline) = model::headline(&coverage);
        let cut = model::cut_notice(&state.rows);
        let empty = state.rows.is_empty().then_some(if complete {
            "No Applications, Kustomizations or HelmReleases in these contexts."
        } else {
            "No delivery could be read yet."
        });
        let contexts = coverage.iter().map(|item| self.delivery_coverage(item));
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .pt(px(20.))
            .pb(px(12.))
            .child(dui::frame_header("git-branch", "All deliveries", actions))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .px(px(12.))
                    .py(px(10.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(Tokens::border())
                    .bg(Tokens::card())
                    .shadow_sm()
                    .child(
                        line("deliveries-headline", headline)
                            .font_weight(FontWeight::MEDIUM)
                            .when(!complete, |line| line.text_color(Palette::amber300())),
                    )
                    .children(contexts)
                    .child(ui::muted(ui::xs("Taken from the last report of each controller, without reading live Pods. Open a row for its delivery trace. Controller health is on the GitOps page of the primary context."))),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        line("deliveries-totals", model::totals(&state.rows))
                            .text_color(Tokens::muted_foreground()),
                    )
                    .child(self.delivery_grouping(cx)),
            )
            .children(cut.map(|cut| line("deliveries-cut", cut).text_color(Palette::amber300())))
            .children(empty.map(|text| {
                div()
                    .py(px(32.))
                    .flex()
                    .justify_center()
                    .child(ui::muted(ui::sm(text)))
            }))
    }

    fn delivery_coverage(&self, item: &model::Coverage) -> Div {
        let context = &item.context;
        let read = item
            .read_at
            .and_then(|at| self.exact_timestamp_seconds(&at.to_rfc3339()))
            .map(|time| ui::muted(ui::xs(format!("read {time}"))));
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_x(px(8.))
                    .child(ui::medium(ui::xs(context.clone())))
                    .child(
                        line(
                            format!("deliveries-summary:{context}"),
                            item.summary.clone(),
                        )
                        .text_color(Tokens::muted_foreground()),
                    )
                    .children(read),
            )
            .children(item.gaps.iter().enumerate().map(|(index, gap)| {
                line(format!("deliveries-gap:{context}:{index}"), gap.clone())
                    .text_color(Palette::amber300())
            }))
    }

    /// `SegmentedControl` with the three groupings.
    fn delivery_grouping(&self, cx: &mut Context<Self>) -> Div {
        let active = self.gitops_page.deliveries.grouping;
        let slide = control_motion::Slide::new();
        let selected = Grouping::ALL
            .iter()
            .position(|(grouping, _)| *grouping == active)
            .unwrap_or_default();
        div()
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
                "segment-pill:deliveries",
                selected,
            ))
            .children(Grouping::ALL.map(|(grouping, label)| {
                let on = grouping == active;
                let segment = div()
                    .id(SharedString::from(format!("deliveries-group-by:{label}")))
                    .test_support()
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
                        this.gitops_page.deliveries.grouping = grouping;
                        this.gitops_page.deliveries.rebuild();
                        cx.notify();
                    }));
                let segment = control_motion::eased(
                    SharedString::from(format!("segment:deliveries:{label}")),
                    on,
                    move |on| controls::segment(segment, on),
                );
                slide.option(on, segment)
            }))
    }

    fn delivery_entry(&self, index: usize, cx: &mut Context<Self>) -> Div {
        let state = &self.gitops_page.deliveries;
        let first = index == 0;
        let last = index + 1 == state.entries.len();
        let Some(entry) = state.entries.get(index) else {
            return div();
        };
        let body = match entry {
            Entry::Group { label, count } => div()
                .id(SharedString::from(format!("delivery-group:{label}")))
                .test_support()
                .aria_label(format!("{label} {count}"))
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(12.))
                .py(px(6.))
                .bg(Tokens::muted().opacity(0.6))
                .child(ui::semibold(ui::xs(label.clone())))
                .child(ui::muted(ui::xs(count.to_string())))
                .into_any_element(),
            Entry::Row(row) => match state.rows.get(*row) {
                Some(row) => delivery_row(row, state.wide, cx),
                None => div().into_any_element(),
            },
        };
        // The list is one bordered block drawn item by item.
        div().when(last, |item| item.pb(px(20.))).child(
            div()
                .border_x_1()
                .border_b_1()
                .border_color(Tokens::border())
                .overflow_hidden()
                .when(first, |item| item.border_t_1().rounded_t(px(10.)))
                .when(last, |item| item.rounded_b(px(10.)))
                .child(body),
        )
    }
}

fn delivery_row(row: &Row, wide: bool, cx: &mut Context<Inspector>) -> AnyElement {
    let target = row.resource.clone();
    let facts = row.facts().map(|(label, value)| {
        div()
            .min_w_0()
            .map(|fact| {
                if wide {
                    fact.flex_1().flex_basis(px(0.))
                } else {
                    fact.w_1_2().pr(px(16.))
                }
            })
            .child(ui::muted(ui::text(
                label,
                crate::design::tokens::LABEL,
                14.,
            )))
            .child(ui::xs(value.to_owned()))
    });
    div()
        .id(SharedString::from(format!(
            "delivery-row:{}:{}:{}:{}",
            row.context,
            row.resource.kind,
            row.namespace(),
            row.resource.name
        )))
        .test_support()
        .role(gpui_kit::Role::Button)
        .aria_label(row.label())
        .focusable()
        .tab_index(0)
        .cursor_pointer()
        .flex()
        .flex_col()
        .px(px(12.))
        .py(px(10.))
        .hover(|row| row.bg(Tokens::muted().opacity(0.4)))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x(px(8.))
                .gap_y(px(4.))
                .child(badge(row))
                .child(ui::medium(ui::sm(row.resource.name.clone())).min_w_0())
                .child(ui::muted(ui::xs(format!(
                    "{} in {}",
                    row.resource.kind,
                    row.namespace()
                ))))
                .child(
                    ui::medium(ui::xs(row.context.clone()))
                        .px(px(6.))
                        .py(px(2.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(Tokens::border()),
                )
                .child(
                    ui::muted(ui::text(format!("UID {}", row.uid()), 11., 16.)).font_family(MONO),
                ),
        )
        .child(ui::xs(row.facts.reason.clone()).mt(px(6.)))
        .child(
            div()
                .mt(px(8.))
                .flex()
                .when(!wide, |facts| facts.flex_wrap().gap_y(px(6.)))
                .when(wide, |facts| facts.gap_x(px(16.)))
                .children(facts),
        )
        .on_click(cx.listener(move |this, _, window, cx| {
            this.open_resource_on(target.clone(), None, window, cx);
        }))
        .into_any_element()
}
