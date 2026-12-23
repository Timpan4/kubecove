//! Log stream state of the resource detail panel, mirroring
//! `ResourceLogsPane.svelte`: one stream per target and options, batched
//! appends, pause buffering, follow-to-latest and the unseen-line count.

use super::Inspector;
use super::detail::Detail;
use super::log_view::LogView;
use crate::backend::{LogStream, LogTarget};
use crate::{log_buffer::LogBuffer, logs::MAX_RETAINED_LOG_LINES};
use gpui_kit::component::{
    IndexPath,
    input::{InputEvent, InputState},
    select::{SearchableVec, SelectEvent, SelectState},
};
use gpui_kit::{
    AppContext, Context, Entity, FollowMode, ListAlignment, ListOffset, ListState, SharedString,
    Subscription, Task, Window, px,
};
use kubecove_lib::models::{
    AggregatedLogStreamRequest, LogLineSource, PodLogStreamRequest, ResourceDetailsFull,
    StreamMessage, StreamStatus,
};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LogStatus {
    Idle,
    Connecting,
    Connected,
    Reconnecting,
    Forbidden,
    Error,
    Stopped,
}

/// `sinceOptions`.
pub(super) const SINCE: &[(Option<i64>, &str, &str)] = &[
    (None, "Any time", "Any"),
    (Some(300), "5m", "5m"),
    (Some(900), "15m", "15m"),
    (Some(3600), "1h", "1h"),
];

