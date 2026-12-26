//! Reviewed ephemeral debug containers (ADR 0048).
//!
//! The client names a Pod, an image and fixed choices. Rust builds the container, its command and
//! its security context. The container stays in the Pod until the Pod is deleted.

use super::PodExecTerminalSize;
use serde::{Deserialize, Serialize};

/// The exact Pod the user is looking at. A Pod that took over its name is refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DebugPodTarget {
    pub cluster_context: String,
    pub namespace: String,
    pub pod_name: String,
    pub pod_uid: String,
}

/// The only commands a debug container can start with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DebugShell {
    /// `/bin/sh`
    Sh,
    /// `/bin/bash`
    Bash,
}

/// The security context of the debug container, as `kubectl debug --profile` names them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DebugProfile {
    /// Adds `SYS_PTRACE`, for tracing processes of the target container.
    General,
    /// No security context of its own.
    Baseline,
    /// Meets the restricted Pod Security Standard and runs as a user other than root.
    Restricted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DebugContainerStateRequest {
    pub target: DebugPodTarget,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubeconfig_env_var: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DebugContainerRequest {
    pub target: DebugPodTarget,
    /// One of [`DebugContainerState::images`] or a typed reference.
    pub image: String,
    /// The container whose process namespace the debug container joins. Absent for none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_container: Option<String>,
    pub shell: DebugShell,
    pub profile: DebugProfile,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubeconfig_env_var: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DebugContainerConfirmation {
    pub review_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DebugContainerStatusRequest {
    pub target: DebugPodTarget,
    pub container: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubeconfig_env_var: Option<String>,
}

/// Joins the running shell of one debug container. Any other container is refused.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DebugAttachRequest {
    pub target: DebugPodTarget,
    pub container: String,
    pub terminal_size: PodExecTerminalSize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubeconfig_env_var: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DebugContainerState {
    pub target: DebugPodTarget,
    /// True when the Pod allows it and Kubernetes permits it.
    pub available: bool,
    /// Why the Pod itself rules it out, such as a mirror Pod.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_reason: Option<String>,
    pub permissions: Vec<DebugPermission>,
    /// The vetted images, with the first one as the default.
    pub images: Vec<DebugImage>,
    pub target_containers: Vec<DebugTargetContainer>,
    /// The container to preselect. Absent when the Pod lists none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_target_container: Option<String>,
    /// The Pod's containers already share one process namespace.
    pub shares_process_namespace: bool,
    /// The Pod sets `hostPID`: a debug container sees every process on the Node, whatever its target.
    #[serde(default)]
    pub host_processes: bool,
    /// Every ephemeral container in the Pod, also those made by other tools.
    pub debug_containers: Vec<DebugContainerStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DebugPermission {
    pub allowed: bool,
    pub reason: String,
    /// Such as `patch pods/ephemeralcontainers`.
    pub required_permission: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DebugImage {
    pub reference: String,
    /// What the image is for, in a few words.
    pub purpose: String,
    pub shells: Vec<DebugShell>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DebugTargetContainer {
    pub name: String,
    pub running: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DebugContainerPhase {
    /// In the Pod spec, and the kubelet has not reported it yet.
    Pending,
    /// The kubelet reports why it does not run.
    Waiting,
    Running,
    /// Ended. An ephemeral container never restarts.
    Terminated,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DebugContainerStatus {
    pub name: String,
    pub image: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_container: Option<String>,
    pub phase: DebugContainerPhase,
    /// The kubelet's own reason and message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// The kubelet reports a failure to start, such as an image that cannot be pulled.
    pub failing: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    /// Running with an open terminal.
    pub attachable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DebugPodPresence {
    Current,
    /// Another Pod has the name now.
    Replaced,
    Gone,
}

/// One read of the Pod for one debug container.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DebugContainerObservation {
    pub pod: DebugPodPresence,
    /// Absent when the Pod does not have the container at `observed_at`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<DebugContainerStatus>,
    pub observed_at: String,
}

/// One security setting as the server dry run returned it, such as
/// `capabilities.add: SYS_PTRACE`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DebugSecuritySetting {
    pub field: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DebugContainerPreview {
    pub review_id: String,
    pub target: DebugPodTarget,
    pub resource_version: String,
    /// Chosen by Rust. It identifies the container also after a lost answer.
    pub container: String,
    /// As the server dry run returned it.
    pub image: String,
    pub command: Vec<String>,
    pub profile: DebugProfile,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_container: Option<String>,
    /// Whose processes the shell sees, as text: `Node`, a container or `Not shared`.
    #[serde(default = "unknown_processes")]
    pub process_namespace: String,
    /// What is added to the Pod, in one or two sentences.
    pub effect: String,
    /// That the container stays until the Pod is deleted. Always shown before confirming.
    pub persistence: String,
    /// The security context as the server dry run returned it. Empty when the container has none.
    pub security: Vec<DebugSecuritySetting>,
    /// Fields that admission changed or added, by name only.
    pub admission_changes: Vec<String>,
    /// Facts to read before confirming, most important first.
    pub warnings: Vec<String>,
    pub permissions: Vec<DebugPermission>,
}

fn unknown_processes() -> String {
    "Unknown".into()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DebugSubmission {
    /// The API server stored the container in the Pod spec. It says nothing about its start.
    Accepted,
    /// The answer was lost. The container may be in the Pod, and the write is never sent again.
    Unconfirmed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DebugContainerResult {
    pub target: DebugPodTarget,
    pub container: String,
    pub submission: DebugSubmission,
    pub message: String,
    /// When the write was sent.
    pub submitted_at: String,
}
