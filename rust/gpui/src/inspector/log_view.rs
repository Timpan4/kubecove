//! User-applied snapshot options and explicit export of the visible log rows.
use super::{
    Inspector,
    detail::{Detail, DetailTab},
    logs_state::LogsState,
};
use crate::logs::MAX_RETAINED_LOG_LINES;
use crate::preferences::TimestampTimezone;
use chrono::{DateTime, Local, NaiveDateTime, Utc};
use gpui_kit::{
    App, AppContext, ClipboardItem, Context, Entity, Window, component::input::InputState,
};
use kubecove_lib::models::LogTimeRange;
use std::fmt::Write;

/// The container run that the Logs tab opens on.
#[derive(Clone)]
pub(super) struct LogRun {
    pub container: String,
    /// The run before the last restart.
    pub previous: bool,
}

pub(super) struct LogView {
    pub previous: bool,
    pub range: Option<LogTimeRange>,
    pub from: Entity<InputState>,
    pub until: Entity<InputState>,
    draft_zone: Option<TimestampTimezone>,
    pub invalid: bool,
    pub notice: Option<String>,
    pub saving: bool,
    /// Names what the shown lines were read from.
    origin: String,
    /// Shown while the lines are older than the selected options.
    pub kept: Option<String>,
}

fn range_input(instant: &str, zone: TimestampTimezone) -> Option<String> {
    let date = DateTime::parse_from_rfc3339(instant).ok()?;
    let wall = match zone {
        TimestampTimezone::Utc => date.naive_utc(),
        TimestampTimezone::Local => date.with_timezone(&Local).naive_local(),
    };
    Some(wall.format("%Y-%m-%d %H:%M:%S").to_string())
}

impl LogView {
    pub fn new(window: &mut Window, cx: &mut App) -> Self {
        let mut input =
            || cx.new(|cx| InputState::new(window, cx).placeholder("YYYY-MM-DD HH:mm:ss"));
        Self {
            previous: false,
            range: None,
            from: input(),
            until: input(),
            draft_zone: None,
            invalid: false,
            notice: None,
            saving: false,
            origin: String::new(),
            kept: None,
        }
    }

    pub fn snapshot(&self) -> bool {
        self.previous || self.range.is_some()
    }

    // A draft is only meaningful in the timezone it was typed in.
    pub fn edit_range(&mut self, zone: TimestampTimezone, window: &mut Window, cx: &mut App) {
        if self.draft_zone == Some(zone) {
            return;
        }
        self.draft_zone = Some(zone);
        let range = self.range.as_ref();
        for (field, instant) in [
            (&self.from, range.map(|r| &r.start)),
            (&self.until, range.map(|r| &r.end)),
        ] {
            let value = instant
                .and_then(|s| range_input(s, zone))
                .unwrap_or_default();
            field.update(cx, |input, cx| input.set_value(value, window, cx));
        }
        self.invalid = false;
    }

    pub fn edit_zone(&self, current: TimestampTimezone) -> TimestampTimezone {
        self.draft_zone.unwrap_or(current)
    }

    pub fn range_title(&self, zone: TimestampTimezone) -> Option<String> {
        let range = self.range.as_ref()?;
        let start = range_input(&range.start, zone)?;
        let end = range_input(&range.end, zone)?;
        Some(match zone {
            TimestampTimezone::Utc => format!("{start} to {end} (UTC, end excluded)"),
            TimestampTimezone::Local => format!(
                "{start} to {end} (local time, end excluded)\n{} to {} (UTC)",
                range.start, range.end
            ),
        })
    }

    fn parse(&self, zone: TimestampTimezone, cx: &App) -> Option<LogTimeRange> {
        let utc = |field: &Entity<InputState>, applied: Option<&str>| {
            let value = field.read(cx).value();
            let text = value.trim().replace('T', " ");
            // The prefilled wall time alone cannot identify which occurrence was applied.
            if let Some(instant) = applied
                && range_input(instant, zone).as_deref() == Some(text.as_str())
            {
                return Some(instant.to_owned());
            }
            let text = text.as_str();
            let text = match zone {
                TimestampTimezone::Utc => text.strip_suffix('Z').unwrap_or(text),
                TimestampTimezone::Local => text,
            };
            let format = "%Y-%m-%d %H:%M:%S";
            let date = NaiveDateTime::parse_from_str(text, format).ok()?;
            if text.len() != 19 || date.format(format).to_string() != text || text.ends_with(":60")
            {
                return None;
            }
            let instant = match zone {
                TimestampTimezone::Utc => date.and_utc(),
                // A skipped or repeated local time does not identify a unique instant.
                TimestampTimezone::Local => {
                    date.and_local_timezone(Local).single()?.with_timezone(&Utc)
                }
            };
            let wire = instant.format("%Y-%m-%dT%H:%M:%SZ").to_string();
            (wire.len() == 20).then_some(wire)
        };
        let range = self.range.as_ref();
        let start = utc(&self.from, range.map(|r| r.start.as_str()))?;
        let end = utc(&self.until, range.map(|r| r.end.as_str()))?;
        (start < end).then_some(LogTimeRange { start, end })
    }
}

