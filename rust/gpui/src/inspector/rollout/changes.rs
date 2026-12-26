//! The observed changes below the rollout card, mirroring `ObservedChanges.svelte`.

use super::history::{
    Entry, EntryKind, Group, HISTORY_NOTE, HistoryView, NOT_IN_LATEST_READ, UNWATCHED,
    dropped_text, entry_text, entry_times, unobserved_text,
};
use super::view::{column, line, plain};
use super::{Rollout, RolloutSlot, text};
use crate::inspector::Inspector;
use crate::preferences::TimestampTimezone;
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{AnyElement, Context, div, prelude::*, px};
use kubecove_lib::models::RolloutState;

/// `formatExactTimestamp(value, timezone, "second")`.
fn time(value: &str, timezone: TimestampTimezone) -> String {
    chrono::DateTime::parse_from_rfc3339(value).map_or_else(
        |_| value.to_owned(),
        |time| match timezone {
            TimestampTimezone::Local => time
                .with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string(),
            TimestampTimezone::Utc => time.to_utc().format("%Y-%m-%d %H:%M:%S UTC").to_string(),
        },
    )
}

fn entry_row(entry: &Entry, timezone: TimestampTimezone) -> AnyElement {
    let id = |part: &str| format!("rollout-change:{}:{part}", entry.id);
    let unwatched = matches!(
        entry.kind,
        EntryKind::Change {
            unwatched_since: Some(_),
            ..
        }
    );
    column()
        .child(plain(id("text"), &entry_text(&entry.kind)))
        .when(unwatched, |row| {
            row.child(line(
                ui::medium(ui::xs(UNWATCHED)),
                id("unwatched"),
                UNWATCHED,
            ))
        })
        .child(
            div().flex().flex_wrap().gap_x(px(12.)).children(
                entry_times(entry, |value| time(value, timezone))
                    .into_iter()
                    .map(|value| ui::muted(ui::text(value, crate::design::tokens::LABEL, 16.))),
            ),
        )
        .into_any_element()
}

fn group_rows(index: usize, group: &Group, timezone: TimestampTimezone) -> AnyElement {
    let label = text::object(&group.object);
    let identity = text::identity(&group.object);
    let uid = format!("UID {}", group.object.uid);
    column()
        .child(
            line(
                ui::semibold(ui::xs(label.clone())).truncate(),
                format!("rollout-changes-group:{index}"),
                label,
            )
            .tooltip(move |window, cx| Tooltip::new(identity.clone()).build(window, cx)),
        )
        .when(!group.current, |rows| {
            rows.child(line(
                ui::medium(ui::xs(NOT_IN_LATEST_READ)),
                format!("rollout-changes-earlier:{index}"),
                NOT_IN_LATEST_READ,
            ))
        })
        .child(line(
            ui::muted(ui::text(uid.clone(), crate::design::tokens::LABEL, 16.)).truncate(),
            format!("rollout-changes-uid:{index}"),
            uid,
        ))
        .child(
            column()
                .mt(px(4.))
                .gap(px(8.))
                .children(group.entries.iter().map(|entry| entry_row(entry, timezone))),
        )
        .into_any_element()
}

fn history(view: &HistoryView, unobserved: usize, timezone: TimestampTimezone) -> AnyElement {
    column()
        .mt(px(8.))
        .gap(px(12.))
        .child(line(
            ui::muted(ui::xs(HISTORY_NOTE)),
            "rollout-changes-note".into(),
            HISTORY_NOTE,
        ))
        .children(
            view.groups
                .iter()
                .enumerate()
                .map(|(index, group)| group_rows(index, group, timezone)),
        )
        .when(!view.watching.is_empty(), |body| {
            let rows = view.watching.iter().map(|entry| entry_row(entry, timezone));
            body.child(
                column()
                    .child(line(
                        ui::semibold(ui::xs("Gaps and sources")),
                        "rollout-changes-watching".into(),
                        "Gaps and sources",
                    ))
                    .child(column().mt(px(4.)).gap(px(8.)).children(rows)),
            )
        })
        .when_some(view.dropped.as_ref(), |body, dropped| {
            let through = time(&dropped.through.to_rfc3339(), timezone);
            let message = format!("{} Last dropped: {through}.", dropped_text(dropped));
            body.child(plain("rollout-changes-dropped".into(), &message))
        })
        .when(unobserved > 0, |body| {
            body.child(plain(
                "rollout-changes-unobserved".into(),
                &unobserved_text(unobserved),
            ))
        })
        .into_any_element()
}

impl Inspector {
    /// The history of the open object, or `None` while nothing changed.
    pub(in crate::inspector) fn observed_changes(
        rollout: Option<&Rollout>,
        timezone: TimestampTimezone,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let rollout = rollout?;
        let view = rollout.changes.as_ref()?;
        let open = rollout.changes_open;
        let healthy = rollout
            .data
            .as_ref()
            .filter(|data| data.state == RolloutState::Healthy && rollout.error.is_none());
        let unobserved = rollout.data.as_ref().map_or(0, |data| data.unobserved_pods);
        let label = if open {
            "Hide observed changes"
        } else {
            "Show observed changes"
        };
        let chevron = if open {
            "chevron-down"
        } else {
            "chevron-right"
        };
        let header = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .cursor_pointer()
            .child(ui::icon(chevron, 14., Tokens::muted_foreground()))
            .child(ui::muted(ui::caps("Observed changes", 12.)))
            .child(ui::muted(ui::xs(view.total.to_string())))
            .id("rollout-changes")
            .test_support()
            .aria_label(label)
            .role(gpui_kit::Role::Button)
            .aria_expanded(open)
            .track_focus(&rollout.changes_focus)
            .tab_index(0)
            .focus_visible(|style| style.bg(Tokens::border()))
            // GPUI sends one click on Enter or Space release.
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(Some(rollout)) = this.rollout_slot(RolloutSlot::Detail) {
                    rollout.changes_open = !rollout.changes_open;
                    cx.notify();
                }
            }));
        let latest = view.latest.as_ref().filter(|_| !open);
        Some(
            column()
                .px(px(12.))
                .py(px(8.))
                .rounded(px(6.))
                .border_1()
                .border_color(Tokens::border())
                .bg(Tokens::evidence())
                .child(header)
                .when_some(healthy, |card, data| {
                    let now = format!("Now: {}", data.summary);
                    card.child(
                        div()
                            .mt(px(4.))
                            .child(plain("rollout-changes-now".into(), &now)),
                    )
                })
                .when_some(latest, |card, (object, entry)| {
                    let object = object.as_ref().map_or(String::new(), |object| {
                        format!("{}, ", text::object(object))
                    });
                    let latest = format!("Latest: {object}{}", entry_text(&entry.kind));
                    card.child(div().mt(px(4.)).child(line(
                        ui::muted(ui::xs(latest.clone())).truncate(),
                        "rollout-changes-latest".into(),
                        latest,
                    )))
                })
                .when(open, |card| card.child(history(view, unobserved, timezone)))
                .into_any_element(),
        )
    }
}