pub(super) struct LogsState {
    pub buffer: LogBuffer,
    /// Arrival indices in display order after the text and level filters.
    pub visible: Vec<u64>,
    /// The previous index for a refilter, or new matches for a newest-first append.
    previous: Vec<u64>,
    pub list: ListState,
    pub status: LogStatus,
    pub message: String,
    pub error: Option<String>,
    pub filter: Entity<InputState>,
    /// `logFilterTerm`: the trimmed, lowercased filter.
    pub term: String,
    pub hidden: [bool; 4],
    pub wrap: bool,
    pub latest_first: bool,
    /// `buffer.has_levels()` when the rows were last measured. The level
    /// column narrows every row, so a change remeasures the kept rows.
    levels: bool,
    /// `expandAll`: one-line rows open unless the user toggled them away.
    pub expand_all: bool,
    /// Buffer indices whose state differs from `expand_all` (`toggledRows`).
    toggled: HashSet<u64>,
    /// The buffer index whose Copy line button last copied its raw text.
    pub copied_line: Option<u64>,
    pub row_focus: RefCell<HashMap<u64, gpui_kit::FocusHandle>>,
    pub paused: bool,
    pending: VecDeque<(String, Option<LogLineSource>)>,
    pub unseen: usize,
    pub view: LogView,
    pub tail_lines: i64,
    pub since: Option<i64>,
    pub tail_menu_open: bool,
    pub tail_input: Entity<InputState>,
    pub containers: Vec<String>,
    pub container: Option<String>,
    pub container_picker: Option<Entity<SelectState<SearchableVec<SharedString>>>>,
    aggregate: bool,
    task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl LogsState {
    pub fn new(
        data: &ResourceDetailsFull,
        requested: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Inspector>,
    ) -> Self {
        let summary = &data.summary;
        let is_pod = summary.kind == "Pod";
        let mut containers = if is_pod {
            crate::logs::container_options(data.status.as_ref())
        } else {
            Vec::new()
        };
        // An init container is an option only when its logs were asked for.
        if let Some(name) = requested.filter(|name| !containers.iter().any(|item| item == name)) {
            containers.push(name.to_owned());
        }
        let selected = containers
            .iter()
            .position(|name| Some(name.as_str()) == requested)
            .unwrap_or(0);
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter logs..."));
        let tail_input = cx.new(|cx| InputState::new(window, cx).default_value("200"));
        let mut subscriptions = vec![
            cx.subscribe_in(&filter, window, |this, state, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    let term = state.read(cx).value().trim().to_lowercase();
                    if let Some(logs) = this.logs_state() {
                        logs.term = term;
                        logs.refilter();
                    }
                    cx.notify();
                }
            }),
            cx.subscribe_in(&tail_input, window, |this, state, event, window, cx| {
                let Some(logs) = this.logs_state() else {
                    return;
                };
                let text = state.read(cx).value();
                // Allow clearing the field while typing, as in LogWindow.svelte.
                if matches!(event, InputEvent::Focus)
                    || (matches!(event, InputEvent::Change) && text.is_empty())
                {
                    return;
                }
                let value = text
                    .trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|n| n.is_finite())
                    .unwrap_or(0.);
                let lines = (value.floor() as i64).clamp(i64::from(logs.view.snapshot()), 1000);
                let normalized = lines.to_string();
                if text.as_str() != normalized {
                    state.update(cx, |input, cx| input.set_value(normalized, window, cx));
                }
                if logs.tail_lines != lines {
                    logs.tail_lines = lines;
                    this.restart_logs(window, cx);
                }
            }),
        ];
        let container_picker = (!containers.is_empty()).then(|| {
            let items: Vec<SharedString> = containers.iter().cloned().map(Into::into).collect();
            let picker = cx.new(|cx| {
                SelectState::new(
                    SearchableVec::new(items),
                    Some(IndexPath::new(selected)),
                    window,
                    cx,
                )
            });
            subscriptions.push(
                cx.subscribe_in(&picker, window, |this, _, event, window, cx| {
                    let SelectEvent::Confirm(Some(name)) = event else {
                        return;
                    };
                    if let Some(logs) = this.logs_state()
                        && logs.container.as_deref() != Some(name.as_ref())
                    {
                        logs.container = Some(name.to_string());
                        this.restart_logs(window, cx);
                    }
                }),
            );
            picker
        });
        Self {
            container: containers.get(selected).cloned(),
            containers,
            container_picker,
            aggregate: matches!(
                summary.kind.as_str(),
                "Deployment" | "StatefulSet" | "Service"
            ),
            _subscriptions: subscriptions,
            ..Self::empty(filter, tail_input, LogView::new(window, cx))
        }
    }

    fn empty(filter: Entity<InputState>, tail_input: Entity<InputState>, view: LogView) -> Self {
        Self {
            buffer: LogBuffer::default(),
            visible: Vec::new(),
            previous: Vec::new(),
            list: follow_list(false),
            status: LogStatus::Idle,
            message: "Log stream idle".into(),
            error: None,
            filter,
            term: String::new(),
            hidden: [false; 4],
            wrap: true,
            latest_first: false,
            levels: false,
            expand_all: false,
            toggled: HashSet::new(),
            copied_line: None,
            row_focus: RefCell::new(HashMap::new()),
            paused: false,
            pending: VecDeque::new(),
            unseen: 0,
            view,
            tail_lines: 200,
            since: None,
            tail_menu_open: false,
            tail_input,
            container: None,
            containers: Vec::new(),
            container_picker: None,
            aggregate: false,
            task: None,
            _subscriptions: Vec::new(),
        }
    }

    pub fn is_aggregate(&self) -> bool {
        self.aggregate
    }

    pub fn connecting(&self) -> bool {
        !self.paused && matches!(self.status, LogStatus::Connecting | LogStatus::Reconnecting)
    }

    /// `statusLabel`.
    pub fn status_label(&self) -> String {
        if self.paused {
            return format!("Paused · {} buffered", self.pending.len());
        }
        match self.status {
            LogStatus::Connected if self.view.snapshot() => "Reading",
            LogStatus::Stopped if self.view.snapshot() => "Snapshot",
            LogStatus::Connected => "Live",
            LogStatus::Idle => "Idle",
            LogStatus::Connecting => "Connecting",
            LogStatus::Reconnecting => "Reconnecting",
            LogStatus::Forbidden => "Forbidden",
            LogStatus::Error => "Error",
            LogStatus::Stopped => "Stopped",
        }
        .into()
    }

    /// `tailLabel`.
    pub fn tail_label(&self) -> String {
        let since = SINCE
            .iter()
            .find(|(seconds, ..)| *seconds == self.since)
            .map_or("Any time", |(_, label, _)| label);
        let since = if self.view.range.is_some() {
            "Custom"
        } else {
            since
        };
        if self.tail_lines > 0 {
            format!("Last {} · {since}", self.tail_lines)
        } else {
            format!("New only · {since}")
        }
    }

    pub fn filtering(&self) -> bool {
        !self.term.is_empty() || self.hidden.iter().any(|hidden| *hidden)
    }

    /// Recomputes the visible rows after a filter or sort change.
    pub fn refilter(&mut self) {
        let pinned = self.pinned();
        let levels_changed = self.update_levels();
        // The two index lists swap roles, so a refilter allocates only when
        // the visible rows outgrow both.
        std::mem::swap(&mut self.visible, &mut self.previous);
        self.buffer.visible(
            &self.term,
            self.hidden,
            self.latest_first,
            &mut self.visible,
        );
        let previous = &self.previous;
        let next = &self.visible;
        // Evicted lines leave the oldest end; new lines arrive at the newest end.
        let first = self.buffer.first_index();
        self.row_focus.get_mut().retain(|index, _| *index >= first);
        if !self.latest_first {
            let evicted = previous.partition_point(|&index| index < first);
            let kept = &previous[evicted..];
            if next.starts_with(kept) {
                self.list.splice(0..evicted, 0);
                self.list
                    .splice(kept.len()..kept.len(), next.len() - kept.len());
                if levels_changed {
                    self.list.remeasure();
                }
                return;
            }
        } else {
            let kept = &previous[..previous.partition_point(|&index| index >= first)];
            if next.ends_with(kept) {
                let kept_len = kept.len();
                self.list.splice(kept_len..previous.len(), 0);
                self.list.splice(0..0, next.len() - kept_len);
                if levels_changed {
                    self.list.remeasure();
                }
                if pinned {
                    self.list.scroll_to(ListOffset::default());
                }
                return;
            }
        }
        self.list.reset(next.len());
        if pinned {
            self.jump_to_latest();
        }
    }

    fn update_levels(&mut self) -> bool {
        let levels = self.buffer.has_levels();
        std::mem::replace(&mut self.levels, levels) != levels
    }

    fn append_visible(&mut self, from: u64, pinned: bool) {
        let first = self.buffer.first_index();
        let levels_changed = self.update_levels();
        if self.latest_first {
            let kept = self.visible.partition_point(|&index| index >= first);
            self.list.splice(kept..self.visible.len(), 0);
            self.visible.truncate(kept);
            self.previous.clear();
            self.buffer
                .extend_visible(from, &self.term, self.hidden, true, &mut self.previous);
            self.list.splice(0..0, self.previous.len());
            drop(self.visible.splice(0..0, self.previous.drain(..)));
        } else {
            let evicted = self.visible.partition_point(|&index| index < first);
            self.list.splice(0..evicted, 0);
            drop(self.visible.drain(..evicted));
            let kept = self.visible.len();
            self.buffer
                .extend_visible(from, &self.term, self.hidden, false, &mut self.visible);
            self.list.splice(kept..kept, self.visible.len() - kept);
        }
        if levels_changed {
            self.list.remeasure();
        }
        if self.latest_first && pinned {
            self.list.scroll_to(ListOffset::default());
        }
    }

    /// Whether a one-line row shows its details. `LogsTab.svelte` clears the
    /// toggled set on Expand all and on Clear, and keeps `expandAll` otherwise.
    pub fn row_open(&self, index: u64) -> bool {
        self.expand_all != self.toggled.contains(&index)
    }

    pub fn toggle_row(&mut self, index: u64) {
        if !self.toggled.remove(&index) {
            self.toggled.insert(index);
        }
    }

    pub fn toggle_expand_all(&mut self) {
        self.expand_all = !self.expand_all;
        self.toggled.clear();
    }

    /// `onClear` and `resetLogLines`.
    pub fn clear(&mut self) {
        self.buffer.clear();
        self.row_focus.get_mut().clear();
        self.pending.clear();
        self.unseen = 0;
        self.visible.clear();
        self.toggled.clear();
        self.copied_line = None;
        self.list.reset(0);
        if !self.latest_first {
            self.list.set_follow_mode(FollowMode::Tail);
        }
    }

    fn append(&mut self, batch: Vec<(String, Option<LogLineSource>)>) {
        if batch.is_empty() {
            return;
        }
        if self.paused {
            self.pending.extend(batch);
            while self.pending.len() > MAX_RETAINED_LOG_LINES {
                self.pending.pop_front();
            }
            return;
        }
        let following = self.pinned();
        let first = self.buffer.first_index();
        let from = self.buffer.next_index();
        let added = self.buffer.append(batch);
        let retained = self.buffer.first_index();
        if first != retained {
            self.toggled.retain(|index| *index >= retained);
            self.row_focus
                .get_mut()
                .retain(|index, _| *index >= retained);
        }
        self.append_visible(from, following);
        if !following {
            self.unseen += added;
        }
    }

    /// Whether the view shows the latest line, as `pinnedToLatest` tracks.
    pub fn pinned(&self) -> bool {
        if self.latest_first {
            self.list.logical_scroll_top() == ListOffset::default()
        } else {
            self.list.is_following_tail() || self.visible.is_empty()
        }
    }

    /// `togglePause`.
    pub fn toggle_pause(&mut self) {
        self.paused = !self.paused;
        if !self.paused {
            let pending = Vec::from(std::mem::take(&mut self.pending));
            self.append(pending);
        }
    }

    /// `jumpToLatest`.
    pub fn jump_to_latest(&mut self) {
        self.unseen = 0;
        if self.latest_first {
            self.list.scroll_to(ListOffset::default());
        } else {
            self.list.set_follow_mode(FollowMode::Tail);
        }
    }

    pub fn set_latest_first(&mut self, latest_first: bool) {
        self.latest_first = latest_first;
        self.list = follow_list(latest_first);
        // The new list has no rows, so `refilter` must not diff against the
        // old ones: one unchanged row would otherwise splice nothing in.
        self.visible.clear();
        self.refilter();
        self.jump_to_latest();
    }

    fn target(&self, data: &ResourceDetailsFull) -> Option<LogTarget> {
        let summary = &data.summary;
        let namespace = summary.namespace.clone()?;
        let tail_lines = Some(self.tail_lines);
        if summary.kind == "Pod" {
            return Some(LogTarget::Pod(PodLogStreamRequest {
                batch_lines: true,
                cluster_context: summary.cluster.clone(),
                kubeconfig_env_var: None,
                namespace,
                pod_name: summary.name.clone(),
                previous: self.view.previous,
                container: Some(self.container.clone()?),
                tail_lines,
                since_seconds: self.since,
                time_range: self.view.range.clone(),
            }));
        }
        self.aggregate.then(|| {
            LogTarget::Aggregate(AggregatedLogStreamRequest {
                batch_lines: true,
                cluster_context: summary.cluster.clone(),
                kubeconfig_env_var: None,
                namespace,
                target_kind: summary.kind.clone(),
                target_name: summary.name.clone(),
                tail_lines,
                since_seconds: self.since,
                time_range: self.view.range.clone(),
            })
        })
    }

    fn receive(&mut self, messages: Vec<StreamMessage>) {
        let mut lines = Vec::new();
        for message in messages {
            match message {
                StreamMessage::Status {
                    status, message, ..
                } => {
                    self.status = match status {
                        StreamStatus::Connected => LogStatus::Connected,
                        StreamStatus::Reconnecting => LogStatus::Reconnecting,
                        StreamStatus::Forbidden => LogStatus::Forbidden,
                    };
                    self.message = message;
                }
                StreamMessage::LogLine { line, source, .. } => {
                    self.connected();
                    lines.push((line, source));
                }
                StreamMessage::LogLines {
                    lines: batch,
                    source,
                    ..
                } => {
                    self.connected();
                    lines.extend(batch.into_iter().map(|line| (line, source.clone())));
                }
                StreamMessage::Error { message, .. } => {
                    self.status = LogStatus::Error;
                    self.message = "Log stream error".into();
                    self.error = Some(message);
                    break;
                }
                StreamMessage::Stopped { .. } => {
                    self.status = LogStatus::Stopped;
                    self.message = if self.view.snapshot() {
                        "No log lines in this snapshot."
                    } else {
                        "Log stream stopped"
                    }
                    .into();
                    break;
                }
                StreamMessage::Started { .. }
                | StreamMessage::ResourceChanged { .. }
                | StreamMessage::ResourceEventsChanged { .. } => {}
            }
        }
        self.append(lines);
    }

    fn connected(&mut self) {
        self.status = LogStatus::Connected;
        self.message = if self.aggregate {
            "Aggregated logs connected"
        } else {
            "Log stream connected"
        }
        .into();
    }
}

