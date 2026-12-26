//! The "Used by" section of the Details tab, mirroring `SourceConsumers.svelte`: every object that
//! takes content from the open source, in each context of the workspace.
//!
//! The read belongs to the open detail, so closing it or opening another object cancels the read.

mod model;

use super::Inspector;
use super::controls::{Variant, button};
use super::detail::{Detail, DetailTab, ResourceDetail};
use super::friendly_error;
use super::overlay_motion::Tooltip;
use super::request::Query;
use crate::preferences::TimestampTimezone;
use crate::targets::TestSupportExt;
use crate::theme::{MONO, Palette, Tokens};
use crate::ui::{self, Tone};
use gpui_kit::{AnyElement, Context, Div, SharedString, div, prelude::*, px};
use kubecove_lib::models::{SourceConsumers, SourceConsumersScope, SourceConsumersTarget};
use model::{Row, View};

pub(super) struct Consumers {
    target: SourceConsumersTarget,
    /// The object declares its sources instead of being one, so the lookup waits for a request.
    on_request: bool,
    query: Query<SourceConsumers>,
    /// The lookup must run when the Details tab shows.
    wanted: bool,
    /// The rendered text of the settled lookup.
    view: Option<View>,
}

impl Consumers {
    /// The lookup state for a loaded detail, by the UID the user opened, or by the details read's
    /// when the opened row had none.
    pub(super) fn new(detail: &ResourceDetail) -> Option<Self> {
        let summary = &detail.data.summary;
        let live = || detail.data.metadata["uid"].as_str().map(str::to_owned);
        let uid = detail.listed_uid.clone();
        let (target, on_request) =
            model::target(summary, uid.or_else(|| summary.uid.clone()).or_else(live))?;
        Some(Self {
            target,
            on_request,
            query: Query::default(),
            wanted: !on_request,
            view: None,
        })
    }

    /// Nobody has asked for the lookup yet.
    fn idle(&self) -> bool {
        self.query.pending() && !self.query.fetching() && !self.wanted
    }
}

impl Inspector {
    fn find_consumers(&mut self, cx: &mut Context<Self>) {
        if let Detail::Ready(detail) = &mut self.detail
            && let Some(consumers) = &mut detail.consumers
        {
            consumers.wanted = true;
        }
        self.load_consumers(cx);
    }

