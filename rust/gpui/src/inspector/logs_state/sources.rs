//! Which Pods and containers an aggregate stream reads, and their state.
use super::*;
use crate::log_sources::{SourceReport, included, notices, source_label};
use crate::logs::ParsedLogLine;
use crate::preferences::TimestampTimezone;
use gpui_kit::{Pixels, Point};
use kubecove_lib::models::LogSourceSelection;

#[derive(Default)]
pub(in crate::inspector) struct LogSources {
    pub selection: LogSourceSelection,
    /// The state of every source, once the backend reported it.
    pub report: Option<SourceReport>,
    pub menu_open: bool,
    /// The press that closed the menu, so its click on the trigger does not open it again.
    pub menu_closed_by: Option<Point<Pixels>>,
    /// Older lines were dropped to stay within the retained limit.
    pub dropped: bool,
    /// Lines of the current or last pause that no longer fit and never showed.
    pub paused_drops: usize,
    stream_id: Option<String>,
    /// Selections made since the stream started, which its request does not carry.
    unsent: VecDeque<LogSourceSelection>,
    sending: Option<Task<()>>,
}

impl LogSources {
    /// A new stream starts: its request carries the current selection.
    pub(super) fn restart(&mut self) {
        self.report = None;
        self.stream_id = None;
        self.unsent.clear();
        self.sending = None;
    }

    pub(super) fn opened(&mut self, stream_id: String) {
        self.stream_id = Some(stream_id);
    }

    pub(super) fn to_send(&self) -> bool {
        self.stream_id.is_some() && self.sending.is_none() && !self.unsent.is_empty()
    }
}

impl LogsState {
    pub fn notices(&self, timezone: TimestampTimezone) -> (String, String) {
        let sources = &self.sources;
        notices(
            sources.report.as_ref(),
            sources.dropped,
            sources.paused_drops,
            self.view.range.as_ref().map(|_| self.tail_lines),
            timezone,
        )
    }

    /// `nothingSelected`: the live stream runs, but its selection rules out every current Pod.
    pub fn nothing_selected(&self) -> bool {
        self.status == LogStatus::Connected
            && !self.view.snapshot()
            && self
                .sources
                .report
                .as_ref()
                .is_some_and(|report| report.selects_none(&self.sources.selection))
    }

    /// The row's source, with the Pod's UID when its name was reused and the container's
    /// restarts.
    pub fn line_source(&self, line: &ParsedLogLine) -> SharedString {
        match (&self.sources.report, &line.source) {
            (Some(report), Some(source))
                if source.restart.is_some_and(|restart| restart > 0)
                    || report.reused.contains(&source.pod_name) =>
            {
                source_label(source, &report.reused).into()
            }
            _ => line.source_label.clone(),
        }
    }

    pub(super) fn forget_evicted(&mut self, first: u64) {
        let retained = self.buffer.first_index();
        if first != retained {
            self.toggled.retain(|index| *index >= retained);
            self.row_focus
                .get_mut()
                .retain(|index, _| *index >= retained);
        }
    }

    /// Merges a batch by time. Lines that move keep their open state, focus and place on screen.
    pub(super) fn append_ordered(&mut self, batch: Vec<LogEntry>) {
        let following = self.pinned();
        let top = self.list.logical_scroll_top();
        let anchor = self.visible.get(top.item_ix).copied();
        let from = self.buffer.next_index();
        let first = self.buffer.first_index();
        let (added, moved) = self.buffer.append_ordered(batch);
        if let Some(moved) = moved {
            self.renumber(&moved, following, anchor, top.offset_in_item);
        } else {
            self.forget_evicted(first);
            self.append_visible(from, following);
        }
        if !following {
            self.unseen += added;
        }
    }

    fn renumber(
        &mut self,
        moved: &HashMap<u64, u64>,
        following: bool,
        anchor: Option<u64>,
        offset_in_item: Pixels,
    ) {
        self.toggled = self
            .toggled
            .iter()
            .filter_map(|index| moved.get(index).copied())
            .collect();
        self.copied_line = self
            .copied_line
            .and_then(|index| moved.get(&index).copied());
        let focus = std::mem::take(self.row_focus.get_mut());
        self.row_focus.get_mut().extend(
            focus
                .into_iter()
                .filter_map(|(index, handle)| Some((*moved.get(&index)?, handle))),
        );
        self.update_levels();
        self.previous.clear();
        self.buffer.visible(
            &self.term,
            self.hidden,
            self.latest_first,
            &mut self.visible,
        );
        self.list.reset(self.visible.len());
        if following {
            let unseen = self.unseen;
            self.jump_to_latest();
            self.unseen = unseen;
            return;
        }
        let place = anchor
            .and_then(|index| moved.get(&index))
            .and_then(|index| self.visible.iter().position(|visible| visible == index));
        self.list.scroll_to(ListOffset {
            item_ix: place.unwrap_or(0),
            offset_in_item,
        });
    }

    /// Lines already on their way when their source was left out are dropped too.
    pub(super) fn wanted(&self, source: Option<&LogLineSource>) -> bool {
        !self.is_aggregate() || included(&self.sources.selection, source)
    }

    fn drop_left_out(&mut self, previous: &LogSourceSelection) {
        let selection = self.sources.selection.clone();
        let keep = |source: Option<&LogLineSource>| {
            !included(previous, source) || included(&selection, source)
        };
        self.pending.retain(|(_, source)| keep(source.as_ref()));
        let following = self.pinned();
        let top = self.list.logical_scroll_top();
        let anchor = self.visible.get(top.item_ix).copied();
        let moved = self.buffer.retain(|line| keep(line.source.as_ref()));
        self.renumber(&moved, following, anchor, top.offset_in_item);
    }
}

impl Inspector {
    /// `LogSession.select`: sources that stay keep their stream and lines.
    pub(in crate::inspector) fn select_log_sources(
        &mut self,
        id: usize,
        selection: LogSourceSelection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(logs) = self.logs_state(id) else {
            return;
        };
        let previous = std::mem::replace(&mut logs.sources.selection, selection.clone());
        if logs.view.snapshot() {
            // A finite read starts over.
            self.restart_logs(id, window, cx);
            return;
        }
        logs.drop_left_out(&previous);
        logs.sources.unsent.push_back(selection);
        self.send_log_selections(id, window, cx);
        cx.notify();
    }

    /// Sends every step in order, so a source left out and taken back replays its lines.
    pub(super) fn send_log_selections(
        &mut self,
        id: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let backend = self.backend.clone();
        let Some(logs) = self.logs_state(id).filter(|logs| logs.sources.to_send()) else {
            return;
        };
        let Some(stream_id) = logs.sources.stream_id.clone() else {
            return;
        };
        logs.sources.sending = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                let next = this.update(cx, |this, _| {
                    let sources = &mut this.logs_state(id)?.sources;
                    let next = sources.unsent.pop_front();
                    if next.is_none() {
                        sources.sending = None;
                    }
                    next
                });
                let Ok(Some(next)) = next else { return };
                let applied = backend.select_log_sources(stream_id.clone(), next).await;
                if !matches!(applied, Ok(true)) {
                    // The stream reads something else than the view says, so start one that
                    // matches.
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.restart_logs(id, window, cx);
                    });
                    return;
                }
            }
        }));
    }
}
