//! Evidence contract for a read-only delivery trace: what runs, which controller claims it, what
//! that controller last applied and what holds the next change.
//!
//! Every fact names its basis and the exact object and field it was read from. Facts that could
//! not be read are [`DeliveryGap`]s, never defaults. A healthy Pod is live evidence only: it
//! cannot establish that a revision was delivered.

use serde::{Deserialize, Serialize};

/// How a fact is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeliveryBasis {
    /// Written by Argo CD or Flux in its own object. True as of that controller's last report.
    ControllerReport,
    /// Read from the live object itself in this trace, matched by UID where one is known.
    LiveObservation,
    /// Configured by a person or a tool in a spec, label or annotation.
    Declared,
    /// Derived by `KubeCove` from other facts, such as a sync window schedule.
    Inferred,
}

/// An exact object in one context. `uid` is set only when it was read from the live object or an
/// owner reference; a reference without one is by name and unverified.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryObjectRef {
    pub cluster: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_version: Option<String>,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uid: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryEvidence {
    pub basis: DeliveryBasis,
    pub object: DeliveryObjectRef,
    /// The field the fact was read from, such as `status.lastAppliedRevision`.
    pub field: String,
    /// When the source recorded the fact, if it says so. Not the time `KubeCove` read it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recorded_at: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeliveryProvider {
    Argo,
    Flux,
}

/// What to trace. `uid` is the identity the user is looking at; a live object with another UID is
/// reported as replaced and never traced as if it were the same object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryTraceTarget {
    pub role: DeliveryTargetRole,
    /// Required for a controller, which can share a kind name with another API group. A request
    /// for another group than the traced one is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_version: Option<String>,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uid: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeliveryTargetRole {
    /// A Pod, `ReplicaSet`, Deployment, `StatefulSet` or `DaemonSet`.
    Workload,
    /// An Argo CD Application, or a Flux Kustomization or `HelmRelease`.
    Controller,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeliveryIdentity {
    /// The live object has the requested UID.
    Verified,
    /// The live object was read, but the request named no UID to compare.
    NameOnly,
    /// A different object now has this name.
    Replaced,
    Missing,
    /// The object could not be read. See the trace's gaps.
    Unreadable,
}

