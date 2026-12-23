use crate::models::{
    LogSourceSelection, ResourceWatchStart, StreamMessage, StreamStatus, WatchResourceKey,
    WatchResourceTarget,
};
use crate::runtime::{Channel, JoinHandle};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
use tokio::sync::mpsc::UnboundedSender;

#[derive(Clone)]
pub(super) struct StreamBroadcaster {
    subscribers: Arc<Mutex<HashMap<String, Channel<StreamMessage>>>>,
    connection: Arc<Mutex<Connection>>,
}

#[derive(Default)]
struct Connection {
    report: ConnectionState,
    /// The resourceVersion up to which a resource watch has sent every change.
    /// Known only while the watch runs without a gap from the version its first
    /// subscriber gave. A start at "0" or a 410 reset replays objects to the
    /// subscribers present then, so the position is unknown from there on.
    position: Option<String>,
}

/// The last connection report, replayed to late subscribers. A status report
/// replaces an error report and the reverse, except that a reconnecting status
/// keeps the error that caused it.
#[derive(Default)]
enum ConnectionState {
    #[default]
    Unreported,
    Status {
        status: StreamStatus,
        message: String,
        cause: Option<String>,
    },
    Failed(String),
}

impl StreamBroadcaster {
    fn new() -> Self {
        Self::at(None)
    }

    /// A resource watch that first connects at `position`.
    fn at(position: Option<String>) -> Self {
        Self {
            subscribers: Arc::new(Mutex::new(HashMap::new())),
            connection: Arc::new(Mutex::new(Connection {
                report: ConnectionState::default(),
                position,
            })),
        }
    }

    /// Adds a subscriber whose rows are at `resource_version`. When the watch
    /// is not at that version, it may already have sent changes those rows
    /// lack, so the subscriber gets `resync` once and re-lists. A subscriber
    /// without a version keeps the behavior of a watch it joins.
    fn add_at(
        &self,
        stream_id: String,
        channel: Channel<StreamMessage>,
        resource_version: Option<&str>,
        resync: WatchResourceTarget,
    ) {
        let connection = self.connection.lock().expect("stream connection lock");
        if resource_version.is_some_and(|version| connection.position.as_deref() != Some(version)) {
            let _ = channel.send(StreamMessage::ResourceChanged {
                stream_id: stream_id.clone(),
                target: resync,
                action: "resync".to_string(),
            });
        }
        self.add_locked(&connection, stream_id, channel);
    }

    fn add(&self, stream_id: String, channel: Channel<StreamMessage>) {
        let connection = self.connection.lock().expect("stream connection lock");
        self.add_locked(&connection, stream_id, channel);
    }

    fn add_locked(
        &self,
        connection: &Connection,
        stream_id: String,
        channel: Channel<StreamMessage>,
    ) {
        // Serialize replay with status changes so a late subscriber cannot receive
        // an older connection state after a newer broadcast.
        let connection = &connection.report;
        let error = match connection {
            ConnectionState::Failed(message) => Some(message),
            ConnectionState::Status { cause, .. } => cause.as_ref(),
            ConnectionState::Unreported => None,
        };
        if let Some(message) = error {
            let _ = channel.send(StreamMessage::Error {
                stream_id: stream_id.clone(),
                message: message.clone(),
            });
        }
        if let ConnectionState::Status {
            status, message, ..
        } = connection
        {
            let _ = channel.send(StreamMessage::Status {
                stream_id: stream_id.clone(),
                status: *status,
                message: message.clone(),
            });
        }
        self.subscribers
            .lock()
            .expect("stream subscribers lock")
            .insert(stream_id, channel);
    }

    fn remove(&self, stream_id: &str) -> usize {
        let mut subscribers = self.subscribers.lock().expect("stream subscribers lock");
        subscribers.remove(stream_id);
        subscribers.len()
    }

    fn is_empty(&self) -> bool {
        self.subscribers
            .lock()
            .expect("stream subscribers lock")
            .is_empty()
    }

