//! Why a Deployment rollout is stuck, traced by owner UID from the Deployment
//! through its new `ReplicaSet` to the failing Pods. Every claim carries the exact
//! object and field it was read from.

use crate::HealthAssessment;
use serde::{Deserialize, Serialize};

/// One exact Kubernetes object. The UID separates it from a recreated object
/// that has the same name.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RolloutObjectRef {
    pub cluster: String,
    pub api_version: String,
    pub kind: String,
    pub namespace: String,
    pub name: String,
    pub uid: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RolloutEvidenceSource {
    Annotation,
    Condition,
    ContainerStatus,
    Event,
    OwnerReference,
    Status,
}

/// Where a claim comes from. `path` names the field, condition or Event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RolloutEvidence {
    pub source: RolloutEvidenceSource,
    pub object: RolloutObjectRef,
    pub path: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RolloutState {
    /// The current revision is fully rolled out and available.
    Healthy,
    /// The rollout is incomplete and nothing has failed yet.
    Progressing,
    /// The rollout is incomplete and a current failure holds it back.
    Stuck,
    /// The revision finished rolling out earlier and its replicas fail now.
    Unavailable,
    Paused,
    /// A denied or failed read leaves the cause open.
    Unknown,
    /// The object does not belong to a Deployment.
    NotApplicable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RolloutReplicas {
    pub desired: i32,
    pub total: i32,
    pub updated: i32,
    pub ready: i32,
    pub available: i32,
    /// Pods of the new revision with a current failure.
    pub affected: usize,
    pub evidence: RolloutEvidence,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RolloutImage {
    pub container: String,
    pub image: String,
    pub init: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RolloutRevision {
    pub object: RolloutObjectRef,
    pub revision: Option<u64>,
    pub created_at: Option<String>,
    pub desired: i32,
    pub ready: i32,
    pub available: i32,
    pub images: Vec<RolloutImage>,
    /// The owner reference and revision annotation that select this `ReplicaSet`.
    pub evidence: Vec<RolloutEvidence>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RolloutCondition {
    pub condition_type: String,
    pub status: String,
    pub reason: Option<String>,
    pub message: Option<String>,
    pub evidence: RolloutEvidence,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RolloutFailureKind {
    ImagePull,
    CrashLoop,
    ContainerConfig,
    ContainerExit,
    Unschedulable,
    /// Every container runs, and the Pod condition says it is not ready.
    NotReady,
}

/// A statement and the object that reported it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RolloutClaim {
    pub message: String,
    pub evidence: RolloutEvidence,
}

/// One failure shared by one or more Pods of the new revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RolloutFailure {
    pub kind: RolloutFailureKind,
    pub reason: String,
    pub message: Option<String>,
    /// Absent when no single container is to blame, as when a Pod cannot be scheduled.
    pub container: Option<String>,
    pub init_container: bool,
    pub image: Option<String>,
    /// How the container last ended, such as `Error (exit 1)`.
    pub last_exit: Option<String>,
    /// Set only for an image pull whose cause Kubernetes still reports.
    pub registry_reason: Option<RolloutClaim>,
    pub evidence: RolloutEvidence,
    pub affected: usize,
    /// Affected Pods, limited to the first few.
    pub pods: Vec<RolloutObjectRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RolloutEvent {
    pub event_type: String,
    pub reason: String,
    pub message: String,
    pub count: i32,
    pub last_seen_at: Option<String>,
    pub evidence: RolloutEvidence,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RolloutGapStatus {
    Denied,
    Failed,
    Missing,
    Truncated,
}

/// Evidence that could not be read. It never counts as "none".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RolloutGap {
    /// The resource kind that is missing, such as `ReplicaSet`.
    pub kind: String,
    pub status: RolloutGapStatus,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RolloutNextTab {
    Details,
    Events,
    Logs,
    Revisions,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RolloutNextStep {
    pub object: RolloutObjectRef,
    pub tab: RolloutNextTab,
    pub label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RolloutFactField {
    Readiness,
    Restarts,
    Revision,
    Images,
    Owner,
}

/// One value a client compares between reads to show what changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RolloutFact {
    pub field: RolloutFactField,
    pub value: String,
    /// When Kubernetes says this value came about. Absent when it does not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recorded_at: Option<String>,
}

/// The state of one object in this read. An object that is not listed was not
/// read; it is not gone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RolloutObserved {
    pub object: RolloutObjectRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    pub facts: Vec<RolloutFact>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RolloutDiagnosis {
    pub cluster: String,
    pub namespace: String,
    pub state: RolloutState,
    pub summary: String,
    pub health: HealthAssessment,
    pub deployment: Option<RolloutObjectRef>,
    pub replicas: Option<RolloutReplicas>,
    pub conditions: Vec<RolloutCondition>,
    pub new_revision: Option<RolloutRevision>,
    /// The newest other `ReplicaSet` that still has available replicas.
    pub last_available: Option<RolloutRevision>,
    pub failures: Vec<RolloutFailure>,
    pub events: Vec<RolloutEvent>,
    pub gaps: Vec<RolloutGap>,
    pub next: Vec<RolloutNextStep>,
    /// The objects this read saw, for a client that keeps a history of them.
    #[serde(default)]
    pub observed: Vec<RolloutObserved>,
    /// Active Pods of the new revision left out of `observed`.
    #[serde(default)]
    pub unobserved_pods: usize,
}
