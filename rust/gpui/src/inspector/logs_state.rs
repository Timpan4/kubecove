//! Log stream state of the resource detail panel, mirroring
//! `ResourceLogsPane.svelte`: one stream per target and options, batched
//! appends, pause buffering, follow-to-latest and the unseen-line count.

use super::Inspector;
use super::detail::Detail;
use super::exec::PodState;
use super::log_view::{LogRun, LogView};
use crate::backend::{LogStream, LogTarget};
use crate::{
    log_buffer::{LogBuffer, LogEntry},
    log_sources::SourceReport,
    logs::MAX_RETAINED_LOG_LINES,
};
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
    ResourceSummary, StreamMessage, StreamStatus,
};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};

mod sources;
use sources::LogSources;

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
    /// Finds this stream wherever it lives: in the detail panel or the session dock.
    pub id: usize,
    /// The exact target, fixed when the state is created.
    pub resource: ResourceSummary,
    /// The Pod the current stream reads. Set when it starts, then kept once docked.
    pub started_uid: Option<String>,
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
    pending: VecDeque<LogEntry>,
    /// What an aggregate stream reads.
    pub sources: LogSources,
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
    pub(super) task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl LogsState {
    pub fn new(
        id: usize,
        data: &ResourceDetailsFull,
        requested: Option<&LogRun>,
        window: &mut Window,
        cx: &mut Context<Inspector>,
    ) -> Self {
        let summary = &data.summary;
        let name = requested.map(|run| run.container.as_str());
        let is_pod = summary.kind == "Pod";
        let mut containers = if is_pod {
            crate::logs::container_options(data.status.as_ref())
        } else {
            Vec::new()
        };
        // An init container is an option only when its logs were asked for.
        if let Some(name) = name.filter(|name| !containers.iter().any(|item| item == name)) {
            containers.push(name.to_owned());
        }
        let selected = containers
            .iter()
            .position(|option| Some(option.as_str()) == name)
            .unwrap_or(0);
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter logs..."));
        let tail_input = cx.new(|cx| InputState::new(window, cx).default_value("200"));
        let mut subscriptions = vec![
            cx.subscribe_in(&filter, window, move |this, state, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    let term = state.read(cx).value().trim().to_lowercase();
                    if let Some(logs) = this.logs_state(id) {
                        logs.term = term;
                        logs.refilter();
                    }
                    cx.notify();
                }
            }),
            cx.subscribe_in(
                &tail_input,
                window,
                move |this, state, event, window, cx| {
                    let Some(logs) = this.logs_state(id) else {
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
                        this.restart_logs(id, window, cx);
                    }
                },
            ),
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
            subscriptions.push(cx.subscribe_in(
                &picker,
                window,
                move |this, _, event, window, cx| {
                    let SelectEvent::Confirm(Some(name)) = event else {
                        return;
                    };
                    if let Some(logs) = this.logs_state(id)
                        && logs.container.as_deref() != Some(name.as_ref())
                    {
                        logs.container = Some(name.to_string());
                        this.restart_logs(id, window, cx);
                    }
                },
            ));
            picker
        });
        let mut view = LogView::new(window, cx);
        view.previous = requested.is_some_and(|run| run.previous);
        Self {
            container: containers.get(selected).cloned(),
            containers,
            container_picker,
            aggregate: matches!(
                summary.kind.as_str(),
                "Deployment" | "StatefulSet" | "Service"
            ),
            _subscriptions: subscriptions,
            ..Self::empty(id, summary.clone(), filter, tail_input, view)
        }
    }

    fn empty(
        id: usize,
        resource: ResourceSummary,
        filter: Entity<InputState>,
        tail_input: Entity<InputState>,
        view: LogView,
    ) -> Self {
        Self {
            id,
            resource,
            started_uid: None,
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
            sources: LogSources::default(),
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
            let dropped = match self.sources.paused_drops {
                0 => String::new(),
                lines => format!(", {lines} dropped"),
            };
            return format!("Paused · {} buffered{dropped}", self.pending.len());
        }
        match self.status {
            _ if self.nothing_selected() => "Not reading",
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
        self.sources.dropped = false;
        self.sources.paused_drops = 0;
        self.view.kept = None;
        self.list.reset(0);
        if !self.latest_first {
            self.list.set_follow_mode(FollowMode::Tail);
        }
    }

    fn append(&mut self, batch: Vec<LogEntry>) {
        if batch.is_empty() {
            return;
        }
        let held = if self.paused {
            self.pending.len()
        } else {
            self.buffer.len()
        };
        let arrived = held + batch.len();
        self.sources.dropped |= arrived > MAX_RETAINED_LOG_LINES;
        if self.paused {
            self.pending.extend(batch);
            if self.aggregate && self.pending.len() > MAX_RETAINED_LOG_LINES {
                self.buffer.trim_ordered(&mut self.pending);
            }
            while self.pending.len() > MAX_RETAINED_LOG_LINES {
                self.pending.pop_front();
            }
            self.sources.paused_drops += arrived - self.pending.len();
            return;
        }
        if self.aggregate {
            self.append_ordered(batch);
            return;
        }
        let following = self.pinned();
        let first = self.buffer.first_index();
        let from = self.buffer.next_index();
        let added = self.buffer.append(batch);
        self.forget_evicted(first);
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
        if self.paused {
            self.sources.paused_drops = 0;
        } else {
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

    pub fn is_pod(&self) -> bool {
        self.resource.kind == "Pod"
    }

    pub fn ended(&self) -> bool {
        matches!(self.status, LogStatus::Error | LogStatus::Stopped)
    }

    fn target(&self) -> Option<LogTarget> {
        let summary = &self.resource;
        let namespace = summary.namespace.clone()?;
        let tail_lines = Some(self.tail_lines);
        if summary.kind == "Pod" {
            return Some(LogTarget::Pod(PodLogStreamRequest {
                batch_lines: true,
                cluster_context: summary.cluster.clone(),
                kubeconfig_env_var: None,
                namespace,
                pod_name: summary.name.clone(),
                pod_uid: self.started_uid.clone(),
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
                selection: Some(self.sources.selection.clone()),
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
                    if self.wanted(source.as_ref()) {
                        lines.push((line, source));
                    }
                }
                StreamMessage::LogLines {
                    lines: batch,
                    source,
                    ..
                } => {
                    self.connected();
                    if !self.wanted(source.as_ref()) {
                        continue;
                    }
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
                StreamMessage::Started { stream_id, .. } => self.sources.opened(stream_id),
                StreamMessage::LogSources {
                    sources,
                    unlisted,
                    limit,
                    unverified,
                    ..
                } => {
                    self.sources.report =
                        Some(SourceReport::new(sources, unlisted, limit, unverified));
                }
                StreamMessage::ResourceChanged { .. }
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
    pub(super) fn logs_state(&mut self, id: usize) -> Option<&mut LogsState> {
        let own = match &mut self.detail {
            Detail::Ready(detail) => detail.logs.as_mut(),
            _ => None,
        };
        own.into_iter()
            .chain(self.dock.logs.iter_mut().map(|tab| &mut tab.logs))
            .find(|logs| logs.id == id)
    }

    /// Starts the stream the first time the tab opens, and again on
    /// re-entry after it stopped or failed. A target whose stream is in the
    /// dock keeps that one view until the user opens another.
    pub(super) fn open_logs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Detail::Ready(detail) = &self.detail else {
            return;
        };
        if detail.logs.is_none() && self.docked_answer(detail).is_some() {
            return;
        }
        self.open_own_logs(window, cx);
    }

    pub(super) fn open_own_logs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.dock.next_log_id();
        let Detail::Ready(detail) = &mut self.detail else {
            return;
        };
        let logs = detail.logs.get_or_insert_with(|| {
            let requested = detail.log_target.as_ref();
            let mut logs = LogsState::new(id, &detail.data, requested, window, cx);
            if let Some(range) = detail.log_range.clone() {
                logs.read_range(range, window, cx);
            }
            logs
        });
        if logs.task.is_none()
            || logs.status == LogStatus::Error
            || (logs.status == LogStatus::Stopped && !logs.view.snapshot())
        {
            let id = logs.id;
            self.restart_logs(id, window, cx);
        }
    }

    /// A new target or option resets the lines and opens a new stream; the
    /// old stream stops when its task drops. A docked Pod stream first reads
    /// the Pod, and only the Pod it started in may be read again. Its lines stay
    /// until that check passes, so a refused start loses nothing.
    pub(super) fn restart_logs(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let backend = self.backend.clone();
        let docked = self.dock.logs.iter().any(|tab| tab.logs.id == id);
        let current_uid = match &self.detail {
            Detail::Ready(detail) if !docked => super::exec::details_uid(&detail.data)
                .map(str::to_owned)
                .or_else(|| detail.listed_uid.clone()),
            _ => None,
        };
        let timings = self.timings.clone();
        let Some(logs) = self.logs_state(id) else {
            return;
        };
        let check = docked && logs.is_pod();
        if !docked {
            logs.started_uid = current_uid;
        }
        let target = logs.target();
        logs.task = None;
        if check && target.is_some() {
            logs.keep_lines();
        } else {
            logs.begin_lines();
        }
        logs.paused = false;
        logs.view.notice = None;
        logs.error = None;
        logs.sources.restart();
        let Some(target) = target else {
            logs.status = LogStatus::Idle;
            logs.message = "Log stream idle".into();
            cx.notify();
            return;
        };
        let pod = check.then(|| (logs.resource.clone(), logs.started_uid.clone()));
        logs.status = LogStatus::Connecting;
        logs.message = "Starting log stream".into();
        logs.task = Some(cx.spawn_in(window, async move |this, cx| {
            if let Some((resource, uid)) = pod {
                let state = PodState::from_read(uid.as_deref(), backend.details(resource).await);
                let allowed = this.update(cx, |this, cx| {
                    cx.notify();
                    this.docked_log_checked(id, state)
                });
                if !matches!(allowed, Ok(true)) {
                    return;
                }
            }
            let read = timings.measure("log_stream", backend.log_stream(target));
            let mut stream: LogStream = match read.await {
                Ok(stream) => stream,
                Err(error) => {
                    let _ = this.update(cx, |this, cx| {
                        if let Some(logs) = this.logs_state(id) {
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
                let updated = this.update_in(cx, |this, window, cx| {
                    let Some(logs) = this.logs_state(id) else {
                        return false;
                    };
                    logs.receive(batch);
                    cx.notify();
                    let open = !matches!(logs.status, LogStatus::Stopped | LogStatus::Error);
                    this.send_log_selections(id, window, cx);
                    open
                });
                if !matches!(updated, Ok(true)) {
                    return;
                }
            }
            // Only a terminal event confirms completion. An aborted registry task
            // drops the sender without one, so let re-entry retry even a snapshot.
            let _ = this.update(cx, |this, cx| {
                if let Some(logs) = this.logs_state(id) {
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
mod tests;
