use super::{log_batches::emit_log_batch, log_window::LogRange, send};
use crate::commands::ClusterAccess;
use crate::models::{
    AggregatedLogStreamRequest, LogPodSelection, LogSourceSelection, LogSourceStatus,
    StreamMessage, StreamStatus,
};
use crate::runtime::Channel;
use futures_util::StreamExt;
use k8s_openapi::api::core::v1::Pod;
use kube::{
    Client,
    api::{Api, ListParams, WatchEvent, WatchParams},
};
use kubecove_kube::commands::SessionScope;
use std::{
    collections::{BTreeSet, HashMap},
    time::Duration,
};

use tokio::{
    sync::mpsc,
    task::{AbortHandle, Id, JoinError, JoinSet},
};

mod board;
mod owner;
mod source;
mod targets;
use board::SourceBoard;
use source::{SourceReporter, bound_message, stream_log_source};
#[cfg(feature = "bench-support")]
pub use targets::benchmark_log_sources_from_pods;
use targets::{PodSources, resolve_target_selector};

const MAX_AGGREGATED_LOG_SOURCES: usize = 50;
const RECONNECT_DELAY: Duration = Duration::from_secs(1);
const LIST_RETRY_DELAY: Duration = Duration::from_secs(2);
/// Bounds a selection sent by a client.
const MAX_SELECTION_ENTRIES: usize = 1_000;
const WATCHING_FOR_PODS: &str = "Watching for matching Pods";
const POLLING_FOR_PODS: &str = "Polling for matching Pods";