    /// Runs a wanted lookup while the Details tab shows it. One runs at a time.
    pub(super) fn load_consumers(&mut self, cx: &mut Context<Self>) {
        let contexts = self.workspace_contexts();
        let namespaces = self
            .scope_workspace()
            .map(|saved| saved.namespaces.clone())
            .unwrap_or_default();
        let Detail::Ready(detail) = &mut self.detail else {
            return;
        };
        let context = detail.data.summary.cluster.clone();
        let shown = detail.tab == DetailTab::Details;
        let Some(consumers) = &mut detail.consumers else {
            return;
        };
        if !shown || !consumers.wanted || consumers.query.fetching() {
            return;
        }
        consumers.wanted = false;
        let scope = SourceConsumersScope {
            contexts: contexts
                .into_iter()
                .filter(|name| *name != context)
                .collect(),
            namespaces,
        };
        let read = self.timings.measure(
            "get_source_consumers",
            self.backend
                .source_consumers(context, consumers.target.clone(), scope),
        );
        consumers.query.start(cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                // The detail owns this read, so it only settles the detail that started it.
                if let Detail::Ready(detail) = &mut this.detail
                    && let Some(consumers) = &mut detail.consumers
                {
                    if let Ok(found) = &result {
                        consumers.view = Some(model::view(found));
                    }
                    consumers.query.settle(result);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// The section, or `None` for a kind that is not a source.
    pub(super) fn consumers_section(
        &self,
        detail: &ResourceDetail,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let consumers = detail.consumers.as_ref()?;
        let query = &consumers.query;
        let idle = consumers.idle();
        let loading = self
            .loading
            .phase("source-consumers", !idle && query.pending());
        let found = query.data().filter(|_| loading.ready());
        let title = if consumers.on_request {
            "Sources also used by"
        } else {
            "Used by"
        };
        let mut header = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .min_h(px(28.))
            .child(ui::muted(ui::caps(title, 12.)));
        if let Some(found) = found {
            header = header
                .when(!found.complete, |header| {
                    header.child(
                        ui::status_badge(Tone::Warning, "Incomplete")
                            .id("consumers-incomplete")
                            .test_support()
                            .aria_label("Incomplete"),
                    )
                })
                .child(div().flex_1())
                .child(refresh_button(query.fetching(), cx));
        }
        let mut section = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(12.))
            .rounded(px(8.))
            .border_1()
            .border_color(Tokens::border())
            .bg(Tokens::evidence())
            .child(header);
        if idle {
            let intro = format!(
                "Search every context of this workspace for what else uses the repositories this {} declares.",
                consumers.target.kind
            );
            section = section
                .child(ui::muted(ui::xs(intro)).w_full().min_w_0())
                .child(action_button("consumers-find", "Find consumers", false, cx));
        } else if loading.shown() {
            section = section.child(
                ui::muted(ui::xs("Looking for consumers"))
                    .id("consumers-loading")
                    .test_support()
                    .aria_label("Looking for consumers"),
            );
        } else if loading.ready()
            && let Some(error) = query.failure().or(query.refresh_error())
        {
            section = section
                .child(self.app_error_failure(
                    "consumers-error",
                    error,
                    friendly_error::Context {
                        operation: Some(friendly_error::Operation::Details),
                        fallback_title: Some(if found.is_some() {
                            "Failed to refresh consumers"
                        } else {
                            "Failed to look up consumers"
                        }),
                        compact: found.is_some(),
                        ..Default::default()
                    },
                    cx,
                ))
                .child(action_button(
                    "consumers-retry",
                    "Retry consumers",
                    query.fetching(),
                    cx,
                ));
        }
        if let (Some(found), Some(view)) = (found, &consumers.view) {
            let timezone = self.persisted.preferences.timestamp_timezone;
            section = section
                .child(summary(found, view))
                .children(gaps(view))
                .children(
                    view.contexts
                        .iter()
                        .enumerate()
                        .map(|(index, (name, rows))| context_rows(index, name, rows, cx)),
                )
                .children(view.not_searched.as_ref().map(|text| {
                    ui::muted(ui::xs(text.clone()))
                        .w_full()
                        .min_w_0()
                        .id("consumers-note")
                        .test_support()
                        .aria_label(text.clone())
                }))
                .child(ui::muted(ui::xs(format!(
                    "Read {}",
                    zoned_timestamp(&found.read_at, timezone)
                ))));
        }
        Some(section.into_any_element())
    }
}

/// A timestamp that names its zone, as the Delivery section above writes it.
fn zoned_timestamp(value: &str, timezone: TimestampTimezone) -> String {
    let Ok(parsed) = chrono::DateTime::parse_from_rfc3339(value) else {
        return value.to_owned();
    };
    match timezone {
        TimestampTimezone::Local => parsed
            .with_timezone(&chrono::Local)
            .format("%Y-%m-%d %H:%M UTC%:z")
            .to_string(),
        TimestampTimezone::Utc => parsed
            .with_timezone(&chrono::Utc)
            .format("%Y-%m-%d %H:%M UTC")
            .to_string(),
    }
}

fn action_button(
    id: &'static str,
    label: &'static str,
    disabled: bool,
    cx: &mut Context<Inspector>,
) -> Div {
    div().flex().child(
        button(Variant::Outline, 24., disabled)
            .id(id)
            .test_support()
            .aria_label(label)
            .child(label)
            .when(!disabled, |button| {
                button.on_click(cx.listener(|this, _, _, cx| this.find_consumers(cx)))
            }),
    )
}

fn refresh_button(fetching: bool, cx: &mut Context<Inspector>) -> impl IntoElement {
    ui::ghost_icon_spinning("refresh-cw", 24., 14., fetching)
        .id("consumers-refresh")
        .test_support()
        .aria_label("Refresh consumers")
        .when(!fetching, |button| {
            button
                .cursor_pointer()
                .hover(|button| button.bg(Tokens::muted().opacity(0.5)))
                .on_click(cx.listener(|this, _, _, cx| this.find_consumers(cx)))
        })
}

fn summary(found: &SourceConsumers, view: &View) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            ui::sm(found.summary.clone())
                .w_full()
                .min_w_0()
                .id("consumers-summary")
                .test_support()
                .aria_label(found.summary.clone()),
        )
        .children(view.origins.iter().enumerate().map(|(index, origin)| {
            ui::muted(ui::xs(origin.clone()))
                .w_full()
                .min_w_0()
                .id(SharedString::from(format!("consumers-origin:{index}")))
                .test_support()
                .aria_label(origin.clone())
        }))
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
            .child(ui::semibold(ui::xs("Missing coverage")))
            .children(view.gaps.iter().enumerate().map(|(index, text)| {
                ui::xs(text.clone())
                    .w_full()
                    .min_w_0()
                    .id(SharedString::from(format!("consumers-gap:{index}")))
                    .test_support()
                    .aria_label(text.clone())
            })),
    )
}

