//! Resource events with an inline summary and a single metadata line per event.

use super::detail::ResourceDetail;
use super::events::EventsLoad;
use super::loading::LoadingDelays;
use super::windowed::row_id;
use super::{Inspector, controls, timestamp_text};
use crate::control_motion;
use crate::design::tokens;
use crate::incident::{self, EventFilter};
use crate::model::exact_timestamp;
use crate::preferences::TimestampTimezone;
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui;
use gpui_kit::component::input::Input;
use gpui_kit::{AnyElement, Context, Div, SharedString, div, prelude::*, px};
use kubecove_lib::models::{LogTimeRange, ResourceEventSummary};

const FILTERS: &[(EventFilter, &str, &str)] = &[
    (EventFilter::All, "events-filter-all", "All"),
    (EventFilter::Warning, "events-filter-warning", "Warnings"),
    (EventFilter::Normal, "events-filter-normal", "Normal"),
];

fn warning(event: &ResourceEventSummary) -> bool {
    event.event_type.to_lowercase() == "warning"
}

fn source(event: &ResourceEventSummary) -> String {
    match event.source.trim() {
        "" => "unknown".into(),
        source => source.to_owned(),
    }
}

/// `eventAgeLabel`.
fn age(event: &ResourceEventSummary) -> String {
    match event.last_seen.trim() {
        "" => "-".into(),
        value if value.ends_with("ago") => value.to_owned(),
        value => format!("{value} ago"),
    }
}

/// `formatEventCompactTime`: `formatExactTimeOnly(..., "second")` in the saved
/// timezone, as the exact-time tooltip uses, else the relative label.
fn compact_time(event: &ResourceEventSummary, timezone: TimestampTimezone) -> String {
    let Some(time) = incident::parse(event.last_seen_at.as_deref()) else {
        return event.last_seen.clone();
    };
    match timezone {
        TimestampTimezone::Local => time
            .with_timezone(&chrono::Local)
            .format("%H:%M:%S")
            .to_string(),
        TimestampTimezone::Utc => time
            .with_timezone(&chrono::Utc)
            .format("%H:%M:%S UTC")
            .to_string(),
    }
}

/// `Empty class="border border-dashed"` with a title and description.
pub(super) fn empty(
    title: &str,
    description: &str,
    height: f32,
) -> crate::targets::ObservedElement<gpui_kit::Stateful<Div>> {
    div()
        .id(SharedString::from(format!("empty:{title}")))
        .test_support()
        .aria_label(title.to_owned())
        .min_h(px(height))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(4.))
        .p(px(24.))
        .rounded(px(10.))
        .border_1()
        .border_dashed()
        .border_color(Tokens::border())
        .child(ui::medium(ui::sm(title.to_owned())))
        .child(ui::muted(ui::xs(description.to_owned())))
}

/// `formatEventExactTime`: the exact time in the saved timezone, or the raw
/// relative label when the event has no timestamp.
fn exact_time(event: &ResourceEventSummary, timezone: TimestampTimezone) -> String {
    event
        .last_seen_at
        .as_deref()
        .and_then(|value| exact_timestamp(value, timezone))
        .unwrap_or_else(|| event.last_seen.clone())
}

fn event_row(event: &ResourceEventSummary, index: usize, timezone: TimestampTimezone) -> Div {
    let warning = warning(event);
    let dot = gpui_kit::rgb(if warning {
        tokens::WARNING
    } else {
        tokens::SUCCESS
    });
    let mut meta = format!(
        "{} · {} · {}",
        source(event),
        age(event),
        event.namespace.as_deref().unwrap_or("cluster")
    );
    let reason = if event.reason.is_empty() {
        &event.event_type
    } else {
        meta.push_str(&format!(" · {}", event.event_type));
        &event.reason
    };
    if event.count > 1 {
        meta.push_str(&format!(" · {} occurrences", event.count));
    }
    div()
        .flex()
        .items_start()
        .gap(px(tokens::SPACE))
        .py(px(12.))
        .child(
            div()
                .w(px(96.))
                .flex_none()
                .child(timestamp_text::with_tooltip(
                    format!("event-time:{index}"),
                    Some(exact_time(event, timezone)),
                    ui::muted(ui::xs(compact_time(event, timezone))).whitespace_nowrap(),
                )),
        )
        .child(
            div()
                .size(px(tokens::DOT))
                .flex_none()
                .mt(px(5.))
                .rounded_full()
                .bg(dot),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(ui::semibold(ui::xs(reason.clone())).when(warning, |el| el.text_color(dot)))
                .child(ui::text(
                    event.message.clone(),
                    tokens::BODY,
                    tokens::BODY_LINE,
                ))
                .child(ui::muted(ui::xs(meta))),
        )
}