#[derive(Clone)]
struct LogStreamOptions {
    batch_lines: bool,
    tail_lines: Option<i64>,
    since_seconds: Option<i64>,
    range: Option<LogRange>,
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct LogSourceKey {
    pub pod_name: String,
    /// The API addresses Pods by name, but a source lives and dies with one UID.
    /// Empty when the API returned none.
    pub pod_uid: String,
    pub container: String,
}

impl LogSourceKey {
    fn uid(&self) -> Option<String> {
        Some(self.pod_uid.clone()).filter(|uid| !uid.is_empty())
    }
}

enum SourceOutcome {
    Finished,
    Failed(String),
}

/// Sent by a source task before its cooldown, so the client hears of it at once.
struct SourceUpdate {
    /// Tells a replaced task's late update from its successor's.
    task: Id,
    source: LogSourceKey,
    event: SourceEvent,
}

enum SourceEvent {
    /// With the container's restart count, when the Pod was read.
    Opened(Option<i32>),
    /// How far the line timestamps are from their arrival.
    Clock(Option<i64>),
    Closed(LogSourceStatus, Option<String>),
}

#[derive(Default)]
struct SourceStreams {
    tasks: JoinSet<SourceOutcome>,
    handles: HashMap<LogSourceKey, AbortHandle>,
    /// Sources whose log opened. Only the first open replays the tail, so a container that
    /// had not started yet loses nothing.
    attached: BTreeSet<LogSourceKey>,
    /// Sources that a pod event or watch renewal asked to retry while their task still
    /// ran or cooled down. They reconnect when that task finishes.
    retry: BTreeSet<LogSourceKey>,
}

impl SourceStreams {
    /// Forgets the finished task `id` and returns its source.
    fn retire(&mut self, id: Id) -> Option<LogSourceKey> {
        let source = self
            .handles
            .iter()
            .find(|(_, handle)| handle.id() == id)
            .map(|(source, _)| source.clone())?;
        self.handles.remove(&source);
        Some(source)
    }
}

struct AggregateLogs {
    client: Client,
    namespace: String,
    options: LogStreamOptions,
    channel: Channel<StreamMessage>,
    stream_id: String,
    streams: SourceStreams,
    pods: PodSources,
    selected: Vec<LogSourceKey>,
    /// Selected sources, those over the limit included.
    wanted: usize,
    selection: LogSourceSelection,
    selections: mpsc::UnboundedReceiver<LogSourceSelection>,
    updates: (
        mpsc::UnboundedSender<SourceUpdate>,
        mpsc::UnboundedReceiver<SourceUpdate>,
    ),
    board: SourceBoard,
    /// Whether the client asked for the state of each source.
    report: bool,
    /// The status text while no Pod matches.
    empty_message: &'static str,
}

pub(super) fn valid_selection(selection: &LogSourceSelection) -> bool {
    let uids = match &selection.pods {
        LogPodSelection::Follow { excluded } => excluded,
        LogPodSelection::Pinned { uids } => uids,
    };
    uids.len() <= MAX_SELECTION_ENTRIES
        && selection.excluded_containers.len() <= MAX_SELECTION_ENTRIES
}

pub(super) async fn run_aggregated_log_stream(
    stream_id: String,
    access: ClusterAccess,
    request: AggregatedLogStreamRequest,
    range: Option<LogRange>,
    channel: Channel<StreamMessage>,
    selections: mpsc::UnboundedReceiver<LogSourceSelection>,
) {
    let client = if range.is_some() {
        access.read_client(&request.cluster_context).await
    } else {
        access.stream_client(&request.cluster_context).await
    };
    let client = match client {
        Ok(client) => client,
        Err(err) => {
            send_error(&channel, stream_id, err.message);
            return;
        }
    };

    let (selector, owner) = match resolve_target_selector(client.clone(), &request).await {
        Ok(selector) => selector,
        Err(err) => {
            send_error(&channel, stream_id, err.message);
            return;
        }
    };
    let pods = Api::namespaced(client.clone(), &request.namespace);
    let mut logs = AggregateLogs {
        client,
        namespace: request.namespace,
        options: LogStreamOptions {
            batch_lines: request.batch_lines,
            tail_lines: Some(super::clamp_tail_lines(request.tail_lines)),
            since_seconds: request.since_seconds,
            range,
        },
        channel,
        stream_id,
        streams: SourceStreams::default(),
        pods: PodSources::for_owner(owner),
        selected: Vec::new(),
        wanted: 0,
        report: request.selection.is_some(),
        selection: request.selection.unwrap_or_default(),
        selections,
        updates: mpsc::unbounded_channel(),
        board: SourceBoard::default(),
        empty_message: WATCHING_FOR_PODS,
    };
    if range.is_some() {
        logs.snapshot(&pods, &selector).await;
    } else {
        logs.watch_pods(&pods, &selector).await;
    }
}

impl AggregateLogs {
    /// A closed time window takes one list and one finite GET per selected
    /// source. No watch, retry, or tail replay after EOF.
    async fn snapshot(&mut self, pods: &Api<Pod>, selector: &str) {
        let params = ListParams::default().labels(selector);
        let list =
            match tokio::time::timeout(kubecove_kube::REQUEST_READ_TIMEOUT, pods.list(&params))
                .await
            {
                Ok(Ok(list)) => list,
                Ok(Err(error)) => {
                    send_error(
                        &self.channel,
                        self.stream_id.clone(),
                        format!("Log Pod list failed: {error}"),
                    );
                    return;
                }
                Err(_) => {
                    send_error(
                        &self.channel,
                        self.stream_id.clone(),
                        "Log Pod list timed out".into(),
                    );
                    return;
                }
            };
        self.empty_message = "No matching Pods";
        if !self.relist(&list.items, false).await {
            return;
        }
        let mut failures = Vec::new();
        while let Some(result) = self.streams.tasks.join_next().await {
            match result {
                Ok(SourceOutcome::Finished) => {}
                Ok(SourceOutcome::Failed(mut message)) => {
                    bound_message(&mut message);
                    failures.push(message);
                }
                Err(error) => failures.push(error.to_string()),
            }
        }
        self.apply_updates();
        self.send_report();
        if !failures.is_empty() {
            send_error(
                &self.channel,
                self.stream_id.clone(),
                format!(
                    "Log snapshot incomplete ({} of {} sources failed): {}",
                    failures.len(),
                    self.selected.len(),
                    failures.join("; ")
                ),
            );
            return;
        }
        send(
            &self.channel,
            StreamMessage::Stopped {
                stream_id: self.stream_id.clone(),
            },
        );
    }

