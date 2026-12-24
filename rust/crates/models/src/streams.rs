use serde::{Deserialize, Serialize};

// Existing desktop remote WebSocket message and frame limit.
pub const MAX_WEBSOCKET_MESSAGE_BYTES: usize = 2 * 1024 * 1024;
// Channel JSON wrapper with the longest u64 channel id, excluding its payload.
pub const CHANNEL_MESSAGE_ENVELOPE_BYTES: usize =
    b"{\"channelId\":18446744073709551615,\"message\":,\"type\":\"channel\"}".len();

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StreamStatus {
    Connected,
    Reconnecting,
    /// The stream cannot run with the caller's permissions; it stays stopped.
    Forbidden,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceCacheRefreshResult {
    pub cleared_entries: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchResourceKind {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plural: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespaced: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchResourceKey {
    pub resource_kind: WatchResourceKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
}

/// One key of `start_resource_watch` and the `resourceVersion` of the rows the
/// caller shows for it. A new watch first connects at that version, so it
/// delivers every change after the caller's list and replays nothing before
/// it. Without one it connects at "0", which replays every object as ADDED.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceWatchStart {
    #[serde(flatten)]
    pub key: WatchResourceKey,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource_version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogTimeRange {
    /// RFC 3339, inclusive.
    pub start: String,
    /// RFC 3339, exclusive.
    pub end: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PodLogStreamRequest {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub previous: bool,
    #[serde(default)]
    pub batch_lines: bool,
    pub cluster_context: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubeconfig_env_var: Option<String>,
    pub namespace: String,
    pub pod_name: String,
    /// The Pod the caller shows. A Pod that took over its name is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pod_uid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tail_lines: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since_seconds: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_range: Option<LogTimeRange>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AggregatedLogStreamRequest {
    #[serde(default)]
    pub batch_lines: bool,
    pub cluster_context: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubeconfig_env_var: Option<String>,
    pub namespace: String,
    pub target_kind: String,
    pub target_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tail_lines: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since_seconds: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_range: Option<LogTimeRange>,
    /// A client that sends a selection also receives `StreamMessage::LogSources`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<LogSourceSelection>,
}

/// Which Pods and containers an aggregate log stream reads.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogSourceSelection {
    #[serde(default)]
    pub pods: LogPodSelection,
    /// Container names left out in every Pod.
    #[serde(default)]
    pub excluded_containers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "camelCase")]
pub enum LogPodSelection {
    /// Every Pod of the workload, including Pods that join later.
    Follow {
        /// Pod UIDs left out.
        #[serde(default)]
        excluded: Vec<String>,
    },
    /// Only these Pod UIDs. A replacement Pod is named and never attached.
    Pinned { uids: Vec<String> },
}

impl Default for LogPodSelection {
    fn default() -> Self {
        Self::Follow {
            excluded: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LogSourceStatus {
    Connecting,
    Streaming,
    /// A finite window was read to its end.
    Complete,
    /// The container has not started.
    Waiting,
    Denied,
    Failed,
    /// The log ended or was cut off while the Pod is still listed.
    Ended,
    /// The Pod is gone.
    Left,
    /// Past the limit of parallel streams.
    OverLimit,
    Excluded,
    /// Outside a pinned selection.
    NotFollowed,
    /// Joined later, and its owner could not be verified. Only a pinned selection reads it.
    Unverified,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogSourceState {
    pub pod_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pod_uid: Option<String>,
    pub container: String,
    pub status: LogSourceStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// The Pod joined after the stream started.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub joined: bool,
    /// When it joined, RFC 3339.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub joined_at: Option<String>,
    /// The stream reconnected, so lines between the two reads may be missing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gap: bool,
    /// When it last reconnected, RFC 3339.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gap_at: Option<String>,
    /// How often the container had restarted when its log opened.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restart: Option<i32>,
    /// Seconds the line timestamps are ahead of their arrival. Negative when behind,
    /// which is a slow clock or a late delivery. Absent while they agree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock_offset: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogLineSource {
    pub pod_name: String,
    /// Pod names are reused, so the UID tells a replaced Pod from its successor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pod_uid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<String>,
    /// How often the container had restarted when its log opened.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restart: Option<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchResourceTarget {
    pub cluster: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum StreamMessage {
    Started {
        stream_id: String,
        label: String,
    },
    Status {
        stream_id: String,
        status: StreamStatus,
        message: String,
    },
    ResourceChanged {
        stream_id: String,
        target: WatchResourceTarget,
        action: String,
    },
    ResourceEventsChanged {
        stream_id: String,
        target: WatchResourceTarget,
        action: String,
    },
    LogLine {
        stream_id: String,
        line: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<LogLineSource>,
    },
    LogLines {
        stream_id: String,
        lines: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<LogLineSource>,
    },
    /// Every source of an aggregate stream. Each message replaces the last one.
    LogSources {
        stream_id: String,
        sources: Vec<LogSourceState>,
        /// Sources left out of `sources` to bound the message.
        #[serde(default)]
        unlisted: usize,
        /// The most sources read in parallel.
        limit: usize,
        /// Why the Pods could not be verified as the workload's own.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unverified: Option<String>,
    },
    Error {
        stream_id: String,
        message: String,
    },
    Stopped {
        stream_id: String,
    },
}
