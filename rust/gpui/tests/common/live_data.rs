//! Scripted messages and reads shared with tauri-dev-mock-live.ts.
use super::*;
use kubecove_gpui::backend::{ListVersions, WatchTarget, discovered_key, watch_signature};
use kubecove_lib::models::{StreamMessage, StreamStatus, WatchResourceTarget};
use tokio::sync::mpsc;

#[derive(Default)]
pub struct LiveData {
    ready: Mutex<Vec<ReadyRead>>,
    returned: Mutex<Vec<Vec<ResourceSummary>>>,
    notifications: Mutex<Option<Vec<ReadyNotifications>>>,
    pub(super) state: std::sync::Arc<Mutex<ScriptState>>,
}
struct ReadyRead {
    scope: Scope,
    key: serde_json::Value,
    rows: Vec<ResourceSummary>,
}

struct ReadyNotifications {
    sender: mpsc::UnboundedSender<StreamMessage>,
    messages: Vec<StreamMessage>,
}

#[derive(Default)]
pub(super) struct ScriptState {
    failed: bool,
    burst: bool,
    /// Limits burst notifications to this context's watches; `None` sends to every context.
    burst_context: Option<String>,
    changed: bool,
    /// A scripted rollout gives payments-api the "Rolling out" lifecycle, which shows activity.
    rolling: bool,
    deleted: bool,
    /// The "delete-mock-dev" script deletes payments-api from mock-dev only;
    /// other contexts keep theirs.
    deleted_in_mock_dev: bool,
    /// The "add" script lists a copy of payments-api named `ADDED`.
    added: bool,
    /// The "ownership" script moves checkout-worker to a Flux owner.
    /// "annotation-ownership" leaves it only an Argo CD name annotation, with
    /// no backend owner. Its ownerRef-only Pod follows either.
    reowned: Option<Reowned>,
    events: Option<EventSet>,
    events_list_failed: bool,
    event_watch_start: EventWatchStart,
    /// Scripted changes so far. The mock list version is one higher.
    revision: u64,
    /// The list version that first shows the scripted change.
    changed_at: Option<u64>,
    /// The kind and start version of each resource watch, in opening order.
    starts: Vec<(String, Option<String>)>,
    pub(super) watches: Vec<FixtureWatch>,
}

pub(super) struct FixtureWatch {
    pub(super) target: WatchTarget,
    pub(super) sender: mpsc::UnboundedSender<StreamMessage>,
    opening: bool,
}
/// The Deployment the "ownership" scripts move to another GitOps owner.
const REOWNED: &str = "checkout-worker";
/// The Argo CD Application "annotation-ownership" names in `REOWNED`'s annotation.
const ANNOTATION_APP: &str = "checkout-legacy";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Reowned {
    Flux,
    Annotation,
}
/// The copy of payments-api the "add" script creates. Its name sorts between
/// the payments Deployments.
const ADDED: &str = "orders-api";

/// The Deployment the update, rollout and delete scripts change.
fn scripted_target(row: &ResourceSummary) -> bool {
    row.kind == "Deployment"
        && row.namespace.as_deref() == Some("payments")
        && row.name == "payments-api"
}
#[derive(Clone, Copy)]
enum EventSet {
    Live,
    Overflow,
    Empty,
}