fn context_rows(index: usize, name: &str, rows: &[Row], cx: &mut Context<Inspector>) -> Div {
    let last = rows.len().saturating_sub(1);
    div()
        .flex()
        .flex_col()
        .pt(px(12.))
        .border_t_1()
        .border_color(Tokens::border())
        .child(
            ui::semibold(ui::xs(name.to_owned()))
                .w_full()
                .min_w_0()
                .id(SharedString::from(format!("consumers-context:{index}")))
                .test_support()
                .aria_label(name.to_owned()),
        )
        .children(rows.iter().enumerate().map(|(position, row)| {
            consumer(&format!("{index}:{position}"), row, cx).when(position < last, |row| {
                row.border_b_1().border_color(Tokens::border())
            })
        }))
}

fn consumer(id: &str, row: &Row, cx: &mut Context<Inspector>) -> Div {
    let (state, tone) = row.state;
    let description = [state, row.basis]
        .into_iter()
        .chain(row.notes.iter().chain(&row.evidence).map(String::as_str))
        .collect::<Vec<_>>()
        .join("\n");
    #[expect(clippy::cast_precision_loss, reason = "a chain has a few steps")]
    let indent = row.depth.saturating_sub(1) as f32 * 12.;
    div().py(px(8.)).pl(px(indent)).child(
        div()
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(4.))
                    .child(
                        ui::semibold(ui::xs(row.title.clone()))
                            .font_family(MONO)
                            .py(px(4.))
                            .min_w_0(),
                    )
                    .children(row.open.as_ref().map(|(label, resource)| {
                        let label = label.clone();
                        let resource = resource.clone();
                        ui::ghost_icon("external-link", 24., 14.)
                            .id(SharedString::from(format!("consumers-open:{id}")))
                            .test_support()
                            .aria_label(label.clone())
                            .cursor_pointer()
                            .hover(|button| button.bg(Tokens::muted().opacity(0.5)))
                            .tooltip(move |window, cx| {
                                Tooltip::new(label.clone()).build(window, cx)
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_resource_on(resource.clone(), None, window, cx)
                            }))
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .pb(px(4.))
                    .child(ui::status_badge(tone, state))
                    .child(ui::xs(row.basis)),
            )
            .children(
                row.notes
                    .iter()
                    .map(|note| ui::xs(note.clone()).w_full().min_w_0()),
            )
            .children(row.evidence.iter().map(|line| {
                ui::muted(ui::text(line.clone(), crate::design::tokens::LABEL, 16.5))
                    .w_full()
                    .min_w_0()
            }))
            .id(SharedString::from(format!("consumers-row:{id}")))
            .test_support()
            .aria_label(row.title.clone())
            .aria_description(description),
    )
}