fn follow_list(latest_first: bool) -> ListState {
    let list = ListState::new(0, ListAlignment::Top, px(400.));
    if !latest_first {
        list.set_follow_mode(FollowMode::Tail);
    }
    list
}

impl Inspector {
    pub(super) fn logs_state(&mut self) -> Option<&mut LogsState> {
        match &mut self.detail {
            Detail::Ready(detail) => detail.logs.as_mut(),
            _ => None,
        }
    }

    /// Starts the stream the first time the tab opens, and again on
    /// re-entry after it stopped or failed.
    pub(super) fn open_logs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Detail::Ready(detail) = &mut self.detail else {
            return;
        };
        if detail.logs.is_none() {
            detail.logs = Some(LogsState::new(
                &detail.data,
                detail.log_container.as_deref(),
                window,
                cx,
            ));
        }
        let logs = detail.logs.as_ref().expect("logs state was just created");
        if logs.task.is_none()
            || logs.status == LogStatus::Error
            || (logs.status == LogStatus::Stopped && !logs.view.snapshot())
        {
            self.restart_logs(window, cx);
        }
    }

    /// A new target or option resets the lines and opens a new stream; the
    /// old stream stops when its task drops.
    pub(super) fn restart_logs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let backend = self.backend.clone();
        let Detail::Ready(detail) = &mut self.detail else {
            return;
        };
        let target = detail
            .logs
            .as_ref()
            .and_then(|logs| logs.target(&detail.data));
        let Some(logs) = detail.logs.as_mut() else {
            return;
        };
        logs.task = None;
        logs.paused = false;
        logs.view.notice = None;
        logs.clear();
        logs.error = None;
        let Some(target) = target else {
            logs.status = LogStatus::Idle;
            logs.message = "Log stream idle".into();
            cx.notify();
            return;
        };
        logs.status = LogStatus::Connecting;
        logs.message = "Starting log stream".into();
        let read = backend.log_stream(target);
        let read = self.timings.measure("log_stream", read);
        logs.task = Some(cx.spawn_in(window, async move |this, cx| {
            let mut stream: LogStream = match read.await {
                Ok(stream) => stream,
                Err(error) => {
                    let _ = this.update(cx, |this, cx| {
                        if let Some(logs) = this.logs_state() {
                            logs.status = LogStatus::Error;
                            logs.message = "Log stream failed".into();
                            logs.error = Some(error.message);
                        }
                        cx.notify();
                    });
                    return;
                }
            };
            // One update per wake-up, like the web's per-frame flush.
            while let Some(first) = stream.messages.recv().await {
                let mut batch = vec![first];
                while let Ok(message) = stream.messages.try_recv() {
                    batch.push(message);
                }
                let updated = this.update(cx, |this, cx| {
                    let Some(logs) = this.logs_state() else {
                        return false;
                    };
                    logs.receive(batch);
                    cx.notify();
                    !matches!(logs.status, LogStatus::Stopped | LogStatus::Error)
                });
                if !matches!(updated, Ok(true)) {
                    return;
                }
            }
            // Only a terminal event confirms completion. An aborted registry task
            // drops the sender without one, so let re-entry retry even a snapshot.
            let _ = this.update(cx, |this, cx| {
                if let Some(logs) = this.logs_state() {
                    logs.task = None;
                    logs.status = LogStatus::Error;
                    logs.message = "Log stream failed".into();
                    logs.error = Some("Log stream ended unexpectedly. Retry the read.".into());
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::logs::LogLevel;
    use gpui_kit::{Empty, TestAppContext};

    #[gpui_kit::test]
    fn filtered_appends_keep_the_visible_list_and_scroll_anchor_after_eviction(
        cx: &mut TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        cx.add_window(|window, cx| {
            for latest_first in [false, true] {
                let filter = cx.new(|cx| InputState::new(window, cx));
                let tail_input = cx.new(|cx| InputState::new(window, cx));
                let mut state = LogsState::empty(filter, tail_input, LogView::new(window, cx));
                state.term = "match".into();
                state.hidden[LogLevel::Debug.index()] = true;
                state.set_latest_first(latest_first);

                let initial = (0..MAX_RETAINED_LOG_LINES).map(|index| {
                    let line = match index % 3 {
                        0 => "match",
                        1 => "unrelated",
                        _ => "level=debug msg=match",
                    };
                    (line.to_owned(), None)
                });
                state.append(initial.collect());
                let mut rebuilt = Vec::new();
                assert_matches_rebuild(&state, &mut rebuilt);
                assert!(state.visible.contains(&0));
                assert!(!state.visible.contains(&1));
                assert!(!state.visible.contains(&2));

                let anchor = 9;
                let item_ix = state
                    .visible
                    .iter()
                    .position(|&index| index == anchor)
                    .unwrap();
                let offset_in_item = px(2.);
                state.list.scroll_to(ListOffset {
                    item_ix,
                    offset_in_item,
                });
                assert!(!state.pinned());

                let batches = [
                    ["level=info msg=match", "unrelated", "level=debug msg=match"],
                    ["unrelated", "level=debug msg=match", "unrelated"],
                ];
                for batch in batches {
                    let evicted = state.buffer.first_index();
                    assert!(state.visible.contains(&evicted));
                    state.append(
                        batch
                            .into_iter()
                            .map(|line| (line.to_owned(), None))
                            .collect(),
                    );

                    assert!(state.buffer.line(evicted).is_none());
                    assert_matches_rebuild(&state, &mut rebuilt);
                    let top = state.list.logical_scroll_top();
                    assert_eq!(state.visible[top.item_ix], anchor);
                    assert_eq!(top.offset_in_item, offset_in_item);
                }
            }
            Empty
        });
    }

    fn assert_matches_rebuild(state: &LogsState, rebuilt: &mut Vec<u64>) {
        state
            .buffer
            .visible(&state.term, state.hidden, state.latest_first, rebuilt);
        assert_eq!(&state.visible, rebuilt);
        assert_eq!(state.list.item_count(), rebuilt.len());
    }
}