    fn send(&self, message: impl Fn(&str) -> StreamMessage) -> bool {
        let subscribers = self
            .subscribers
            .lock()
            .expect("stream subscribers lock")
            .clone();
        if subscribers.is_empty() {
            return false;
        }

        let mut failed = Vec::new();
        for (stream_id, channel) in &subscribers {
            if channel.send(message(stream_id)).is_err() {
                failed.push(stream_id.clone());
            }
        }
        if !failed.is_empty() {
            let mut subscribers = self.subscribers.lock().expect("stream subscribers lock");
            for stream_id in failed {
                subscribers.remove(&stream_id);
            }
        }
        !self
            .subscribers
            .lock()
            .expect("stream subscribers lock")
            .is_empty()
    }

    pub(super) fn status(&self, status: StreamStatus, message: String) -> bool {
        let mut connection = self.connection.lock().expect("stream connection lock");
        let cause = match std::mem::take(&mut connection.report) {
            _ if status == StreamStatus::Connected => None,
            ConnectionState::Failed(error) => Some(error),
            ConnectionState::Status { cause, .. } => cause,
            ConnectionState::Unreported => None,
        };
        connection.report = ConnectionState::Status {
            status,
            message: message.clone(),
            cause,
        };
        self.send(move |stream_id| StreamMessage::Status {
            stream_id: stream_id.to_string(),
            status,
            message: message.clone(),
        })
    }

    pub(super) fn error(&self, message: String) -> bool {
        let mut connection = self.connection.lock().expect("stream connection lock");
        connection.report = ConnectionState::Failed(message.clone());
        self.send(move |stream_id| StreamMessage::Error {
            stream_id: stream_id.to_string(),
            message: message.clone(),
        })
    }

    /// Records that the watch has sent every change up to `version`. Under the
    /// connection lock, so a joining subscriber compares against the position
    /// of the changes it did not receive.
    pub(super) fn advance(&self, version: Option<String>) {
        let mut connection = self.connection.lock().expect("stream connection lock");
        if connection.position.is_some() {
            connection.position = version;
        }
    }

    /// A 410 restarts the watch at "0", which replays every object.
    pub(super) fn forget_position(&self) {
        self.connection
            .lock()
            .expect("stream connection lock")
            .position = None;
    }

    pub(super) fn resource_changed(
        &self,
        target: WatchResourceTarget,
        action: String,
        version: Option<String>,
    ) -> bool {
        let mut connection = self.connection.lock().expect("stream connection lock");
        if connection.position.is_some() {
            connection.position = version;
        }
        self.send(move |stream_id| StreamMessage::ResourceChanged {
            stream_id: stream_id.to_string(),
            target: target.clone(),
            action: action.clone(),
        })
    }

    pub(super) fn events_changed(&self, target: WatchResourceTarget, action: String) -> bool {
        self.send(move |stream_id| StreamMessage::ResourceEventsChanged {
            stream_id: stream_id.to_string(),
            target: target.clone(),
            action: action.clone(),
        })
    }
}

struct SharedWatch {
    broadcaster: StreamBroadcaster,
    handle: Option<JoinHandle<()>>,
}

enum StreamSubscription {
    Resources(Vec<String>),
    Events(String),
    Handles(Vec<JoinHandle<()>>),
    LogSources(JoinHandle<()>, UnboundedSender<LogSourceSelection>),
}

#[derive(Default)]
struct RegistryState {
    resource_watches: HashMap<String, SharedWatch>,
    event_watches: HashMap<String, SharedWatch>,
    streams: HashMap<String, StreamSubscription>,
}

#[derive(Default)]
pub struct StreamRegistry {
    next_id: AtomicU64,
    state: Mutex<RegistryState>,
}

enum WatchKind {
    Resource,
    Events,
}

/// Only the first subscriber owns the right to attach a task. A stop or
/// replacement can still win the race while the task is being spawned.
#[must_use]
pub(super) struct PendingWatch<'a> {
    registry: &'a StreamRegistry,
    kind: WatchKind,
    key: String,
    broadcaster: StreamBroadcaster,
}

impl PendingWatch<'_> {
    pub(super) fn broadcaster(&self) -> StreamBroadcaster {
        self.broadcaster.clone()
    }

    pub(super) fn attach(self, handle: JoinHandle<()>) {
        let rejected = {
            let mut state = self.registry.state.lock().expect("stream registry lock");
            let watches = match self.kind {
                WatchKind::Resource => &mut state.resource_watches,
                WatchKind::Events => &mut state.event_watches,
            };
            attach_watch_handle(watches, &self.key, &self.broadcaster, handle)
        };
        if let Some(handle) = rejected {
            handle.abort();
        }
    }
}

