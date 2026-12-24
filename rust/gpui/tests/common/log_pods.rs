//! A StatefulSet log stream the "logs-pods" script drives, with the fixture and behavior of
//! `src/lib/tauri-dev-mock-log-pods.ts`.

use super::{Fixture, detail_tabs::ready};
use kubecove_gpui::backend::{LogStream, Read};
use kubecove_lib::models::{
    LogLineSource, LogPodSelection, LogSourceSelection, LogSourceState, LogSourceStatus,
    StreamMessage, StreamStatus,
};
use serde::Deserialize;
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
};
use tokio::sync::mpsc::UnboundedSender;

#[derive(Clone, Deserialize)]
struct Source {
    #[serde(flatten)]
    state: LogSourceState,
    lines: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reconnect {
    gap: bool,
    gap_at: String,
    restart: i32,
    clock_offset: i64,
}

#[derive(Deserialize)]
struct Data {
    limit: usize,
    sources: Vec<Source>,
    replacement: Source,
    sidecar: Source,
    rollout: Vec<Source>,
    reconnect: Reconnect,
    reconnected: String,
    steady: String,
    crowded: Source,
    flood: usize,
}

static DATA: LazyLock<Data> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../../src/lib/log-pods-workspace.json"))
        .expect("the Pod log fixture parses")
});

struct PodStream {
    sources: Vec<Source>,
    selection: LogSourceSelection,
    sender: UnboundedSender<StreamMessage>,
}

#[derive(Default)]
pub(super) struct LogPods {
    streams: Mutex<HashMap<String, PodStream>>,
    started: Mutex<usize>,
}

impl PodStream {
    fn reads(&self, state: &LogSourceState) -> bool {
        !self
            .selection
            .excluded_containers
            .contains(&state.container)
            && self.includes_pod(state)
    }

    fn includes_pod(&self, state: &LogSourceState) -> bool {
        let uid = state.pod_uid.as_ref().expect("fixture Pods have a UID");
        match &self.selection.pods {
            LogPodSelection::Follow { excluded } => !excluded.contains(uid),
            LogPodSelection::Pinned { uids } => uids.contains(uid),
        }
    }

    fn send(&self, message: StreamMessage) {
        // A closed view no longer reads its messages.
        let _ = self.sender.send(message);
    }

    fn report(&self, id: &str) {
        let pinned = matches!(self.selection.pods, LogPodSelection::Pinned { .. });
        let sources = self.sources.iter().map(|source| {
            let mut state = source.state.clone();
            if state.status != LogSourceStatus::Left && !self.reads(&state) {
                state.message = None;
                state.status = if pinned && !self.includes_pod(&state) {
                    LogSourceStatus::NotFollowed
                } else {
                    LogSourceStatus::Excluded
                };
            }
            state
        });
        self.send(StreamMessage::LogSources {
            stream_id: id.to_owned(),
            sources: sources.collect(),
            unlisted: 0,
            limit: DATA.limit,
            unverified: None,
        });
    }

    fn lines(&self, id: &str, source: &Source, lines: Vec<String>) {
        let state = &source.state;
        if lines.is_empty() || state.status != LogSourceStatus::Streaming || !self.reads(state) {
            return;
        }
        self.send(StreamMessage::LogLines {
            stream_id: id.to_owned(),
            lines,
            source: Some(LogLineSource {
                pod_name: state.pod_name.clone(),
                pod_uid: state.pod_uid.clone(),
                container: Some(state.container.clone()),
                restart: state.restart,
            }),
        });
    }
}

impl LogPods {
    pub(super) fn start(&self, selection: Option<LogSourceSelection>) -> LogStream {
        let id = {
            let mut started = self.started.lock().unwrap();
            *started += 1;
            format!("log-pods-{started}")
        };
        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
        let stream = PodStream {
            sources: DATA.sources.clone(),
            selection: selection.unwrap_or_default(),
            sender,
        };
        stream.send(StreamMessage::Started {
            stream_id: id.clone(),
            label: "logs".into(),
        });
        stream.send(StreamMessage::Status {
            stream_id: id.clone(),
            status: StreamStatus::Connected,
            message: "Streaming 4 pod containers".into(),
        });
        stream.report(&id);
        for source in &stream.sources {
            stream.lines(&id, source, source.lines.clone());
        }
        self.streams.lock().unwrap().insert(id, stream);
        LogStream::new(receiver, ())
    }

