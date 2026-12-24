//! Reviewed Flux operations (ADR 0039): state, preview, execution and the handoff to the
//! recovery report.
//!
//! The client names an object and an operation. Rust chooses the fields, the values and the token.

use super::{
    DeliveryBlocker, DeliveryClaim, DeliveryGap, DeliveryObjectRef, DeliveryRevision,
    DeliverySource, RecoveryAction, RecoveryTarget,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FluxOperationKind {
    Reconcile,
    Suspend,
    Resume,
}

/// The exact object the user is looking at. Another object with the same name is refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FluxOperationTarget {
    pub cluster_context: String,
    pub api_version: String,
    pub kind: String,
    pub namespace: String,
    pub name: String,
    pub uid: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FluxOperationStateRequest {
    pub target: FluxOperationTarget,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubeconfig_env_var: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FluxOperationRequest {
    pub target: FluxOperationTarget,
    pub operation: FluxOperationKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubeconfig_env_var: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FluxOperationConfirmation {
    pub review_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FluxOperationState {
    pub target: FluxOperationTarget,
    /// Absent when the kind or version has no operations, because the object was not read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource_version: Option<String>,
    pub suspended: bool,
    /// Why this kind or version has no operations. `operations` is empty then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unsupported_reason: Option<String>,
    /// The operations this kind has, in display order.
    pub operations: Vec<FluxOperationAvailability>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FluxOperationAvailability {
    pub operation: FluxOperationKind,
    /// True when the object allows it and Kubernetes permits it.
    pub available: bool,
    /// Why the object's own state rules it out, such as a reconcile of a suspended object.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_reason: Option<String>,
    pub permission: FluxOperationPermission,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FluxOperationPermission {
    pub allowed: bool,
    pub reason: String,
    /// Such as `patch kustomizations.kustomize.toolkit.fluxcd.io`.
    pub required_permission: String,
}

/// One field the operation writes. `before` comes from the live object and `after` from the server
/// dry run. An absent value means the field is not set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FluxFieldChange {
    pub field: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FluxQueuedState {
    /// The source offers another revision than the one applied.
    Waiting,
    /// The source offers the revision that is applied. Spec edits can still wait.
    None,
    /// The reports do not settle it.
    Unknown,
}

/// What waits behind the suspension of the target.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FluxQueuedChange {
    pub state: FluxQueuedState,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub available: Option<DeliveryRevision>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied: Option<DeliveryRevision>,
}

/// How Flux handles a failed Helm install or upgrade.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FluxRemediation {
    /// `RemediateOnFailure` or `RetryOnFailure`. Absent when the spec leaves it to the
    /// controller's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strategy: Option<String>,
    /// Retries after a failure. A negative number has no limit.
    pub retries: i64,
    /// `rollback` or `uninstall`, used with `RemediateOnFailure`.
    pub remediation: String,
    pub remediate_last_failure: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FluxReleaseSettings {
    pub install: FluxRemediation,
    pub upgrade: FluxRemediation,
    /// `disabled`, `warn` or `enabled`. Only `enabled` corrects drift.
    pub drift_detection: String,
    pub install_failures: i64,
    pub upgrade_failures: i64,
}

/// Flux objects that take content from a source, directly or through another one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FluxOperationConsumers {
    /// The first objects found, nearest first.
    pub objects: Vec<DeliveryObjectRef>,
    pub total: usize,
    /// False when objects may be missing. The preview's gaps say why.
    pub complete: bool,
}

/// What [`super::RecoveryRequest`] needs from the operation. The client adds its snapshot and
/// `submittedAt`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FluxOperationObservation {
    pub target: RecoveryTarget,
    pub action: RecoveryAction,
    /// Absent for a suspend, which asks the controller for nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_token: Option<String>,
    pub intended_revisions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FluxOperationPreview {
    pub review_id: String,
    pub target: FluxOperationTarget,
    pub operation: FluxOperationKind,
    pub resource_version: String,
    /// What the controller is asked to do, in one or two sentences.
    pub effect: String,
    pub changes: Vec<FluxFieldChange>,
    /// Facts to read before confirming, most important first.
    pub warnings: Vec<String>,
    /// Controllers that claim the Flux object itself. They can write `spec.suspend` back.
    pub owners: Vec<DeliveryClaim>,
    /// The declared `spec.dependsOn`.
    pub dependencies: Vec<DeliveryObjectRef>,
    pub sources: Vec<DeliverySource>,
    /// Configured, available, attempted and applied revisions.
    pub revisions: Vec<DeliveryRevision>,
    /// What stops the controller now, apart from the target's own suspension.
    pub blockers: Vec<DeliveryBlocker>,
    /// Set while the target is suspended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued_change: Option<FluxQueuedChange>,
    /// Set for a `HelmRelease`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release: Option<FluxReleaseSettings>,
    /// Set for a source whose consumers could be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consumers: Option<FluxOperationConsumers>,
    pub gaps: Vec<DeliveryGap>,
    /// Known before the write, so a client that loses its connection can still observe.
    pub observation: FluxOperationObservation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FluxSubmission {
    /// The API server stored the request. It says nothing about the controller.
    Accepted,
    /// The answer was lost. The request may be stored, and it is never sent again.
    Unconfirmed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FluxOperationResult {
    pub target: FluxOperationTarget,
    pub operation: FluxOperationKind,
    pub submission: FluxSubmission,
    pub message: String,
    /// When the write was sent.
    pub submitted_at: String,
    pub observation: FluxOperationObservation,
}
