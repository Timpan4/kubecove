//! User-applied snapshot options and explicit export of the visible log rows.
use super::{Inspector, logs_state::LogsState};
use chrono::NaiveDateTime;
use gpui_kit::{
    App, AppContext, ClipboardItem, Context, Entity, Window, component::input::InputState,
};
use kubecove_lib::models::LogTimeRange;
use std::fmt::Write;

pub(super) struct LogView {
    pub previous: bool,
    pub range: Option<LogTimeRange>,
    pub from: Entity<InputState>,
    pub until: Entity<InputState>,
    pub invalid: bool,
    pub notice: Option<String>,
    pub saving: bool,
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
            invalid: false,
            notice: None,
            saving: false,
        }
    }

    pub fn snapshot(&self) -> bool {
        self.previous || self.range.is_some()
    }

    fn parse(&self, cx: &App) -> Option<LogTimeRange> {
        let utc = |field: &Entity<InputState>| {
            let value = field.read(cx).value();
            let text = value
                .trim()
                .strip_suffix('Z')
                .unwrap_or(value.trim())
                .replace(' ', "T");
            let format = "%Y-%m-%dT%H:%M:%S";
            let date = NaiveDateTime::parse_from_str(&text, format).ok()?;
            (date.format(format).to_string() == text && !text.ends_with(":60"))
                .then(|| format!("{text}Z"))
        };
        let start = utc(&self.from)?;
        let end = utc(&self.until)?;
        (start < end).then_some(LogTimeRange { start, end })
    }
}

impl LogsState {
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
                let _ = write!(text, "[{}] ", line.source_label);
            }
            text.push_str(&line.raw);
        }
        text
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
    pub(super) fn toggle_previous(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(logs) = self.logs_state() else {
            return;
        };
        logs.view.previous = !logs.view.previous;
        logs.ensure_tail(window, cx);
        self.restart_logs(window, cx);
    }

    pub(super) fn apply_log_range(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(logs) = self.logs_state() else {
            return;
        };
        let Some(range) = logs.view.parse(cx) else {
            logs.view.invalid = true;
            cx.notify();
            return;
        };
        logs.view.invalid = false;
        logs.view.range = Some(range);
        logs.since = None;
        logs.tail_menu_open = false;
        logs.ensure_tail(window, cx);
        self.restart_logs(window, cx);
    }

    pub(super) fn export_log_view(
        &mut self,
        copy: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let backend = self.backend.clone();
        let Some(logs) = self.logs_state() else {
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
                        .logs_state()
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