/// Which time the list is limited to, and what that leaves out.
fn range_notice(
    events: &[ResourceEventSummary],
    range: &LogTimeRange,
    timezone: TimestampTimezone,
    cx: &mut Context<Inspector>,
) -> Div {
    let time = |value: &str| exact_timestamp(value, timezone).unwrap_or_else(|| value.to_owned());
    let outside = events
        .iter()
        .filter(|event| !incident::in_range(event, range))
        .count();
    let left_out = format!(
        "{outside} of {} events are outside this time.",
        events.len()
    );
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .p(px(8.))
        .rounded(px(8.))
        .border_1()
        .border_color(Tokens::border())
        .bg(Tokens::evidence())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(ui::xs(format!(
                    "Events from {} to {}.",
                    time(&range.start),
                    time(&range.end)
                )))
                .child(
                    ui::muted(ui::xs(left_out.clone()))
                        .id("events-range")
                        .test_support()
                        .aria_label(left_out),
                ),
        )
        .child(
            controls::button(controls::Variant::Outline, 24., false)
                .id("events-range-clear")
                .test_support()
                .role(gpui_kit::Role::Button)
                .aria_label("Show all events")
                .child("Show all events")
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(events) = this.events_state() {
                        events.range = None;
                    }
                    cx.notify();
                })),
        )
}