/// One controller's claim to manage an object, read from that object's metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryClaim {
    pub provider: DeliveryProvider,
    pub kind: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    /// The object that carries the claim, and the label or annotation it is in.
    pub evidence: DeliveryEvidence,
    pub confirmation: DeliveryClaimConfirmation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeliveryClaimConfirmation {
    /// The controller's own report lists the object.
    Confirmed,
    /// The controller was read completely and does not list the object.
    NotReported,
    /// The controller could not be read, or its report is truncated.
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeliveryRevisionRole {
    /// Configured target, such as a branch or chart range.
    Configured,
    /// Resolved and available to the controller: a Flux artifact, or Argo CD's compared revision.
    Available,
    /// Most recent attempt, whether or not it succeeded.
    Attempted,
    /// Last revision the controller reports it applied successfully.
    Applied,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryRevision {
    pub role: DeliveryRevisionRole,
    pub value: String,
    /// Index into the controller's `sources`. Absent when the report is not known to be of them,
    /// such as one from before the spec named another repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_index: Option<usize>,
    pub evidence: DeliveryEvidence,
}

/// One input of a controller.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliverySource {
    /// Repository, bucket or chart, without credentials.
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// The Flux source object. Argo CD sources are not Kubernetes objects.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object: Option<DeliveryObjectRef>,
}

/// A controller status shown as reported, such as Argo CD health or a Flux Ready condition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryStatusFact {
    pub label: String,
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    pub evidence: DeliveryEvidence,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeliveryDestinationState {
    /// The controller applies to the cluster it was read from.
    SameCluster,
    /// The controller applies elsewhere and no verified context maps to it. Live navigation stops.
    Unverified,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryDestination {
    pub state: DeliveryDestinationState,
    /// The destination as the controller declares it. Never a credential.
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    pub evidence: DeliveryEvidence,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeliveryBlockerKind {
    SyncWindow,
    /// Automated sync is off, so a person has to start it.
    ManualSync,
    Suspended,
    Dependency,
    Source,
    /// The controller tried and failed.
    Reconcile,
    /// The change reached Kubernetes and the workload did not become ready.
    Rollout,
}

/// The reason a pending change is not delivered. `evidence` holds the facts that establish it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryBlocker {
    pub kind: DeliveryBlockerKind,
    /// True for a hold someone configured, false for a failure.
    pub intentional: bool,
    pub message: String,
    pub evidence: Vec<DeliveryEvidence>,
    /// The next object to inspect.
    pub inspect: DeliveryObjectRef,
    /// Earliest time the hold can end, when it can be computed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_eligible_at: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeliveryGapReason {
    Denied,
    Missing,
    Unavailable,
    Truncated,
    /// The source exists but does not carry this fact.
    NotReported,
}

/// Evidence the trace needed and does not have.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryGap {
    pub reason: DeliveryGapReason,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object: Option<DeliveryObjectRef>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeliveryState {
    /// The controller reports the available revision applied and the traced workloads rolled out.
    Delivered,
    /// A newer revision is available and a configured hold stops it.
    Held,
    /// A newer revision is available and a dependency or source stops it.
    Blocked,
    /// The controller or the rollout failed.
    Failed,
    Progressing,
    /// The evidence does not establish any other state.
    Unverified,
}

/// One controller's view of the delivery, from its own objects.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryController {
    pub provider: DeliveryProvider,
    pub object: DeliveryObjectRef,
    pub state: DeliveryState,
    pub statuses: Vec<DeliveryStatusFact>,
    pub destination: DeliveryDestination,
    pub sources: Vec<DeliverySource>,
    pub revisions: Vec<DeliveryRevision>,
    /// First blocker first: the one to resolve before the others matter.
    pub blockers: Vec<DeliveryBlocker>,
    /// Claims on the controller object itself, such as an Argo CD Application that manages a Flux
    /// `HelmRelease`. This nesting is valid ownership, not a conflict.
    pub managed_by: Vec<DeliveryClaim>,
    /// Workloads the controller reports it manages, by name.
    pub managed_workloads: Vec<DeliveryObjectRef>,
    pub gaps: Vec<DeliveryGap>,
    /// Parents and source roles, for a provider that reports them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lineage: Option<DeliveryLineage>,
}

/// What produced a controller object, and how its sources feed each other.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryLineage {
    /// Nearest first. `child` links each parent to the controller or to another parent.
    pub parents: Vec<DeliveryParent>,
    /// One entry per source of a controller that has several.
    pub source_roles: Vec<DeliverySourceRole>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeliveryParentRelation {
    /// An `ApplicationSet` generated the child, which names it as its controller by UID.
    GeneratedBy,
    /// An Application claims the child and reports it in its managed resources, by name.
    ManagedBy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryParent {
    pub relation: DeliveryParentRelation,
    pub object: DeliveryObjectRef,
    pub child: DeliveryObjectRef,
    /// Confirmed when the live parent has the UID the child names, or reports the child.
    pub confirmation: DeliveryClaimConfirmation,
    /// The child's reference to its parent first.
    pub evidence: Vec<DeliveryEvidence>,
    pub overwrite: DeliveryOverwrite,
    /// Generators the `ApplicationSet` declares. Argo CD does not record which element of them
    /// produced a child.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub generators: Vec<DeliveryGenerator>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeliveryOverwriteEffect {
    /// The parent resets the edit by itself.
    Resets,
    /// The edit lasts until the parent's next sync.
    ResetsOnSync,
    /// The parent is configured not to update an existing child.
    Keeps,
    /// The parent was not read, or is not confirmed to manage the child.
    Unknown,
}

/// What the parent's own configuration says about a direct edit to the child.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryOverwrite {
    pub effect: DeliveryOverwriteEffect,
    pub message: String,
    /// Fields of the child that the parent ignores or preserves, as the parent declares them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exceptions: Vec<String>,
    pub evidence: Vec<DeliveryEvidence>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryGenerator {
    /// The generator's key in the spec, such as `list`, `git` or `matrix`.
    pub kind: String,
    /// Its field shows the nesting, such as `spec.generators[0].matrix.generators[1].git`.
    pub evidence: DeliveryEvidence,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliverySourceRole {
    /// Index into the controller's `sources`, as in [`DeliveryRevision::source_index`].
    pub source_index: usize,
    /// False for a source that only holds files for the others.
    pub renders: bool,
    /// The name other sources use for this one, without the `$`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    /// Helm files this source reads from another one.
    pub values_from: Vec<DeliveryValuesFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryValuesFile {
    /// As declared, such as `$values/prod.yaml`. The rest is relative to that repository's root.
    pub file: String,
    /// The source that holds the file. Absent when no single source has that reference name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_index: Option<usize>,
    pub evidence: DeliveryEvidence,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryContainer {
    pub name: String,
    /// True for an init container, whose status is in `status.initContainerStatuses`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub init: bool,
    /// Image in the Pod spec. The container can still run another one after an in-place edit.
    pub image: String,
    /// Image the kubelet reports. Absent when it reports none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_image: Option<String>,
    /// Image digest the kubelet reports it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_id: Option<String>,
    pub ready: bool,
    /// Waiting or terminated reason, such as `ImagePullBackOff`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl DeliveryContainer {
    /// The field of its Pod that reports this container.
    #[must_use]
    pub fn status_field(&self) -> String {
        let list = if self.init {
            "initContainerStatuses"
        } else {
            "containerStatuses"
        };
        format!("status.{list}[{}]", self.name)
    }
}

/// Which template of its workload a Pod runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeliveryPodRevision {
    Current,
    /// Left from an earlier template, so it says nothing about the current rollout.
    Previous,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryPod {
    pub object: DeliveryObjectRef,
    pub ready: bool,
    /// Whether it runs the workload's current template. Absent when that is unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<DeliveryPodRevision>,
    pub containers: Vec<DeliveryContainer>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeliveryRollout {
    Complete,
    Progressing,
    Failed,
    Unknown,
}

/// Live observation of one workload and its Pods. Always [`DeliveryBasis::LiveObservation`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryWorkload {
    pub object: DeliveryObjectRef,
    /// Images in the workload's Pod template: what Kubernetes was last told to run.
    pub template_images: Vec<String>,
    /// Pods the workload controls by owner UID.
    pub pods: Vec<DeliveryPod>,
    pub pods_truncated: bool,
    pub rollout: DeliveryRollout,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryTrace {
    pub cluster: String,
    pub read_at: String,
    pub target: DeliveryObjectRef,
    pub identity: DeliveryIdentity,
    /// The target's owners up to the workload that carries the claims, by owner UID.
    pub owner_chain: Vec<DeliveryObjectRef>,
    pub state: DeliveryState,
    /// One sentence that states only what the evidence below establishes.
    pub summary: String,
    pub claims: Vec<DeliveryClaim>,
    /// More than one controller claims the same object.
    pub claims_conflict: bool,
    pub controllers: Vec<DeliveryController>,
    pub workloads: Vec<DeliveryWorkload>,
    pub gaps: Vec<DeliveryGap>,
}
