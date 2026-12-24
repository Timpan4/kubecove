//! Evidence contract for what happened after one reviewed delivery operation.
//!
//! Argo CD and Flux operations share this path: a snapshot taken before the write, then reads
//! that compare the live objects with it. Accepting a request, finishing an operation and
//! restoring the workload are separate stages. A Ready or Healthy status that already existed in
//! the snapshot never counts as a result of the operation.

use super::{
    DeliveryEvidence, DeliveryGap, DeliveryObjectRef, DeliveryProvider, DeliveryRollout,
    DeliveryWorkload,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The exact controller object an operation is submitted to. `uid` is required: another object
/// with the same name is never followed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecoveryTarget {
    pub api_version: String,
    /// An Application, Kustomization, `HelmRelease` or Flux source.
    pub kind: String,
    pub namespace: String,
    pub name: String,
    pub uid: String,
}

/// The last operation the controller recorded, enough to tell a new one from it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryOperationMark {
    /// Argo CD `status.operationState.startedAt`, or the Flux request token last handled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryWorkloadMark {
    pub object: DeliveryObjectRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<i64>,
    pub template_images: Vec<String>,
    pub pod_uids: Vec<String>,
    /// How far its rollout was, to tell a workload that recovered from one that already ran.
    /// `None` for one that was scaled to zero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rollout: Option<DeliveryRollout>,
}

/// The controller and its workloads right before the operation was submitted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoverySnapshot {
    pub read_at: String,
    pub provider: DeliveryProvider,
    pub controller: DeliveryObjectRef,
    pub resource_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_generation: Option<i64>,
    pub operation: RecoveryOperationMark,
    /// Argo CD `status.reconciledAt`, which a refresh moves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reconciled_at: Option<String>,
    /// Revisions the controller reports it applied, in source order. Blank for a source it
    /// reports none for.
    pub applied_revisions: Vec<String>,
    pub workloads: Vec<RecoveryWorkloadMark>,
    pub gaps: Vec<DeliveryGap>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RecoveryAction {
    ArgoSync,
    ArgoRetry,
    ArgoRollback,
    ArgoTerminate,
    ArgoResourceAction,
    FluxReconcile,
    FluxSuspend,
    FluxResume,
}

/// What to observe after a submission. It names no credential and starts nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecoveryRequest {
    pub target: RecoveryTarget,
    pub action: RecoveryAction,
    pub snapshot: RecoverySnapshot,
    /// When the submission was sent.
    pub submitted_at: String,
    /// The token a Flux request wrote. Its controller reports the token it handled. For an Argo CD
    /// operation, its `startedAt` from an earlier report, to tell it from a later operation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_token: Option<String>,
    /// The answer to the submission was lost, so nothing shows that it was stored.
    #[serde(default)]
    pub submission_unconfirmed: bool,
    /// The `syncPayload` of the reviewed Argo CD operation, verbatim. It tells the submitted sync
    /// from one with other settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewed_sync: Option<Value>,
    /// Revisions the reviewed operation should deliver, in source order. Empty when the review
    /// could not name one, blank for a single source without one.
    #[serde(default)]
    pub intended_revisions: Vec<String>,
    /// The workload the user set out to recover. Without one, every managed workload counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workload: Option<DeliveryObjectRef>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RecoveryStageKind {
    /// The API server or Argo CD stored the request.
    Accepted,
    /// The controller picked this request up, not an earlier one.
    Acknowledged,
    /// The controller finished it.
    Finished,
    /// The controller reports the intended revision applied.
    Revision,
    /// The intended workload runs what was delivered and its Pods are ready.
    Workload,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RecoveryStageState {
    Confirmed,
    Waiting,
    Failed,
    /// A later request replaced this one, so its result can no longer be observed.
    Superseded,
    /// The evidence could not be read or does not settle it.
    Unknown,
    /// The operation does not have this stage. A suspend delivers no revision.
    NotApplicable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryStage {
    pub kind: RecoveryStageKind,
    pub state: RecoveryStageState,
    pub message: String,
    pub evidence: Vec<DeliveryEvidence>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RecoveryVerdict {
    /// Every applicable stage is confirmed, including the workload.
    Recovered,
    /// The operation did what it says, and no workload changed or was meant to.
    Completed,
    InProgress,
    NotRecovered,
    Superseded,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryReport {
    pub read_at: String,
    pub controller: DeliveryObjectRef,
    pub verdict: RecoveryVerdict,
    /// One sentence that states only what the stages establish.
    pub summary: String,
    /// In [`RecoveryStageKind`] order.
    pub stages: Vec<RecoveryStage>,
    pub workloads: Vec<DeliveryWorkload>,
    pub gaps: Vec<DeliveryGap>,
}