    async fn watch_pods(&mut self, pods: &Api<Pod>, selector: &str) {
        let list_params = ListParams::default().labels(selector);
        let watch_params = WatchParams::default()
            .labels(selector)
            .timeout(super::watch::WATCH_TIMEOUT_SECS);
        let mut cursor = None;
        loop {
            let needs_list = cursor.is_none();
            if needs_list {
                match pods.list(&list_params).await {
                    Ok(list) => {
                        cursor = usable_version(list.metadata.resource_version);
                        if !self.relist(&list.items, false).await {
                            return;
                        }
                    }
                    Err(err) => {
                        if !self.reconnecting(format!("Log pod list failed: {err}")) {
                            return;
                        }
                        self.wait_joining_sources(LIST_RETRY_DELAY).await;
                        continue;
                    }
                }
            }

            let failure = match pods
                .watch(&watch_params, cursor.as_deref().unwrap_or("0"))
                .await
            {
                Ok(stream) => {
                    if !needs_list {
                        // A renewed watch retries finished sources, as a relist does.
                        self.reconcile_sources();
                        if !self.connected() {
                            return;
                        }
                    }
                    let mut stream = stream.boxed();
                    loop {
                        let event = tokio::select! {
                            event = stream.next() => event,
                            () = self.source_change() => continue,
                        };
                        match event {
                            Some(Ok(WatchEvent::Error(status))) => {
                                let message = if status.message.is_empty() {
                                    "Kubernetes pod watch returned an error".to_string()
                                } else {
                                    status.message
                                };
                                break Some((Some(status.code), message));
                            }
                            Some(Ok(event)) => {
                                cursor =
                                    usable_version(super::watch::watch_resource_version(&event));
                                let pod_event = !matches!(event, WatchEvent::Bookmark(_));
                                let settled = match &event {
                                    WatchEvent::Added(pod) | WatchEvent::Modified(pod) => {
                                        self.verify_owners(std::slice::from_ref(pod)).await
                                    }
                                    _ => false,
                                };
                                if self.pods.apply(event) || settled {
                                    if !self.sync_sources(true) {
                                        return;
                                    }
                                } else if pod_event {
                                    // A status change, such as a restarted container, can
                                    // make a finished source's log readable again.
                                    self.reconcile_sources();
                                }
                            }
                            Some(Err(err)) => break Some(watch_failure(&err)),
                            None => break None,
                        }
                    }
                }
                Err(err) => Some(watch_failure(&err)),
            };
            if let Some((code, message)) = failure {
                match code {
                    Some(403) => return self.poll_pods(pods, &list_params).await,
                    Some(410) => cursor = None,
                    _ => {}
                }
                if !self.reconnecting(message) {
                    return;
                }
            }
            self.wait_joining_sources(RECONNECT_DELAY).await;
        }
    }

    async fn poll_pods(&mut self, pods: &Api<Pod>, params: &ListParams) {
        self.empty_message = POLLING_FOR_PODS;
        // Both clients replace the status text as logs arrive. Put the one-time warning
        // in the log output so it remains visible alongside container logs.
        if !emit_log_batch(
            &self.stream_id,
            None,
            self.options.batch_lines,
            vec![format!(
                "WARN Pod watch permission denied. {POLLING_FOR_PODS}."
            )],
            |message| send(&self.channel, message),
        ) || !self.connected()
        {
            return;
        }

        let mut list_failed = false;
        loop {
            let delay = if list_failed {
                LIST_RETRY_DELAY
            } else {
                RECONNECT_DELAY
            };
            self.wait_joining_sources(delay).await;
            match pods.list(params).await {
                Ok(list) => {
                    if !self.relist(&list.items, !list_failed).await {
                        return;
                    }
                    list_failed = false;
                }
                Err(err) => {
                    if !list_failed && !self.reconnecting(format!("Log pod list failed: {err}")) {
                        return;
                    }
                    list_failed = true;
                }
            }
        }
    }

