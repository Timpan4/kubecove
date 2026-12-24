//! The state of every source of an aggregate stream, reported to the client so
//! a denied, waiting, cut off or departed source is named.
use super::{LogSourceKey, MAX_AGGREGATED_LOG_SOURCES};
use crate::models::{LogSourceState, LogSourceStatus, StreamMessage};
use chrono::{SecondsFormat, Utc};
use std::{
    collections::{BTreeMap, VecDeque},
    time::Duration,
};
use tokio::time::Instant;

/// Bounds one report. A client is told how many sources it does not list.
const MAX_LISTED_SOURCES: usize = 200;
/// Departed sources kept in the report.
const MAX_LEFT_SOURCES: usize = 50;
/// Sources change in bursts, such as when they all connect.
const REPORT_DELAY: Duration = Duration::from_millis(100);

#[derive(Default)]
pub(super) struct SourceBoard {
    states: BTreeMap<LogSourceKey, LogSourceState>,
    left: VecDeque<LogSourceState>,
    /// Departed sources dropped from `left`.
    forgotten: usize,
    listed: bool,
    due: Option<Instant>,
}

/// Whether the source is known but not read.
fn skipped(status: LogSourceStatus) -> bool {
    matches!(
        status,
        LogSourceStatus::Excluded
            | LogSourceStatus::NotFollowed
            | LogSourceStatus::OverLimit
            | LogSourceStatus::Unverified
    )
}

fn timestamp() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

impl SourceBoard {
    /// Whether the Pods were listed once, so a new one joined.
    pub(super) fn listed(&self) -> bool {
        self.listed
    }

    pub(super) fn due(&self) -> Option<Instant> {
        self.due
    }

    pub(super) fn changed(&mut self) {
        self.due
            .get_or_insert_with(|| Instant::now() + REPORT_DELAY);
    }

    pub(super) fn sync(
        &mut self,
        active: &[LogSourceKey],
        left_out: &[(LogSourceKey, LogSourceStatus)],
    ) {
        let mut previous = std::mem::take(&mut self.states);
        let mut changed = !self.listed;
        let sources = active
            .iter()
            .map(|key| (key, None))
            .chain(left_out.iter().map(|(key, status)| (key, Some(*status))));
        for (key, status) in sources {
            let joined = self.listed;
            let mut state = previous.remove(key).unwrap_or_else(|| {
                changed = true;
                LogSourceState {
                    pod_name: key.pod_name.clone(),
                    pod_uid: key.uid(),
                    container: key.container.clone(),
                    status: LogSourceStatus::Connecting,
                    message: None,
                    joined,
                    joined_at: joined.then(timestamp),
                    gap: false,
                    gap_at: None,
                    restart: None,
                    clock_offset: None,
                }
            });
            let next = status.unwrap_or(if skipped(state.status) {
                LogSourceStatus::Connecting
            } else {
                state.status
            });
            if state.status != next {
                changed = true;
                state.status = next;
                state.message = None;
                state.gap = false;
                state.gap_at = None;
                state.clock_offset = None;
            }
            self.states.insert(key.clone(), state);
        }
        for mut state in previous.into_values() {
            changed = true;
            if skipped(state.status) {
                continue;
            }
            state.status = LogSourceStatus::Left;
            state.message = None;
            self.left.push_back(state);
            if self.left.len() > MAX_LEFT_SOURCES {
                self.left.pop_front();
                self.forgotten += 1;
            }
        }
        self.listed = true;
        if changed {
            self.changed();
        }
    }

    pub(super) fn set(
        &mut self,
        key: &LogSourceKey,
        status: LogSourceStatus,
        message: Option<String>,
    ) {
        let Some(state) = self.states.get_mut(key) else {
            return;
        };
        if (state.status, &state.message) != (status, &message) {
            state.status = status;
            state.message = message;
            self.changed();
        }
    }

    /// `again` when the source was read before, so lines between the reads may be missing.
    pub(super) fn opened(&mut self, key: &LogSourceKey, restart: Option<i32>, again: bool) {
        let Some(state) = self.states.get_mut(key) else {
            return;
        };
        state.status = LogSourceStatus::Streaming;
        state.message = None;
        state.restart = restart;
        state.clock_offset = None;
        if again {
            state.gap = true;
            state.gap_at = Some(timestamp());
        }
        self.changed();
    }

    pub(super) fn set_clock(&mut self, key: &LogSourceKey, offset: Option<i64>) {
        if let Some(state) = self.states.get_mut(key) {
            state.clock_offset = offset;
            self.changed();
        }
    }

    pub(super) fn report(&mut self, stream_id: &str, unverified: Option<&str>) -> StreamMessage {
        self.due = None;
        let read = |state: &&LogSourceState| !skipped(state.status);
        let mut sources: Vec<_> = self
            .states
            .values()
            .filter(read)
            .chain(&self.left)
            .chain(self.states.values().filter(|state| !read(state)))
            .take(MAX_LISTED_SOURCES)
            .cloned()
            .collect();
        sources.sort_by(|a, b| {
            (&a.pod_name, &a.pod_uid, &a.container).cmp(&(&b.pod_name, &b.pod_uid, &b.container))
        });
        StreamMessage::LogSources {
            stream_id: stream_id.to_owned(),
            unlisted: self.states.len() + self.left.len() + self.forgotten - sources.len(),
            sources,
            limit: MAX_AGGREGATED_LOG_SOURCES,
            unverified: unverified.map(str::to_owned),
        }
    }
}
