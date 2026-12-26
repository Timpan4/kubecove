use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PortForwardScheme {
    Http,
    Https,
}

impl PortForwardScheme {
    #[must_use]
    pub fn from_port(port: u16) -> Option<Self> {
        match port {
            443 | 8443 => Some(Self::Https),
            80 | 3000 | 8000 | 8080 => Some(Self::Http),
            _ => None,
        }
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Https => "https",
            Self::Http => "http",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortForwardRequest {
    pub cluster_context: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubeconfig_env_var: Option<String>,
    pub namespace: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pod_name: Option<String>,
    pub remote_port: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser_scheme: Option<PortForwardScheme>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_port: Option<i64>,
}

/// A port-forward's listed state. `Error` keeps the listener accepting;
/// `Stopped` means the listener gave up and accepts nothing more.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PortForwardSessionStatus {
    Listening,
    Reconnecting,
    Connected,
    Error,
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortForwardSessionSummary {
    pub id: String,
    pub cluster_context: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubeconfig_env_var: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubeconfig_source_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubeconfig_source_label: Option<String>,
    pub namespace: String,
    pub target_kind: String,
    pub target_name: String,
    pub pod_name: String,
    pub remote_port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser_scheme: Option<PortForwardScheme>,
    pub resolved_pod_name: String,
    pub resolved_pod_port: u16,
    pub local_port: u16,
    pub local_address: String,
    pub local_url: String,
    pub status: PortForwardSessionStatus,
    pub started_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PodExecConfirmation {
    pub acknowledged: bool,
    pub target: String,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PodExecTerminalSize {
    pub cols: u16,
    pub rows: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PodExecSessionRequest {
    pub cluster_context: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubeconfig_env_var: Option<String>,
    pub namespace: String,
    pub pod_name: String,
    /// The confirmed Pod. A Pod that took over its name is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pod_uid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<String>,
    pub command: Vec<String>,
    pub stdin: bool,
    pub tty: bool,
    pub terminal_size: PodExecTerminalSize,
    pub confirmation: PodExecConfirmation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PodExecSessionStatus {
    Starting,
    Connecting,
    Running,
    Exited,
    Error,
}

impl PodExecSessionStatus {
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Exited | Self::Error)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PodExecSessionSummary {
    pub id: String,
    pub cluster_context: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubeconfig_env_var: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubeconfig_source_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubeconfig_source_label: Option<String>,
    pub namespace: String,
    pub pod_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<String>,
    /// Empty for an attached session.
    pub command: Vec<String>,
    /// Joined to a debug container's own shell (ADR 0048). Stopping the session leaves that shell
    /// running.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub attach: bool,
    pub stdin: bool,
    pub tty: bool,
    pub terminal_cols: u16,
    pub terminal_rows: u16,
    pub status: PodExecSessionStatus,
    pub started_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveSessionCleanupRequest {
    pub allowed_cluster_contexts: Vec<String>,
    pub kubeconfig_source_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveSessionCleanupResult {
    pub stopped_port_forward_ids: Vec<String>,
    pub stopped_pod_exec_ids: Vec<String>,
    pub stopped_port_forwards: usize,
    pub stopped_pod_exec_sessions: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PodExecSessionMessage {
    Started {
        session_id: String,
        summary: PodExecSessionSummary,
    },
    Status {
        session_id: String,
        status: PodExecSessionStatus,
        message: String,
    },
    Output {
        session_id: String,
        stream: String,
        data: String,
    },
    Error {
        session_id: String,
        message: String,
    },
    Exited {
        session_id: String,
        exit_code: Option<i32>,
        reason: Option<String>,
        message: Option<String>,
    },
    Stopped {
        session_id: String,
    },
}