pub(super) fn events_tab(
    detail: &ResourceDetail,
    timezone: TimestampTimezone,
    loading: &LoadingDelays,
    cx: &mut Context<Inspector>,
) -> AnyElement {
    let state = &detail.events;
    let phase = loading.phase("events", matches!(state.load, EventsLoad::Pending));
    let events = match &state.load {
        // EventsTab.svelte checks the loading state before the error.
        _ if !phase.ready() => {
            return div()
                .min_h(px(128.))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .when(phase.shown(), |slot| {
                    slot.child(ui::spinner(16., Tokens::muted_foreground()))
                        .child(ui::muted(ui::xs("Loading events")))
                })
                .into_any_element();
        }
        EventsLoad::Pending => return div().into_any_element(),
        EventsLoad::Failed(error) => {
            return div()
                .id("events-error")
                .test_support()
                .aria_label(format!("Failed to load events: {error}"))
                .role(gpui_kit::Role::Alert)
                .p(px(12.))
                .rounded(px(8.))
                .border_1()
                .border_color(Tokens::destructive().opacity(0.3))
                .bg(Tokens::destructive().opacity(0.1))
                .child(ui::semibold(ui::xs("Failed to load events")))
                .child(ui::muted(ui::xs(error.clone())).mt(px(4.)))
                .into_any_element();
        }
        EventsLoad::Ready(events) if events.is_empty() => {
            return empty(
                "No events",
                "No Kubernetes events returned for this resource.",
                128.,
            )
            .into_any_element();
        }
        EventsLoad::Ready(events) => events,
    };
    let summary = incident::event_summary(events);
    let query = state.search.read(cx).value().to_string();
    let range = state.range.as_ref();
    let mut visible = incident::filter_events(events, state.filter, &query);
    if let Some(range) = range {
        visible.retain(|event| incident::in_range(event, range));
    }
    let slide = control_motion::Slide::new();
    let segmented = div()
        .relative()
        .flex()
        .flex_none()
        .items_center()
        // `ring-1` draws outside the box, so the border sits in a -1px margin.
        .m(px(-1.))
        .p(px(2.))
        .rounded(px(10.))
        .bg(Tokens::background())
        .border_1()
        .border_color(Tokens::border().opacity(0.6))
        .child(controls::segment_pill(
            &slide,
            "segment-pill:events-filter",
            FILTERS
                .iter()
                .position(|(filter, ..)| state.filter == *filter)
                .unwrap_or_default(),
        ))
        .children(FILTERS.iter().map(|(filter, id, label)| {
            let active = state.filter == *filter;
            let filter = *filter;
            let segment = div()
                .id(*id)
                .test_support()
                .cursor_pointer()
                .flex()
                .items_center()
                .h(px(24.))
                .px(px(8.))
                .rounded(px(8.))
                .child(ui::medium(ui::xs(*label)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(events) = this.events_state() {
                        events.filter = filter;
                    }
                    cx.notify();
                }));
            let segment = control_motion::eased(
                gpui_kit::SharedString::from(format!("segment:{id}")),
                active,
                move |on| controls::segment(segment, on),
            );
            slide.option(active, segment)
        }));
    let list = if visible.is_empty() {
        empty(
            "No matching events",
            if range.is_some() {
                "Adjust the search text, time or event type filter."
            } else {
                "Adjust the search text or event type filter."
            },
            112.,
        )
        .into_any_element()
    } else {
        let last = visible.len() - 1;
        // The message and metadata wrap. Include every variable field in the height key.
        let ids = visible
            .iter()
            .enumerate()
            .map(|(index, event)| {
                row_id((
                    &event.message,
                    &event.event_type,
                    &event.reason,
                    event.count,
                    &event.source,
                    &event.namespace,
                    &event.last_seen,
                    index == last,
                ))
            })
            .collect();
        let rows = state.rows.rows(0, ids, cx.entity_id(), |index| {
            let event = visible[index];
            event_row(event, index, timezone)
                .id(SharedString::from(format!("event:{index}")))
                .test_support()
                .aria_label(format!("{} {}", event.reason, event.message))
                .when(index < last, |row| {
                    row.border_b_1().border_color(Tokens::border())
                })
                .into_any_element()
        });
        div()
            .id("events-list")
            .test_support()
            .min_w_0()
            .overflow_hidden()
            .child(rows)
            .into_any_element()
    };
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .gap(px(12.))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_x(px(16.))
                .gap_y(px(4.))
                .child(timestamp_text::with_tooltip(
                    "events-total".to_string(),
                    summary.latest.map(|event| {
                        format!("Latest: {} · {}", event.reason, exact_time(event, timezone))
                    }),
                    ui::muted(ui::xs(format!("Total {} events", summary.total))),
                ))
                .child(
                    ui::xs(format!("Warnings {}", summary.warnings))
                        .when(summary.warnings > 0, |el| {
                            el.text_color(gpui_kit::rgb(tokens::WARNING))
                        }),
                )
                .child(ui::muted(ui::xs(format!("Sources {}", summary.sources))))
                .child(ui::muted(ui::xs(format!(
                    "Namespace {}",
                    summary.namespace
                ))))
                .id("events-summary")
                .test_support()
                .aria_label(format!(
                    "Total {} events; Warnings {}; Sources {}; Namespace {}",
                    summary.total, summary.warnings, summary.sources, summary.namespace
                )),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(8.))
                .child(
                    div().w_full().min_w_0().child(
                        Input::new(&state.search)
                            .id("events-search")
                            .aria_label("Filter resource events")
                            .prefix(ui::icon("search", 14., Tokens::muted_foreground()))
                            .bg(Tokens::input().opacity(0.3))
                            .text_xs()
                            // `h-7`: GPUI Kit inputs are 24px or 32px, so cap the medium size.
                            .max_h(px(28.))
                            .w_full(),
                    ),
                )
                .child(segmented),
        )
        .children(range.map(|range| range_notice(events, range, timezone, cx)))
        .child(list)
        .into_any_element()
}