    /// Waits for one change in the sources and handles it. Cancel safe: nothing changes
    /// before an await completes.
    ///
    /// A finished source waits for a pod event or the watch renewal before it reconnects.
    /// Reconnecting here would request a waiting or completed container's log every second.
    /// A retry asked for while the task ran is honored now.
    async fn source_change(&mut self) {
        let due = self.board.due().filter(|_| self.report);
        tokio::select! {
            Some(finished) = self.streams.tasks.join_next_with_id(), if !self.streams.tasks.is_empty() => {
                self.source_finished(finished);
            }
            Some(update) = self.updates.1.recv() => self.source_updated(update),
            Some(selection) = self.selections.recv() => {
                self.selection = selection;
                // Before the first list there is nothing to select from.
                if self.board.listed() {
                    self.sync_sources(true);
                }
            }
            () = tokio::time::sleep_until(due.unwrap_or_else(tokio::time::Instant::now)), if due.is_some() => {
                self.send_report();
            }
            else => std::future::pending().await,
        }
    }

    fn send_report(&mut self) {
        if self.report {
            let unverified = self
                .selected
                .iter()
                .find_map(|source| self.pods.unverified(source));
            let report = self.board.report(&self.stream_id, unverified);
            send(&self.channel, report);
        }
    }

    fn apply_updates(&mut self) {
        while let Ok(update) = self.updates.1.try_recv() {
            self.source_updated(update);
        }
    }

    fn source_updated(&mut self, update: SourceUpdate) {
        let SourceUpdate {
            task,
            source,
            event,
        } = update;
        if self.streams.handles.get(&source).map(AbortHandle::id) != Some(task) {
            return;
        }
        match event {
            SourceEvent::Opened(restart) => {
                let again = !self.streams.attached.insert(source.clone());
                self.board.opened(&source, restart, again);
            }
            SourceEvent::Clock(offset) => self.board.set_clock(&source, offset),
            SourceEvent::Closed(status, message) => self.board.set(&source, status, message),
        }
    }

    async fn verify_owners(&mut self, pods: &[Pod]) -> bool {
        let settled = self.pods.verify(&self.client, &self.namespace, pods).await;
        if settled {
            self.board.changed();
        }
        settled
    }

    async fn relist(&mut self, pods: &[Pod], quiet: bool) -> bool {
        self.verify_owners(pods).await;
        self.pods.replace(pods);
        self.sync_sources(quiet)
    }

    /// Retires tasks during retry delays and between polls, when there is no watch
    /// stream to join them. The next list can then reconnect a finished source.
    async fn wait_joining_sources(&mut self, delay: Duration) {
        let wait = tokio::time::sleep(delay);
        tokio::pin!(wait);
        loop {
            tokio::select! {
                () = &mut wait => return,
                () = self.source_change() => {}
            }
        }
    }

    fn reconnecting(&self, message: String) -> bool {
        send_status(
            &self.channel,
            &self.stream_id,
            StreamStatus::Reconnecting,
            message,
        )
    }

    fn connected(&self) -> bool {
        send_status(
            &self.channel,
            &self.stream_id,
            StreamStatus::Connected,
            aggregate_status_message(self.wanted, self.selected.len(), self.empty_message),
        )
    }

    /// `quiet` sends a status only when the sources changed.
    fn sync_sources(&mut self, quiet: bool) -> bool {
        // A replaced Pod has another UID, so its containers are other sources.
        let selected = self.pods.select(&self.selection, &self.selected);
        self.board.sync(&selected.active, &selected.left_out);
        for (source, status) in &selected.left_out {
            if *status == LogSourceStatus::Unverified {
                let reason = self.pods.unverified(source).map(str::to_owned);
                self.board.set(source, *status, reason);
            }
        }
        let changed = selected.active != self.selected || selected.wanted != self.wanted;
        self.selected = selected.active;
        self.wanted = selected.wanted;
        self.reconcile_sources();
        (quiet && !changed) || self.connected()
    }