#[derive(Clone, Copy, Default)]
enum EventWatchStart {
    #[default]
    Ready,
    Opening,
    Refused,
}
impl Fixture {
    /// Fixture construction precedes timed notification delivery. NativeBackend
    /// prepares these records on its Tokio runtime, outside the UI thread.
    #[allow(dead_code)] // Only the frame harness stages backend-side fixture work.
    pub fn prepare_live_burst(&self, index: usize) {
        // Ready reads have already run their producer work. Release the returned
        // buffers in that same unmeasured fixture-preparation phase.
        self.live.returned.lock().unwrap().clear();
        let keys = {
            let mut state = self.live.state.lock().unwrap();
            state.burst = index.is_multiple_of(2);
            state.watches.retain(|watch| !watch.sender.is_closed());
            state
                .watches
                .iter()
                .filter_map(|FixtureWatch { target, sender, .. }| match target {
                    WatchTarget::Resource { scope, key, .. }
                        if self
                            .resources
                            .iter()
                            .any(|row| row.kind == key.resource_kind.kind) =>
                    {
                        Some((scope.clone(), key.clone(), sender.clone()))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let mut ready = Vec::new();
        let mut notifications = Vec::new();
        for (scope, key, sender) in keys {
            let messages = self
                .resources
                .iter()
                .filter(|row| row.kind == key.resource_kind.kind)
                .map(|row| StreamMessage::ResourceChanged {
                    stream_id: "fixture".into(),
                    target: WatchResourceTarget {
                        cluster: scope.context.clone(),
                        kind: row.kind.clone(),
                        namespace: row.namespace.clone(),
                        name: Some(row.name.clone()),
                    },
                    action: "applied".into(),
                })
                .collect();
            notifications.push(ReadyNotifications { sender, messages });
            ready.push(ReadyRead {
                rows: self.kind_rows(&scope, &key),
                scope,
                key: serde_json::to_value(key).unwrap(),
            });
        }
        assert_eq!(
            notifications
                .iter()
                .map(|batch| batch.messages.len())
                .sum::<usize>(),
            self.resources.len()
        );
        let mut previous = self.live.notifications.lock().unwrap();
        assert!(
            previous.is_none(),
            "previous burst left undelivered notifications"
        );
        *previous = Some(notifications);
        let mut current = self.live.ready.lock().unwrap();
        assert!(
            current.is_empty(),
            "previous burst left unconsumed kind reads"
        );
        *current = ready;
    }

    /// `kind_resources`: a burst's prepared read, or the kind's rows now.
    pub(super) fn kind_read(
        &self,
        scope: Scope,
        key: kubecove_lib::models::WatchResourceKey,
        mut recycled: Vec<ResourceSummary>,
    ) -> Read<kubecove_gpui::backend::KindRows> {
        if key.resource_kind.kind == "NetworkPolicy"
            && key.namespace.as_deref() == Some("payments")
            && *self.shell_read_phase.lock().unwrap() == "payments-networkpolicies-forbidden"
        {
            return Box::pin(async {
                Err(AppError::new(
                    "networkpolicies.networking.k8s.io is forbidden",
                    AppErrorKind::Forbidden,
                ))
            });
        }
        if scope.context == "docker-desktop" && key.resource_kind.plural.is_some() {
            return Box::pin(async {
                Err(AppError::new("404 page not found", AppErrorKind::NotFound))
            });
        }
        let _span = kubecove_gpui::frame_profile::scope("fixture", "kind_read");
        let resource_version = Some(self.list_version());
        if self.live_failed() {
            return Box::pin(async move {
                drop(recycled);
                Err(AppError::new(
                    "Scripted reload failure",
                    AppErrorKind::Cluster,
                ))
            });
        }
        let rows = if let Some(rows) = self.ready_kind_read(&scope, &key) {
            self.defer_kind_buffer(recycled);
            rows
        } else {
            let rows = self.kind_rows(&scope, &key);
            recycled.clear();
            recycled.extend(rows);
            recycled
        };
        Box::pin(async move {
            Ok(kubecove_gpui::backend::KindRows {
                rows,
                resource_version,
            })
        })
    }

    /// `named_kind_resources`. A prepared burst names every row of its ready
    /// read, so that read is the named read, filtered outside the measured
    /// frame as NativeBackend filters named reads on its runtime.
    pub(super) fn named_kind_read(
        &self,
        scope: Scope,
        key: kubecove_lib::models::WatchResourceKey,
        names: kubecove_gpui::backend::WatchNames,
        recycled: Vec<ResourceSummary>,
    ) -> Read<kubecove_gpui::backend::KindRows> {
        let wanted = serde_json::to_value(&key).unwrap();
        let prepared = (self.live.ready.lock().unwrap().iter())
            .any(|read| read.scope == scope && read.key == wanted);
        let read = self.kind_read(scope, key, recycled);
        if prepared {
            return read;
        }
        kubecove_gpui::backend::named_rows(read, names)
    }

    pub(super) fn defer_kind_buffer(&self, rows: Vec<ResourceSummary>) {
        if !rows.is_empty() {
            self.live.returned.lock().unwrap().push(rows);
        }
    }

    pub(super) fn ready_kind_read(
        &self,
        scope: &Scope,
        key: &kubecove_lib::models::WatchResourceKey,
    ) -> Option<Vec<ResourceSummary>> {
        let key = serde_json::to_value(key).unwrap();
        let mut ready = self.live.ready.lock().unwrap();
        let index = ready
            .iter()
            .position(|read| read.scope == *scope && read.key == key)?;
        Some(ready.swap_remove(index).rows)
    }

    pub(super) fn kind_rows(
        &self,
        scope: &Scope,
        key: &kubecove_lib::models::WatchResourceKey,
    ) -> Vec<ResourceSummary> {
        // Each context has the exact rows exported by the browser mocks, so a
        // read from the wrong context returns that context's rows.
        let rows = self
            .context_resources
            .iter()
            .filter(|row| row.cluster == scope.context)
            .filter(|row| row.kind == key.resource_kind.kind)
            .filter(|row| {
                key.resource_kind
                    .api_version
                    .as_ref()
                    .is_none_or(|api| row.api_version.as_ref() == Some(api))
            })
            .filter(|row| {
                key.namespace
                    .as_ref()
                    .is_none_or(|ns| row.namespace.as_ref() == Some(ns))
            })
            .cloned()
            .collect();
        self.live_rows(rows)
    }

    pub(super) fn live_failed(&self) -> bool {
        self.live.state.lock().unwrap().failed
    }

    /// The mock list version, shared with tauri-dev-mock-live.ts. A scripted
    /// change raises it, as a cluster write does.
    pub(super) fn list_version(&self) -> String {
        (self.live.state.lock().unwrap().revision + 1).to_string()
    }

    /// The current list version under the watch signature of every kind a
    /// view can watch in `namespace`.
    pub(super) fn list_versions(&self, namespace: Option<&str>) -> ListVersions {
        let version = self.list_version();
        let mut versions = ListVersions::new();
        for row in &self.resources {
            let discovered = self.kinds.iter().find(|kind| {
                kind.kind == row.kind && row.api_version.as_ref() == Some(&kind.api_version)
            });
            let key = match discovered {
                Some(kind) => discovered_key(kind, namespace.map(str::to_owned)),
                None => {
                    let namespaced = !CLUSTER_KINDS.contains(&row.kind.as_str());
                    kubecove_lib::models::WatchResourceKey {
                        resource_kind: kubecove_lib::models::WatchResourceKind {
                            kind: row.kind.clone(),
                            group: None,
                            version: None,
                            api_version: None,
                            plural: None,
                            namespaced: Some(namespaced),
                        },
                        namespace: namespace.filter(|_| namespaced).map(str::to_owned),
                    }
                }
            };
            versions.insert(watch_signature(&key), version.clone());
        }
        versions
    }

    /// Asserts the version the newest `kind` watch started at.
    #[allow(dead_code)] // Only the parity driver checks watch starts.
    pub fn expect_watch_start(&self, kind: &str, resource_version: Option<&str>) {
        let state = self.live.state.lock().unwrap();
        let start = state
            .starts
            .iter()
            .rev()
            .find(|(started, _)| started == kind)
            .unwrap_or_else(|| panic!("no {kind} watch started"));
        assert_eq!(
            start.1.as_deref(),
            resource_version,
            "{kind} watch start version"
        );
    }
    /// The "burst" script, notified only on `context`'s resource watches.
    #[allow(dead_code)] // Only the watch-burst measurement bursts one context.
    pub fn replay_burst_in(&self, context: &str) {
        self.live.state.lock().unwrap().burst_context = Some(context.to_owned());
        self.replay_live("burst");
    }

    pub fn replay_live(&self, script: &str) {
        if matches!(
            script,
            "update"
                | "rollout"
                | "delete"
                | "delete-mock-dev"
                | "add"
                | "ownership"
                | "annotation-ownership"
                | "missed-delete"
        ) {
            self.timing.invalidate("mock-dev");
        }
        let _span = kubecove_gpui::frame_profile::scope("fixture", "send");
        let mut state = self.live.state.lock().unwrap();
        match script {
            "burst" | "burst-reset" => state.burst = script == "burst",
            "failed" => state.failed = true,
            "connected" => state.failed = false,
            // Deletes payments-api without a notification, as an event a lost watch never delivered.
            "missed-delete" => {
                state.deleted = true;
                state.revision += 1;
                state.changed_at = Some(state.revision + 1);
                return;
            }
            "update"
            | "rollout"
            | "delete"
            | "delete-mock-dev"
            | "add"
            | "ownership"
            | "annotation-ownership" => {
                state.changed |= script == "update";
                state.rolling |= script == "rollout";
                state.deleted |= script == "delete";
                state.deleted_in_mock_dev |= script == "delete-mock-dev";
                state.added |= script == "add";
                match script {
                    "ownership" => state.reowned = Some(Reowned::Flux),
                    "annotation-ownership" => state.reowned = Some(Reowned::Annotation),
                    _ => {}
                }
                state.revision += 1;
                state.changed_at = Some(state.revision + 1);
            }
            "events" | "events-overflow" => {
                state.events = Some(if script == "events" {
                    EventSet::Live
                } else {
                    EventSet::Overflow
                });
                state.events_list_failed = false;
            }
            "events-list-failed" | "events-list-recovered" => {
                state.events_list_failed = script == "events-list-failed";
                if !state.events_list_failed {
                    state.events = Some(EventSet::Empty);
                }
            }
            "events-watch-opening" => state.event_watch_start = EventWatchStart::Opening,
            "events-watch-refused" => state.event_watch_start = EventWatchStart::Refused,
            "events-watch-ready" => state.event_watch_start = EventWatchStart::Ready,
            _ => {}
        }
        if let Some(notifications) = self.live.notifications.lock().unwrap().take() {
            assert!(matches!(script, "burst" | "burst-reset"));
            drop(state);
            for batch in notifications {
                for message in batch.messages {
                    batch.sender.send(message).unwrap();
                }
            }
            return;
        }
        state.watches.retain(|watch| !watch.sender.is_closed());
        let state = &mut *state;
        let burst_context = state.burst_context.as_ref();
        for FixtureWatch {
            target: watch,
            sender,
            opening,
        } in &mut state.watches
        {
            if matches!(watch, WatchTarget::Events(_)) {
                match script {
                    "connected" => *opening = false,
                    "reconnecting"
                    | "forbidden"
                    | "failed"
                    | "events-failed"
                    | "events-watch-stopped" => *opening = true,
                    _ => {}
                }
            }
            if matches!(script, "burst" | "burst-reset") {
                if let WatchTarget::Resource { scope, key, .. } = watch
                    && burst_context.is_none_or(|only| *only == scope.context)
                {
                    for row in self
                        .resources
                        .iter()
                        .filter(|row| row.kind == key.resource_kind.kind)
                    {
                        let _ = sender.send(StreamMessage::ResourceChanged {
                            stream_id: "fixture".into(),
                            target: WatchResourceTarget {
                                cluster: scope.context.clone(),
                                kind: row.kind.clone(),
                                namespace: row.namespace.clone(),
                                name: Some(row.name.clone()),
                            },
                            action: "applied".into(),
                        });
                    }
                }
                continue;
            }
            let target = WatchResourceTarget {
                cluster: "mock-dev".into(),
                kind: "Deployment".into(),
                namespace: Some("payments".into()),
                name: Some(
                    match script {
                        "ownership" | "annotation-ownership" => REOWNED,
                        "add" => ADDED,
                        _ => "payments-api",
                    }
                    .into(),
                ),
            };
            let message = match script {
                "events-watch-stopped" if matches!(watch, WatchTarget::Events(_)) => {
                    StreamMessage::Stopped {
                        stream_id: "fixture".into(),
                    }
                }
                "events-failed" if matches!(watch, WatchTarget::Events(_)) => {
                    StreamMessage::Error {
                        stream_id: "fixture".into(),
                        message: "Scripted Events watch failure".into(),
                    }
                }
                "connected" | "reconnecting" | "forbidden" => StreamMessage::Status {
                    stream_id: "fixture".into(),
                    status: if script == "forbidden" {
                        StreamStatus::Forbidden
                    } else if script == "connected" {
                        StreamStatus::Connected
                    } else {
                        StreamStatus::Reconnecting
                    },
                    message: script.into(),
                },
                "events" | "events-overflow"
                    if !*opening
                        && matches!(watch, WatchTarget::Events(r) if r.kind == "Deployment" && r.name == "payments-api") =>
                {
                    StreamMessage::ResourceEventsChanged {
                        stream_id: "fixture".into(),
                        target,
                        action: "applied".into(),
                    }
                }
                "delete-mock-dev" if matches!(watch, WatchTarget::Resource { scope, key, .. } if scope.context == "mock-dev" && key.resource_kind.kind == "Deployment") => {
                    StreamMessage::ResourceChanged {
                        stream_id: "fixture".into(),
                        target,
                        action: "deleted".into(),
                    }
                }
                "update"
                | "rollout"
                | "delete"
                | "add"
                | "ownership"
                | "annotation-ownership"
                | "failed"
                    if matches!(watch, WatchTarget::Resource { key, .. } if key.resource_kind.kind == "Deployment") =>
                {
                    StreamMessage::ResourceChanged {
                        stream_id: "fixture".into(),
                        target,
                        action: script.into(),
                    }
                }
                _ => continue,
            };
            let _ = sender.send(message);
            if script == "events-failed" {
                let _ = sender.send(StreamMessage::Status {
                    stream_id: "fixture".into(),
                    status: StreamStatus::Reconnecting,
                    message: "Retrying Events watch".into(),
                });
            }
            if script == "failed" {
                let _ = sender.send(StreamMessage::Status {
                    stream_id: "fixture".into(),
                    status: StreamStatus::Reconnecting,
                    message: "Scripted connection loss".into(),
                });
            }
        }
    }
    pub(super) fn live_watch(&self, target: WatchTarget) -> Read<LogStream> {
        let context = match &target {
            WatchTarget::Resource { scope, .. } => scope.context.clone(),
            WatchTarget::Events(resource) => resource.cluster.clone(),
        };
        if context == "docker-desktop"
            && matches!(&target, WatchTarget::Resource { key, .. } if key.resource_kind.plural.is_some())
        {
            return Box::pin(async {
                Err(AppError::new("404 page not found", AppErrorKind::NotFound))
            });
        }
        let opening = self.timing.read("start_resource_watch", &context, "", ());
        let live = self.live.state.clone();
        // A failed context is unreachable, so its watch keeps reconnecting.
        let unavailable =
            self.failed_workspace_context.lock().unwrap().as_deref() == Some(context.as_str());
        Box::pin(async move {
            opening.await?;
            let (sender, receiver) = mpsc::unbounded_channel();
            if unavailable {
                sender
                    .send(StreamMessage::Status {
                        stream_id: "fixture".into(),
                        status: StreamStatus::Reconnecting,
                        message: "Context unavailable".into(),
                    })
                    .unwrap();
                return Ok(LogStream::new(receiver, sender));
            }
            let mut state = live.lock().unwrap();
            let start_status = if matches!(target, WatchTarget::Events(_)) {
                state.event_watch_start
            } else {
                EventWatchStart::Ready
            };
            match start_status {
                EventWatchStart::Refused => {
                    return Err(AppError::new(
                        "Scripted Events watch start refused",
                        AppErrorKind::Network,
                    ));
                }
                EventWatchStart::Opening => {}
                EventWatchStart::Ready => sender
                    .send(StreamMessage::Status {
                        stream_id: "fixture".into(),
                        status: StreamStatus::Connected,
                        message: "Live updates connected".into(),
                    })
                    .unwrap(),
            }
            let start = match &target {
                WatchTarget::Resource {
                    key,
                    resource_version,
                    ..
                } => Some((key.resource_kind.kind.clone(), resource_version.clone())),
                WatchTarget::Events(_) => None,
            };
            // streams/watch.rs starts at the given list version, or at "0",
            // which replays every object. Either way it delivers a change made
            // after that version.
            let replays = |version: &Option<String>| {
                state.changed_at.is_some_and(|changed| {
                    version
                        .as_deref()
                        .and_then(|version| version.parse::<u64>().ok())
                        .is_none_or(|version| version < changed)
                })
            };
            if let Some((kind, version)) = &start
                && kind == "Deployment"
                && replays(version)
            {
                let deleted = state.deleted || (state.deleted_in_mock_dev && context == "mock-dev");
                let changed = [
                    (state.changed || state.rolling || deleted)
                        .then_some(("payments-api", if deleted { "deleted" } else { "applied" })),
                    state.added.then_some((ADDED, "applied")),
                    state.reowned.map(|_| (REOWNED, "applied")),
                ];
                for (name, action) in changed.into_iter().flatten() {
                    let _ = sender.send(StreamMessage::ResourceChanged {
                        stream_id: "fixture".into(),
                        target: WatchResourceTarget {
                            cluster: context.clone(),
                            kind: "Deployment".into(),
                            namespace: Some("payments".into()),
                            name: Some(name.into()),
                        },
                        action: action.into(),
                    });
                }
            }
            state.starts.extend(start);
            state.watches.push(FixtureWatch {
                target,
                sender: sender.clone(),
                opening: matches!(start_status, EventWatchStart::Opening),
            });
            Ok(LogStream::new(receiver, sender))
        })
    }
    pub(super) fn live_rows(&self, rows: Vec<ResourceSummary>) -> Vec<ResourceSummary> {
        let state = self.live.state.lock().unwrap();
        let added = state
            .added
            .then(|| rows.iter().find(|row| scripted_target(row)).cloned())
            .flatten()
            .map(|row| ResourceSummary {
                name: ADDED.into(),
                ..row
            });
        rows.into_iter()
            .filter_map(|mut row| {
                if state.burst {
                    row.health_assessment.state =
                        kubecove_lib::models::HealthAssessmentState::Degraded;
                }
                if let Some(reowned) = state.reowned
                    && row.kind == "Deployment"
                    && row.namespace.as_deref() == Some("payments")
                    && row.name == REOWNED
                {
                    match reowned {
                        Reowned::Flux => {
                            row.git_ops_owner = Some(kubecove_lib::models::GitOpsOwnerSummary {
                                provider: "flux".into(),
                                kind: "Kustomization".into(),
                                name: "platform".into(),
                                namespace: Some("flux-system".into()),
                                confidence: "inventory".into(),
                                provenance: "flux-kustomization-inventory".into(),
                                partial: false,
                            });
                        }
                        Reowned::Annotation => {
                            row.git_ops_owner = None;
                            row.argo_app = Some(ANNOTATION_APP.into());
                        }
                    }
                }
                if scripted_target(&row) {
                    if state.deleted || (state.deleted_in_mock_dev && row.cluster == "mock-dev") {
                        return None;
                    }
                    if state.rolling {
                        row.status = Some("Rolling out".into());
                    } else if state.changed {
                        row.status = Some("Progressing".into());
                        row.health_assessment.state =
                            kubecove_lib::models::HealthAssessmentState::Degraded;
                    }
                }
                Some(row)
            })
            .chain(added)
            .collect()
    }
    pub(super) fn scripted_events(
        &self,
        resource: &ResourceSummary,
    ) -> Option<Result<Vec<ResourceEventSummary>, AppError>> {
        if resource.kind != "Deployment" || resource.name != "payments-api" {
            return None;
        }
        let state = self.live.state.lock().unwrap();
        if state.events_list_failed {
            return Some(Err(AppError::new(
                "Scripted Events list failure (bearer example-credential)",
                AppErrorKind::Network,
            )));
        }
        match state.events {
            Some(EventSet::Live) => Some(Ok(self.live_events.clone())),
            Some(EventSet::Overflow) => Some(Ok(self.overflow_events.clone())),
            Some(EventSet::Empty) => Some(Ok(Vec::new())),
            None => None,
        }
    }
}
