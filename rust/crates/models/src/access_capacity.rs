//! Access explanation, the capacity chain and grouped topology.
//!
//! An access explanation puts a fresh decision of the API server next to the RBAC objects that
//! were read. The objects are evidence. Only the decision says what is allowed.
//!
//! A capacity chain follows a Pod to its workload, autoscalers, quotas and nodes. Requests,
//! measured use and allocatable are different amounts, so each field names which one it holds.
//! Nothing here predicts placement. Evidence that could not be read is a [`DeliveryGap`], never
//! a zero or an empty list.

use crate::{
    AutoscalerStatus, CreationRefusal, DeclaredConstraint, DeliveryGap, DeliveryObjectRef,
    EffectiveRequest, NodeAmount, RbacAccessReviewResult, RbacAccessReviewTarget,
    RbacSubjectSummary, ReportedCondition, ReportedEvent, SchedulerReasons,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessExplanationRequest {
    pub cluster_context: String,
    /// The denied operation. The identity is always the one the context signs in as.
    pub target: RbacAccessReviewTarget,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubeconfig_env_var: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessExplanation {
    pub cluster: String,
    pub read_at: String,
    pub target: RbacAccessReviewTarget,
    /// `None` when the API server did not say who it sees. A gap says why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<AccessIdentity>,
    /// A fresh `SelfSubjectAccessReview`. `None` when it could not be made. A gap says why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<RbacAccessReviewResult>,
    /// One sentence that relates the decision to the observed RBAC objects.
    pub summary: String,
    /// Bindings that name the identity, those whose rule matches first, then the nearest misses.
    pub bindings: Vec<AccessBinding>,
    /// Further matching or nearly matching bindings that are not in `bindings`.
    pub omitted_bindings: usize,
    /// Roles whose rule matches, with no observed binding to the identity that applies here.
    pub unbound_roles: Vec<AccessRole>,
    pub omitted_roles: usize,
    pub gaps: Vec<DeliveryGap>,
}

/// The user the API server authenticated, from a `SelfSubjectReview`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessIdentity {
    pub username: String,
    pub groups: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessBinding {
    /// The `RoleBinding` or `ClusterRoleBinding`.
    pub binding: DeliveryObjectRef,
    /// The subjects of the binding that name the identity.
    pub subjects: Vec<RbacSubjectSummary>,
    /// The `Role` or `ClusterRole` it refers to.
    pub role: DeliveryObjectRef,
    pub evidence: AccessEvidence,
    /// The rule that matches or comes nearest. `None` when the role has none or was not read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<AccessRule>,
    /// Why the rule does not match. Empty for a match.
    pub differences: Vec<AccessDifference>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AccessEvidence {
    /// The rule and the scope of the binding match the operation.
    Matches,
    /// The rule or the scope misses the operation in the listed fields.
    Nearly,
    /// The role could not be read, so the binding may or may not match.
    RoleUnreadable,
    /// The binding names a role that does not exist.
    RoleMissing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessRole {
    pub role: DeliveryObjectRef,
    pub rule: AccessRule,
    /// Why a binding to the identity could exist unseen. Empty when every list that could hold
    /// one was read completely. Only then is the role known to be unbound here.
    #[serde(default)]
    pub binding_gaps: Vec<DeliveryGap>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessRule {
    pub verbs: Vec<String>,
    pub api_groups: Vec<String>,
    /// A subresource reads `pods/log`.
    pub resources: Vec<String>,
    pub resource_names: Vec<String>,
    pub non_resource_urls: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AccessField {
    Verb,
    ApiGroup,
    /// The resource with its subresource.
    Resource,
    ResourceName,
    /// The binding applies in another namespace, or the operation is cluster-wide.
    Namespace,
    NonResourceUrl,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessDifference {
    pub field: AccessField,
    /// What the operation needs. Empty for the core API group, and for no name or namespace.
    pub wanted: String,
    pub allowed: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapacityChainRequest {
    pub cluster_context: String,
    /// `Pod`, `Deployment`, `ReplicaSet`, `StatefulSet`, `DaemonSet` or `Job`.
    pub kind: String,
    pub name: String,
    pub namespace: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubeconfig_env_var: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapacityChain {
    pub cluster: String,
    pub read_at: String,
    /// The live object that was read, with its UID.
    pub object: DeliveryObjectRef,
    /// Controllers above the object by owner UID, nearest first. The last one is the workload.
    pub owners: Vec<DeliveryObjectRef>,
    /// What keeps the workload from its capacity, by the evidence below. Empty when none was seen.
    pub findings: Vec<CapacityFinding>,
    /// Pod counts of the workload. `None` for a Pod without a controller, or when not readable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pods: Option<CapacityPods>,
    /// The Pod that waits for a node: the opened one, or the workload's first by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<PendingPod>,
    /// Pods the API server refused to create.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creation: Option<CreationRefusal>,
    /// What one Pod requests, from its spec or the workload's template. Not measured use.
    pub requests: Vec<EffectiveRequest>,
    /// Constraints the Pod declares for its node.
    pub constraints: Vec<DeclaredConstraint>,
    /// `None` when no running Pod has a sample. A gap says why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measured: Option<MeasuredUse>,
    /// Autoscalers that target the workload. `None` when they were not read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autoscalers: Option<Vec<AutoscalerStatus>>,
    /// Every quota of the namespace. `None` when they were not read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quotas: Option<Vec<CapacityQuota>>,
    /// Every limit range of the namespace. `None` when they were not read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_ranges: Option<Vec<CapacityLimitRange>>,
    /// `None` when nodes were not read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nodes: Option<CapacityNodes>,
    /// KEDA and Karpenter, in that order.
    pub providers: Vec<CapacityProvider>,
    pub gaps: Vec<DeliveryGap>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CapacityFindingKind {
    /// A quota refused a Pod, or has too little left for one more.
    QuotaExhausted,
    /// An autoscaler has no value for a metric it needs.
    MissingMetric,
    /// The Pod declares a constraint that no node satisfies.
    UnsatisfiedConstraint,
    /// No node has enough allocatable left after requests.
    InsufficientRoom,
    /// An autoscaler wants more replicas than its maximum allows.
    AtMaximum,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapacityFinding {
    pub kind: CapacityFindingKind,
    /// A sentence about the present state. It never says where a Pod can go.
    pub summary: String,
    /// The object the evidence was read from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object: Option<DeliveryObjectRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapacityPods {
    /// Replicas the controller wants. `None` when its kind declares no count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desired: Option<i32>,
    pub running: usize,
    /// Pending Pods without a node.
    pub waiting: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingPod {
    pub object: DeliveryObjectRef,
    /// The `PodScheduled` condition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<ReportedCondition>,
    /// `FailedScheduling` Events, newest first.
    pub events: Vec<ReportedEvent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasons: Option<SchedulerReasons>,
}

/// Samples of the metrics API for the workload's running Pods, next to what those Pods request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeasuredUse {
    /// Running Pods with a sample. The amounts add up only these.
    pub pods: usize,
    /// The oldest sample.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sampled_at: Option<String>,
    pub amounts: Vec<MeasuredAmount>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeasuredAmount {
    pub resource: String,
    pub used: String,
    /// `None` when the Pods request none of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapacityQuota {
    pub object: DeliveryObjectRef,
    /// Scopes that limit which Pods the quota counts. It may not count this one.
    pub scopes: Vec<String>,
    pub limits: Vec<CapacityQuotaLimit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapacityQuotaLimit {
    pub resource: String,
    /// `status.used`. `None` when the quota does not report it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used: Option<String>,
    /// `status.hard`, the limit being enforced.
    pub hard: String,
    /// What one more Pod of the workload counts. `None` for a resource Pods do not count toward.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per_pod: Option<String>,
    /// One more Pod does not fit. Always false while an amount is unknown.
    pub short: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapacityLimitRange {
    pub object: DeliveryObjectRef,
    pub limits: Vec<LimitRangeAmount>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LimitRangeAmount {
    /// `Container`, `Pod` or `PersistentVolumeClaim`.
    pub applies_to: String,
    pub resource: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_request: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_limit: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapacityNodes {
    pub read: usize,
    /// `None` when Pods in every namespace were not readable, or not all were read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pods_read: Option<usize>,
    /// The first nodes, those with the fewest known obstacles first.
    pub nodes: Vec<CapacityNode>,
    /// Declared constraints that `KubeCove` does not compare with nodes, such as topology spread.
    pub not_compared: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapacityNode {
    pub name: String,
    pub amounts: Vec<NodeAmount>,
    /// Known constraints the Pod does not meet here. An empty list does not promise a place.
    pub obstacles: Vec<NodeObstacle>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NodeObstacleKind {
    Cordoned,
    Taint,
    NodeSelector,
    NodeAffinity,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeObstacle {
    pub kind: NodeObstacleKind,
    /// The taint, selector or affinity term as written. Empty for a cordoned node.
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CapacityProviderKind {
    Keda,
    Karpenter,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CapacityProviderState {
    /// Discovery serves none of its kinds.
    NotInstalled,
    /// At least one of its kinds was read. `objects` can be empty.
    Read,
    /// Discovery or every read failed. A gap says why.
    Unreadable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapacityProvider {
    pub provider: CapacityProviderKind,
    pub state: CapacityProviderState,
    pub objects: Vec<CapacityProviderObject>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapacityProviderObject {
    pub object: DeliveryObjectRef,
    /// How it relates to the workload or its nodes, such as `Targets this workload`.
    pub relation: String,
    /// Plain spec and status values. Trigger metadata is left out, because it can hold secrets.
    pub facts: Vec<CapacityFact>,
    /// Conditions that are not in their good state.
    pub conditions: Vec<ReportedCondition>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapacityFact {
    pub label: String,
    pub value: String,
}
