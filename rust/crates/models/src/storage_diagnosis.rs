//! Storage diagnosis of one `PersistentVolumeClaim`, or of every claim a Pod uses.
//! Configured rules, observed status and unknown facts stay in separate lists,
//! so a client cannot present a gap as a value.
use crate::{ResourceDetailRow, ResourceEventSummary};
use serde::{Deserialize, Serialize};

/// An object the diagnosis names. `uid` is set only when that object was read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageObject {
    pub api_version: String,
    pub kind: String,
    pub namespace: Option<String>,
    pub name: String,
    pub uid: Option<String>,
}

/// How reading one object or list ended. Only `Missing` says it does not exist.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StorageReadState {
    Read,
    Denied,
    Missing,
    Failed,
    /// The list was cut at its limit, so an absence proves nothing.
    Truncated,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageLink {
    pub object: StorageObject,
    pub state: StorageReadState,
}

/// The claim's `spec.volumeName` checked against the volume's `claimRef`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StorageBinding {
    /// The claim names no volume.
    Unbound,
    /// Both sides name each other and the claim UID matches.
    Verified,
    /// The volume's `claimRef` names another claim or another claim UID.
    Mismatch,
    /// The volume's `claimRef` names this claim without a UID.
    Reserved,
    /// The volume has no `claimRef`.
    Unclaimed,
    VolumeMissing,
    /// The claim or the volume could not be read.
    Unverified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StorageSeverity {
    Info,
    Warning,
    Error,
}

/// One explained cause and the object to open next.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageFinding {
    pub severity: StorageSeverity,
    pub title: String,
    pub detail: String,
    pub next: Option<StorageObject>,
}

/// A Pod whose spec uses the claim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageConsumer {
    pub object: StorageObject,
    pub phase: Option<String>,
    pub node: Option<String>,
    /// The Pod volumes that use the claim.
    pub volumes: Vec<String>,
    /// The Pod asks for the claim through a generic ephemeral volume.
    pub ephemeral: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageEvent {
    pub object: StorageObject,
    pub event: ResourceEventSummary,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageClaimDiagnosis {
    pub claim: StorageLink,
    pub phase: Option<String>,
    pub binding: StorageBinding,
    /// Most important first.
    pub findings: Vec<StorageFinding>,
    pub configured: Vec<ResourceDetailRow>,
    pub observed: Vec<ResourceDetailRow>,
    /// What could not be established, and why.
    pub unknown: Vec<ResourceDetailRow>,
    pub volume: Option<StorageLink>,
    pub storage_class: Option<StorageLink>,
    pub consumers: Vec<StorageConsumer>,
    pub consumers_state: StorageReadState,
    /// Claim, volume and mount Events, newest first within each object.
    pub events: Vec<StorageEvent>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageDiagnosis {
    pub cluster: String,
    /// The claim or Pod the diagnosis was requested for.
    pub subject: StorageObject,
    pub read_at: String,
    pub claims: Vec<StorageClaimDiagnosis>,
    /// Claims of the Pod that were not diagnosed because of the limit.
    pub omitted_claims: usize,
}