    pub(super) fn select(&self, id: &str, selection: LogSourceSelection) -> bool {
        let mut streams = self.streams.lock().unwrap();
        let Some(stream) = streams
            .get_mut(id)
            .filter(|stream| !stream.sender.is_closed())
        else {
            return false;
        };
        let before: Vec<_> = stream
            .sources
            .iter()
            .map(|source| stream.reads(&source.state))
            .collect();
        stream.selection = selection;
        stream.report(id);
        // A source that comes back replays its tail. The others keep their stream.
        for (source, read) in stream.sources.iter().zip(before) {
            if !read {
                stream.lines(id, source, source.lines.clone());
            }
        }
        true
    }
}

// Only the parity harness drives the stream.
#[allow(dead_code)]
impl Fixture {
    pub fn log_pods_event(&self, event: &str) {
        let mut streams = self.log_pods.streams.lock().unwrap();
        streams.retain(|_, stream| !stream.sender.is_closed());
        assert!(!streams.is_empty(), "no controlled Pod log stream");
        for (id, stream) in streams.iter_mut() {
            let mut copies = 1;
            match event {
                "roll" => {
                    let old = DATA.sources[0].state.pod_uid.clone();
                    for source in &mut stream.sources {
                        if source.state.pod_uid == old {
                            source.state.status = LogSourceStatus::Left;
                            source.state.message = None;
                        }
                    }
                    stream.sources.push(DATA.replacement.clone());
                    stream.report(id);
                    stream.lines(id, &DATA.replacement, DATA.replacement.lines.clone());
                }
                "rollout" => {
                    for source in &mut stream.sources {
                        let name = &source.state.pod_name;
                        if DATA.rollout.iter().any(|new| new.state.pod_name == *name) {
                            source.state.status = LogSourceStatus::Left;
                            source.state.message = None;
                        }
                    }
                    stream.sources.extend(DATA.rollout.iter().cloned());
                    stream.report(id);
                    for source in &DATA.rollout {
                        stream.lines(id, source, source.lines.clone());
                    }
                    continue;
                }
                "reconnect" => {
                    let source = stream.sources.last_mut().expect("the fixture has sources");
                    source.state.gap = DATA.reconnect.gap;
                    source.state.gap_at = Some(DATA.reconnect.gap_at.clone());
                    source.state.restart = Some(DATA.reconnect.restart);
                    source.state.clock_offset = Some(DATA.reconnect.clock_offset);
                    let source = source.clone();
                    stream.report(id);
                    stream.lines(id, &source, vec![DATA.reconnected.clone()]);
                    continue;
                }
                "sidecar" => {
                    stream.sources.push(DATA.sidecar.clone());
                    stream.report(id);
                    stream.lines(id, &DATA.sidecar, DATA.sidecar.lines.clone());
                    continue;
                }
                "crowd" => {
                    stream.sources.push(DATA.crowded.clone());
                    stream.report(id);
                    continue;
                }
                "flood" => copies = DATA.flood,
                other => panic!("unknown Pod log event {other}"),
            }
            let steady = stream
                .sources
                .iter()
                .find(|source| source.state.pod_name == "ledger-1")
                .expect("the fixture keeps its steady Pod");
            stream.lines(id, steady, vec![DATA.steady.clone(); copies]);
        }
    }

    pub fn open_log_pod_streams(&self) -> usize {
        let streams = self.log_pods.streams.lock().unwrap();
        streams
            .values()
            .filter(|stream| !stream.sender.is_closed())
            .count()
    }
}

impl Fixture {
    pub(super) fn select_log_pods(&self, id: &str, selection: LogSourceSelection) -> Read<bool> {
        ready(Ok(self.log_pods.select(id, selection)))
    }
}
