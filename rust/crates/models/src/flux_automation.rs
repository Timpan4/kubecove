//! Read-only trace of Flux image automation and notifications: from an image scan to the Pods
//! that run the selected image, and from a Receiver or an Alert to the objects it names.
//!
//! Facts and gaps use the delivery evidence types. A step says what Flux or Kubernetes reports,
//! and stays unknown when neither reports the relation.

use super::{
    DeliveryEvidence, DeliveryGap, DeliveryIdentity, DeliveryObjectRef, DeliveryPod,
    DeliveryStatusFact,
};
use serde::{Deserialize, Serialize};

/// The Flux object the user opened. `uid` is the identity they are looking at.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FluxAutomationTarget {
    pub api_version: String,
    pub kind: String,
    pub namespace: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uid: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FluxAutomationSupport {
    Supported,
    /// The cluster does not serve the kind.
    NotInstalled,
    /// The cluster serves the kind at a version `KubeCove` does not interpret. Only the generic
    /// resource view applies.
    UnknownVersion,
    /// API discovery failed, so neither of the others is known.
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FluxAutomationTrace {
    pub cluster: String,
    pub read_at: String,
    pub object: DeliveryObjectRef,
    pub identity: DeliveryIdentity,
    pub support: FluxAutomationSupport,
    /// One per pair of `ImagePolicy` and `ImageUpdateAutomation`.
    pub image_paths: Vec<FluxImagePath>,
    /// The opened Receiver, Alert or Provider first, then the objects it names.
    pub notification: Vec<FluxTraceObject>,
    /// What the APIs do not report, for the reader to keep in mind.
    pub notes: Vec<String>,
    pub gaps: Vec<DeliveryGap>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FluxTraceRole {
    Repository,
    Policy,
    Automation,
    Source,
    Receiver,
    /// A resource a Receiver requests to reconcile.
    Requested,
    Alert,
    /// An object an Alert takes events from.
    EventSource,
    Provider,
}

/// One Flux object in a trace, with the facts it reports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FluxTraceObject {
    pub role: FluxTraceRole,
    pub object: DeliveryObjectRef,
    pub facts: Vec<DeliveryStatusFact>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FluxImageStepKind {
    /// The policy selected a tag.
    Selection,
    /// The automation pushed a commit for it.
    Commit,
    /// The source artifact names that commit.
    Fetch,
    /// Running Pods use the selected image.
    Deployment,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FluxImageStepState {
    Done,
    /// The evidence shows that it has not happened.
    NotDone,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FluxImageStep {
    pub kind: FluxImageStepKind,
    pub state: FluxImageStepState,
    pub message: String,
    pub evidence: Vec<DeliveryEvidence>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FluxImagePath {
    pub summary: String,
    /// Always selection, commit, fetch and deployment, in that order.
    pub steps: Vec<FluxImageStep>,
    /// The first step known not to have happened.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_missing: Option<FluxImageStepKind>,
    pub objects: Vec<FluxTraceObject>,
    /// Running Pods with a container of this image. Not a claim that the automation updates them.
    pub pods: Vec<DeliveryPod>,
    /// Matching Pods that were read but are not in `pods`.
    pub pods_omitted: usize,
}