impl StreamRegistry {
    /// Stop every subscription when its host session ends.
    pub fn stop_all(&self) {
        let ids = self
            .state
            .lock()
            .expect("stream registry lock")
            .streams
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        for id in ids {
            self.stop(&id);
        }
    }

    pub(super) fn stream_id(&self, prefix: &str) -> String {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        format!("{prefix}-{id}")
    }

    pub(super) fn subscribe_resource(
        &self,
        stream_id: &str,
        source_key: &str,
        cluster_context: &str,
        start: &ResourceWatchStart,
        channel: Channel<StreamMessage>,
    ) -> Option<PendingWatch<'_>> {
        let key = &start.key;
        let watch_key = resource_watch_key(source_key, cluster_context, key);
        let mut state = self.state.lock().expect("stream registry lock");
        remove_watch_when(
            &mut state.resource_watches,
            &watch_key,
            |watch| watch.broadcaster.is_empty(),
            "watch_cleanup kind=resource",
        );
        let mut started = false;
        let watch = state
            .resource_watches
            .entry(watch_key.clone())
            .or_insert_with(|| {
                started = true;
                SharedWatch {
                    broadcaster: StreamBroadcaster::at(start.resource_version.clone()),
                    handle: None,
                }
            });
        watch.broadcaster.add_at(
            stream_id.to_string(),
            channel,
            start.resource_version.as_deref(),
            WatchResourceTarget {
                cluster: cluster_context.to_string(),
                kind: key.resource_kind.kind.clone(),
                namespace: key.namespace.clone(),
                name: None,
            },
        );
        let broadcaster = watch.broadcaster.clone();
        state
            .streams
            .entry(stream_id.to_string())
            .and_modify(|subscription| {
                if let StreamSubscription::Resources(keys) = subscription {
                    keys.push(watch_key.clone());
                }
            })
            .or_insert_with(|| StreamSubscription::Resources(vec![watch_key.clone()]));
        eprintln!(
            "[kubecove:backend] watch_subscribe kind=resource stream={} key={} reused={}",
            stream_id, watch_key, !started
        );
        started.then_some(PendingWatch {
            registry: self,
            kind: WatchKind::Resource,
            key: watch_key,
            broadcaster,
        })
    }

    pub(super) fn subscribe_event(
        &self,
        stream_id: &str,
        source_key: &str,
        cluster_context: &str,
        kind: &str,
        name: &str,
        namespace: Option<&str>,
        channel: Channel<StreamMessage>,
    ) -> Option<PendingWatch<'_>> {
        let watch_key = event_watch_key(source_key, cluster_context, kind, name, namespace);
        let mut state = self.state.lock().expect("stream registry lock");
        remove_watch_when(
            &mut state.event_watches,
            &watch_key,
            |watch| watch.broadcaster.is_empty(),
            "watch_cleanup kind=events",
        );
        let mut started = false;
        let watch = state
            .event_watches
            .entry(watch_key.clone())
            .or_insert_with(|| {
                started = true;
                SharedWatch {
                    broadcaster: StreamBroadcaster::new(),
                    handle: None,
                }
            });
        watch.broadcaster.add(stream_id.to_string(), channel);
        let broadcaster = watch.broadcaster.clone();
        state.streams.insert(
            stream_id.to_string(),
            StreamSubscription::Events(watch_key.clone()),
        );
        eprintln!(
            "[kubecove:backend] watch_subscribe kind=events stream={} key={} reused={}",
            stream_id, watch_key, !started
        );
        started.then_some(PendingWatch {
            registry: self,
            kind: WatchKind::Events,
            key: watch_key,
            broadcaster,
        })
    }

    pub(super) fn insert_handles(&self, stream_id: String, handles: Vec<JoinHandle<()>>) {
        self.state
            .lock()
            .expect("stream registry lock")
            .streams
            .insert(stream_id, StreamSubscription::Handles(handles));
    }

    pub(super) fn insert_log_sources(
        &self,
        stream_id: String,
        handle: JoinHandle<()>,
        selections: UnboundedSender<LogSourceSelection>,
    ) {
        self.state
            .lock()
            .expect("stream registry lock")
            .streams
            .insert(
                stream_id,
                StreamSubscription::LogSources(handle, selections),
            );
    }

    /// Whether a running aggregate stream took the selection.
    pub(super) fn select_log_sources(
        &self,
        stream_id: &str,
        selection: LogSourceSelection,
    ) -> bool {
        let state = self.state.lock().expect("stream registry lock");
        matches!(
            state.streams.get(stream_id),
            Some(StreamSubscription::LogSources(_, selections)) if selections.send(selection).is_ok()
        )
    }

    pub(super) fn stop(&self, stream_id: &str) -> bool {
        let mut state = self.state.lock().expect("stream registry lock");
        let Some(subscription) = state.streams.remove(stream_id) else {
            return false;
        };
        match subscription {
            StreamSubscription::Resources(keys) => {
                for key in keys {
                    remove_watch_when(
                        &mut state.resource_watches,
                        &key,
                        |watch| watch.broadcaster.remove(stream_id) == 0,
                        "watch_stop kind=resource",
                    );
                }
            }
            StreamSubscription::Events(key) => {
                remove_watch_when(
                    &mut state.event_watches,
                    &key,
                    |watch| watch.broadcaster.remove(stream_id) == 0,
                    "watch_stop kind=events",
                );
            }
            StreamSubscription::Handles(handles) => {
                for handle in handles {
                    handle.abort();
                }
            }
            StreamSubscription::LogSources(handle, _) => handle.abort(),
        }
        true
    }
}

