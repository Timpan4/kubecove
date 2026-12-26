//! Multi-object reviewed Plans (ADR 0045).
//!
//! A Plan names every object it can touch, in order, before anything is written. It is never
//! atomic: each item has its own review and its own outcome.

use super::{ResourceActionEdits, ResourceActionKind, YamlEncoding};
use serde::{Deserialize, Serialize};

/// Bytes the user picked. Browsers send selected files, the desktop app sends files read below a
/// root the user picked. `path` is relative, uses `/` and never contains `..`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanInputFile {
    pub path: String,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanObjectRef {
    pub api_version: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    pub name: String,
}

/// One selected live object. The UID binds the selection, so a replaced object is refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanSelectedObject {
    #[serde(flatten)]
    pub object: PlanObjectRef,
    pub uid: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NodeDrainOptions {
    /// Drain needs this when `DaemonSet` Pods run on the Node. They are left in place.
    #[serde(default)]
    pub ignore_daemon_sets: bool,
    /// Allows evicting Pods whose `emptyDir` data is lost.
    #[serde(default)]
    pub delete_empty_dir_data: bool,
    /// Allows evicting Pods that no controller recreates.
    #[serde(default)]
    pub evict_unmanaged: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grace_period_seconds: Option<i64>,
    /// How long one Pod may be refused by a `PodDisruptionBudget` or stay terminating.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pod_timeout_seconds: Option<u32>,
}

/// What the client asks for. Rust reads, renders and orders the targets itself.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "source",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PlanIntent {
    /// Create or apply local manifests, or the output of one Kustomize entry directory.
    Manifests {
        files: Vec<PlanInputFile>,
        /// The directory that holds the `kustomization.yaml`. Absent means plain manifests.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kustomize_entry: Option<String>,
        /// Used by namespaced objects that name none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default_namespace: Option<String>,
    },
    /// One vetted action on selected objects.
    BulkAction {
        action: ResourceActionKind,
        targets: Vec<PlanSelectedObject>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        edits: Option<ResourceActionEdits>,
    },
    /// Cordon one Node, then evict its Pods one by one (ADR 0046).
    NodeDrain {
        node: String,
        uid: String,
        #[serde(default)]
        options: NodeDrainOptions,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanRequest {
    pub cluster_context: String,
    pub intent: PlanIntent,
    #[serde(default)]
    pub on_failure: PlanFailurePolicy,
    #[serde(default)]
    pub yaml_encoding: YamlEncoding,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubeconfig_env_var: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlanFailurePolicy {
    /// Items after the first failed or unconfirmed one are not started.
    #[default]
    Stop,
    /// Later items still run after a clear failure. An unconfirmed item always stops the Plan.
    Continue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlanKind {
    Manifests,
    BulkAction,
    NodeDrain,
    /// An Argo CD or Flux definition change (ADR 0051).
    GitOpsDefinition,
    /// Argo CD or Flux administration (ADR 0054).
    GitOpsAdministration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlanOperation {
    Create,
    Apply,
    Edit,
    Restart,
    Pause,
    Resume,
    Rollback,
    Delete,
    Cordon,
    Evict,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlanItemReviewState {
    /// Permission and the server dry run both passed.
    Ready,
    /// The dry run changes nothing. It is not sent.
    Unchanged,
    /// Left alone on purpose, such as a `DaemonSet` Pod in a drain. `reason` says why.
    Excluded,
    /// Kubernetes RBAC or admission refused it.
    Denied,
    /// A rule stops it, such as a Pod with local data or an unsupported kind.
    Blocked,
    /// It could not be checked. Never treat it as unchanged.
    Unavailable,
}

/// Where an item came from. `line` starts at 1.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanItemOrigin {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanItem {
    /// Stable inside one Plan. Outcomes refer to it.
    pub id: String,
    pub operation: PlanOperation,
    pub target: PlanObjectRef,
    pub review: PlanItemReviewState,
    /// Why the item is not `ready`. A plain sentence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// What confirming does to this object.
    pub effect: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource_version: Option<String>,
    /// Redacted YAML before and after. Both are absent when `partial_reason` withholds them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_yaml: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_yaml: Option<String>,
    /// The preview does not show the whole effect, and why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partial_reason: Option<String>,
    /// The controlling owner, or the Argo CD or Flux object that can overwrite the change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed_by: Option<PlanObjectRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<PlanItemOrigin>,
    /// Sentences to show before the confirmation. Often empty.
    pub notices: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanPreview {
    /// Absent when nothing can be confirmed. `blocked_reason` then says why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_reason: Option<String>,
    pub kind: PlanKind,
    pub cluster_context: String,
    /// SHA-256 over the normalized input: files, options, order and targets.
    pub input_digest: String,
    pub on_failure: PlanFailurePolicy,
    /// In execution order.
    pub items: Vec<PlanItem>,
    /// Notices about the whole Plan.
    pub notices: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanConfirmation {
    pub review_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanRunRequest {
    pub run_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlanItemOutcomeState {
    Pending,
    Running,
    /// The API server accepted the write. It does not say that a workload is healthy.
    Applied,
    /// Nothing had to be sent.
    Unchanged,
    /// Excluded by the review.
    Excluded,
    /// Kubernetes refused it, or it changed after the review. Nothing was written.
    Failed,
    /// It was sent without a clear answer. It is never sent again.
    Unconfirmed,
    /// Never started, because the Plan stopped before it.
    NotStarted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanItemOutcome {
    pub id: String,
    pub operation: PlanOperation,
    pub target: PlanObjectRef,
    pub state: PlanItemOutcomeState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// The object after the write, when the API server returned it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uid: Option<String>,
    /// RFC 3339 time of the last state change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_at: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlanRunState {
    Running,
    /// A stop was asked for. The item in flight still finishes.
    Stopping,
    /// Every item applied, was unchanged or was excluded.
    Completed,
    /// Some items did not apply. Read the items: this never means all or nothing.
    Partial,
    /// The user stopped it before the last item.
    Stopped,
}

/// The backend session owns the run. A client that reconnects reads it again and never starts it
/// again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanRun {
    pub run_id: String,
    pub kind: PlanKind,
    pub cluster_context: String,
    pub input_digest: String,
    pub state: PlanRunState,
    pub items: Vec<PlanItemOutcome>,
    pub started_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
}