impl LogsState {
    /// Empties the view for a stream that reads the selected options.
    pub(super) fn begin_lines(&mut self) {
        self.clear();
        self.view.origin = format!(
            "Lines from the earlier read of container {}{}.",
            self.container.as_deref().unwrap_or_default(),
            if self.view.previous {
                " (previous instance)"
            } else {
                ""
            }
        );
    }

    /// Keeps the lines while a start is checked, and says where they came from.
    pub(super) fn keep_lines(&mut self) {
        if self.paused {
            self.toggle_pause();
        }
        self.view.kept = (!self.buffer.is_empty()).then(|| self.view.origin.clone());
    }

    fn visible_text(&self) -> String {
        let mut text = String::new();
        for (position, index) in self.visible.iter().enumerate() {
            let Some(line) = self.buffer.line(*index) else {
                continue;
            };
            if position != 0 {
                text.push('\n');
            }
            if self.is_aggregate() && !line.source_label.is_empty() {
                let _ = write!(text, "[{}] ", self.line_source(line));
            }
            text.push_str(&line.raw);
        }
        text
    }

    /// `LogSession.showRange`: the next start reads this period, with as many lines as fit.
    pub(super) fn read_range(
        &mut self,
        range: LogTimeRange,
        window: &mut Window,
        cx: &mut Context<Inspector>,
    ) {
        self.view.previous = false;
        self.view.range = Some(range);
        // The menu fills its fields from the new range.
        self.view.draft_zone = None;
        self.tail_menu_open = false;
        self.since = None;
        self.tail_lines = MAX_RETAINED_LOG_LINES as i64;
        let lines = self.tail_lines.to_string();
        self.tail_input
            .update(cx, |input, cx| input.set_value(lines, window, cx));
        self.task = None;
    }

    fn ensure_tail(&mut self, window: &mut Window, cx: &mut Context<Inspector>) {
        if self.tail_lines == 0 && self.view.snapshot() {
            self.tail_lines = 200;
            self.tail_input
                .update(cx, |input, cx| input.set_value("200", window, cx));
        }
    }
}

impl Inspector {
    /// Settings navigation closes the inspector. Parity changes the timezone in place
    /// so the same applied log range can be reopened in another timezone.
    #[doc(hidden)]
    pub fn set_log_timezone_for_parity(&mut self, zone: TimestampTimezone, cx: &mut Context<Self>) {
        self.persisted.preferences.timestamp_timezone = zone;
        cx.notify();
    }

    /// Opens the Logs tab on the period that the timeline covers.
    pub(super) fn show_log_range(
        &mut self,
        range: LogTimeRange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Detail::Ready(detail) = &mut self.detail else {
            return;
        };
        detail.log_range = Some(range.clone());
        if let Some(logs) = &mut detail.logs {
            logs.read_range(range, window, cx);
        }
        self.set_tab(DetailTab::Logs, window, cx);
    }

    pub(super) fn toggle_previous(
        &mut self,
        id: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(logs) = self.logs_state(id) else {
            return;
        };
        logs.view.previous = !logs.view.previous;
        logs.ensure_tail(window, cx);
        self.restart_logs(id, window, cx);
    }

    pub(super) fn apply_log_range(
        &mut self,
        id: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let zone = self.persisted.preferences.timestamp_timezone;
        let Some(logs) = self.logs_state(id) else {
            return;
        };
        let Some(range) = logs.view.parse(logs.view.edit_zone(zone), cx) else {
            logs.view.invalid = true;
            cx.notify();
            return;
        };
        logs.view.invalid = false;
        logs.view.range = Some(range);
        logs.since = None;
        logs.tail_menu_open = false;
        logs.ensure_tail(window, cx);
        self.restart_logs(id, window, cx);
    }

    pub(super) fn export_log_view(
        &mut self,
        id: usize,
        copy: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let backend = self.backend.clone();
        let Some(logs) = self.logs_state(id) else {
            return;
        };
        if logs.visible.is_empty() {
            return;
        }
        if copy {
            cx.write_to_clipboard(ClipboardItem::new_string(logs.visible_text()));
            logs.view.notice = Some("Copied visible logs.".into());
        } else if !logs.view.saving {
            let read = backend.export_logs(logs.visible_text());
            let origin = logs.filter.entity_id();
            logs.view.notice = None;
            logs.view.saving = true;
            // The explicit save outlives this detail panel. Only its originating
            // view owns the button state and success notice.
            cx.spawn_in(window, async move |this, cx| {
                let result = read.await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(logs) = this
                        .logs_state(id)
                        .filter(|logs| logs.filter.entity_id() == origin)
                    {
                        logs.view.saving = false;
                        logs.view.notice = match result {
                            Ok(true) => Some("Saved visible logs.".into()),
                            Ok(false) => None,
                            Err(error) => Some(error.message),
                        };
                        cx.notify();
                    } else if let Err(error) = result {
                        this.notice = Some(error.message);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }
}