/// Keeps the watch task only when it still belongs to the broadcaster that started it, and
/// otherwise hands it back so the caller can abort it after releasing the registry lock.
#[must_use]
fn attach_watch_handle(
    watches: &mut HashMap<String, SharedWatch>,
    key: &str,
    broadcaster: &StreamBroadcaster,
    handle: JoinHandle<()>,
) -> Option<JoinHandle<()>> {
    if let Some(watch) = watches.get_mut(key)
        && Arc::ptr_eq(&watch.broadcaster.subscribers, &broadcaster.subscribers)
        && watch.handle.is_none()
    {
        watch.handle = Some(handle);
        return None;
    }
    Some(handle)
}

fn remove_watch_when(
    watches: &mut HashMap<String, SharedWatch>,
    key: &str,
    should_remove: impl FnOnce(&SharedWatch) -> bool,
    log_label: &str,
) {
    if !watches.get(key).is_some_and(should_remove) {
        return;
    }
    if let Some(mut watch) = watches.remove(key) {
        if let Some(handle) = watch.handle.take() {
            handle.abort();
        }
        eprintln!("[kubecove:backend] {log_label} key={key}");
    }
}

fn resource_watch_key(source_key: &str, cluster_context: &str, key: &WatchResourceKey) -> String {
    format!(
        "{}|context={}|kind={}|api={}|plural={}|namespace={}",
        source_key,
        cluster_context,
        key.resource_kind.kind,
        key.resource_kind
            .api_version
            .as_deref()
            .unwrap_or("<typed>"),
        key.resource_kind.plural.as_deref().unwrap_or("<typed>"),
        key.namespace.as_deref().unwrap_or("<all>")
    )
}