    /// Retries every selected source: a source whose task still runs or cools down is marked
    /// to retry when it finishes. Only pod events, relists and watch renewals call this.
    fn reconcile_sources(&mut self) {
        let desired = std::mem::take(&mut self.selected);
        self.streams
            .attached
            .retain(|source| desired.binary_search(source).is_ok());
        self.streams
            .retry
            .retain(|source| desired.binary_search(source).is_ok());
        self.streams.handles.retain(|source, handle| {
            let retained = desired.binary_search(source).is_ok();
            if !retained {
                handle.abort();
            }
            retained
        });
        for source in &desired {
            if self.streams.handles.contains_key(source) {
                self.streams.retry.insert(source.clone());
            } else {
                self.streams.retry.remove(source);
                self.spawn_source(source.clone());
            }
        }
        self.selected = desired;
    }

    /// Forgets a finished task and reconnects only its own source, if a retry was asked for.
    /// Reconciling every source here would mark the others still cooling down for retry, and
    /// sources that finish at different times would then keep re-arming each other.
    fn source_finished(&mut self, finished: Result<(Id, SourceOutcome), JoinError>) {
        // The task's own updates decide whether a retry replays the tail.
        self.apply_updates();
        let id = finished.map_or_else(|error| error.id(), |(id, _)| id);
        if let Some(source) = self.streams.retire(id)
            && self.streams.retry.remove(&source)
        {
            self.spawn_source(source);
        }
    }

    fn spawn_source(&mut self, source: LogSourceKey) {
        // Its log ended with the container. Another read could only add a false gap.
        if self.pods.terminating(&source) {
            return;
        }
        let mut options = self.options.clone();
        if self.streams.attached.contains(&source) {
            options.tail_lines = Some(0);
        }
        let follow = options.range.is_none();
        let stream = stream_log_source(
            self.client.clone(),
            self.namespace.clone(),
            source.clone(),
            options,
            self.channel.clone(),
            self.stream_id.clone(),
            SourceReporter {
                updates: self.updates.0.clone(),
                verify: self.report && !source.pod_uid.is_empty(),
                inline_errors: !self.report,
            },
        );
        let scope = SessionScope::current();
        let handle = self.streams.tasks.spawn(async move {
            let outcome = if let Some(scope) = scope {
                scope.run(stream).await
            } else {
                stream.await
            };
            // Instant EOF or an unavailable container must not spin on log GETs.
            if follow {
                tokio::time::sleep(RECONNECT_DELAY).await;
            }
            outcome
        });
        self.streams.handles.insert(source, handle);
    }
}

fn usable_version(version: Option<String>) -> Option<String> {
    version.filter(|version| !version.is_empty() && version != "0")
}

fn watch_failure(error: &kube::Error) -> (Option<u16>, String) {
    let code = match error {
        kube::Error::Api(status) => Some(status.code),
        _ => None,
    };
    (code, format!("Log pod watch failed: {error}"))
}

fn send_error(channel: &Channel<StreamMessage>, stream_id: String, message: String) {
    send(channel, StreamMessage::Error { stream_id, message });
}

fn send_status(
    channel: &Channel<StreamMessage>,
    stream_id: &str,
    status: StreamStatus,
    message: String,
) -> bool {
    send(
        channel,
        StreamMessage::Status {
            stream_id: stream_id.to_string(),
            status,
            message,
        },
    )
}

fn aggregate_status_message(
    total_sources: usize,
    active_sources: usize,
    empty_message: &str,
) -> String {
    match (total_sources, active_sources) {
        (0, _) => empty_message.to_string(),
        (total, active) if total > active => {
            format!("Streaming first {active} of {total} pod containers")
        }
        (_, 1) => "Streaming 1 pod container".to_string(),
        (_, active) => format!("Streaming {active} pod containers"),
    }
}

#[cfg(test)]
#[path = "aggregate_logs_tests.rs"]
mod tests;