fn event_watch_key(
    source_key: &str,
    cluster_context: &str,
    kind: &str,
    name: &str,
    namespace: Option<&str>,
) -> String {
    format!(
        "{}|context={}|kind={}|namespace={}|name={}",
        source_key,
        cluster_context,
        kind,
        namespace.unwrap_or("<cluster>"),
        name
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_subscribers_receive_current_connection_and_clear_recovered_errors() {
        let broadcaster = StreamBroadcaster::new();
        let messages = Arc::new(Mutex::new(Vec::<serde_json::Value>::new()));
        let observed = messages.clone();
        let channel = crate::test_support::stream_channel(move |message| {
            observed.lock().unwrap().push(message);
            Ok(())
        });
        broadcaster.status(StreamStatus::Connected, "watching".into());
        broadcaster.add("first".into(), channel.clone());
        assert_eq!(messages.lock().unwrap()[0]["status"], "connected");
        broadcaster.error("offline".into());
        broadcaster.status(StreamStatus::Reconnecting, "retrying".into());
        broadcaster.add("second".into(), channel.clone());
        let second: Vec<_> = messages
            .lock()
            .unwrap()
            .iter()
            .filter(|m| m["streamId"] == "second")
            .cloned()
            .collect();
        assert_eq!(second.len(), 2);
        assert_eq!(second[0]["message"], "offline");
        assert_eq!(second[1]["status"], "reconnecting");
        broadcaster.status(StreamStatus::Connected, "recovered".into());
        broadcaster.add("third".into(), channel);
        let third: Vec<_> = messages
            .lock()
            .unwrap()
            .iter()
            .filter(|m| m["streamId"] == "third")
            .cloned()
            .collect();
        assert_eq!(third.len(), 1);
        assert_eq!(third[0]["status"], "connected");
    }

    fn pending_task() -> (JoinHandle<()>, tokio::sync::oneshot::Receiver<()>) {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let handle = crate::runtime::spawn(async move {
            let _sender = sender;
            std::future::pending::<()>().await;
        });
        (handle, receiver)
    }

    #[tokio::test]
    async fn aborted_or_replaced_watch_cannot_detach_or_overwrite_a_task() {
        for resource in [true, false] {
            let registry = StreamRegistry::default();
            let old = StreamBroadcaster::new();
            let current = StreamBroadcaster::new();
            let set_handle = |broadcaster: &StreamBroadcaster, handle| {
                PendingWatch {
                    registry: &registry,
                    kind: if resource {
                        WatchKind::Resource
                    } else {
                        WatchKind::Events
                    },
                    key: "key".into(),
                    broadcaster: broadcaster.clone(),
                }
                .attach(handle);
            };
            let (handle, stopped) = pending_task();
            set_handle(&old, handle);
            assert!(
                stopped.await.is_err(),
                "unregistered task must be cancelled"
            );

            {
                let mut state = registry.state.lock().unwrap();
                let watches = if resource {
                    &mut state.resource_watches
                } else {
                    &mut state.event_watches
                };
                watches.insert(
                    "key".into(),
                    SharedWatch {
                        broadcaster: current.clone(),
                        handle: None,
                    },
                );
            }
            let (handle, retained) = pending_task();
            let retained_id = handle.inner().id();
            set_handle(&current, handle);
            for broadcaster in [&old, &current] {
                let (handle, stopped) = pending_task();
                set_handle(broadcaster, handle);
                assert!(
                    stopped.await.is_err(),
                    "stale and duplicate tasks must be cancelled"
                );
            }
            {
                let mut state = registry.state.lock().unwrap();
                let watches = if resource {
                    &mut state.resource_watches
                } else {
                    &mut state.event_watches
                };
                let watch = watches.remove("key").unwrap();
                let handle = watch.handle.unwrap();
                assert_eq!(handle.inner().id(), retained_id);
                handle.abort();
            }
            assert!(retained.await.is_err());
        }
    }

    fn pod_key(namespace: Option<&str>) -> WatchResourceKey {
        WatchResourceKey {
            resource_kind: crate::models::WatchResourceKind {
                kind: "Pod".to_string(),
                group: None,
                version: None,
                api_version: None,
                plural: None,
                namespaced: None,
            },
            namespace: namespace.map(ToString::to_string),
        }
    }

    #[test]
    fn namespaced_watch_key_stays_distinct_from_all_namespace_key() {
        let all = resource_watch_key("kubeconfigEnv=KUBECONFIG", "kind-dev", &pod_key(None));
        let default = resource_watch_key(
            "kubeconfigEnv=KUBECONFIG",
            "kind-dev",
            &pod_key(Some("default")),
        );

        assert_ne!(all, default);
    }

    #[test]
    fn watch_key_includes_kubeconfig_source_without_path() {
        let key = resource_watch_key("kubeconfigEnv=KUBECOVE_CONFIG", "kind-dev", &pod_key(None));

        assert!(key.starts_with("kubeconfigEnv=KUBECOVE_CONFIG|context=kind-dev"));
        assert!(!key.contains('/'));
    }
}
