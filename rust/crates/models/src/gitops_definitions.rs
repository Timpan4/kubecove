//! Drafts and reviewed changes of Argo CD and Flux definitions (ADR 0051).
//!
//! Reading a definition, previewing a draft and exporting it never write. A reviewed direct change
//! or a retirement is a separate step that finishes as a [`PlanPreview`].

use super::{DeliveryProvider, PlanInputFile, PlanObjectRef, PlanPreview, PlanSelectedObject};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DefinitionStateRequest {
    pub cluster_context: String,
    pub target: PlanSelectedObject,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubeconfig_env_var: Option<String>,
}

/// A starting point for a new definition. Its placeholders are in angle brackets, and validation
/// reports each one that is left.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DefinitionTemplate {
    pub id: String,
    pub label: String,
    pub provider: DeliveryProvider,
    pub files: Vec<PlanInputFile>,
}

/// Where a definition is really changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DefinitionRouteKind {
    /// Nothing claims the object, so a reviewed direct change is possible.
    Direct,
    /// An `ApplicationSet` or another controller generates it. Edit the parent.
    Generated,
    /// A `GitOps` controller applies it from a source. Edit the source.
    SourceManaged,
    /// The owner could not be established, so no direct change is offered.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DefinitionRoute {
    pub kind: DefinitionRouteKind,
    /// A plain sentence that names where to make the change.
    pub message: String,
    /// The object to open instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<PlanObjectRef>,
    /// Repository and path of the durable source, without credentials.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

/// One live definition as the start of a draft.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DefinitionState {
    pub provider: DeliveryProvider,
    pub target: PlanSelectedObject,
    pub resource_version: String,
    pub route: DefinitionRoute,
    /// The live object without status and server fields. Empty when `unsupported_reason` is set.
    pub files: Vec<PlanInputFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unsupported_reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DefinitionRetirementMode {
    /// Remove the definition and what it delivered.
    Cascade,
    /// Remove the definition and keep what it delivered.
    Orphan,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum DefinitionIntent {
    /// Create or change the definitions in these files. All of them belong to one provider.
    Change { files: Vec<PlanInputFile> },
    Retire {
        target: PlanSelectedObject,
        mode: DefinitionRetirementMode,
    },
}

/// The same request asks for a preview and for a review of a direct change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DefinitionRequest {
    pub cluster_context: String,
    pub intent: DefinitionIntent,
    /// A connected Argo CD server that may run the generators (ADR 0013). Never chosen by Rust.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub argo_connection_id: Option<String>,
    /// Required with `argo_connection_id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubeconfig_env_var: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DefinitionReviewRequest {
    pub definition: DefinitionRequest,
    /// `target_digest` of the preview the user read. Another target set is refused.
    pub target_digest: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DefinitionIssueSeverity {
    /// The controller or its policy would refuse the draft. No direct change is offered.
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DefinitionIssue {
    pub severity: DefinitionIssueSeverity,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object: Option<PlanObjectRef>,
    /// Such as `spec.destination.namespace`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DefinitionEffect {
    Added,
    Changed,
    /// The object, and what it delivered, goes away.
    Removed,
    /// It would lose its definition, but a policy keeps it. `reason` names the policy.
    Preserved,
    /// The change does not reach it.
    Unchanged,
    /// The effect could not be established. Never show it as unchanged.
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DefinitionRelation {
    /// The definition in the draft itself.
    Definition,
    /// An Application that an `ApplicationSet` generates.
    Child,
    /// An object that takes content from a changed source, directly or through another one.
    Consumer,
    /// A live object that the definition delivered.
    Delivered,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DefinitionTarget {
    pub effect: DefinitionEffect,
    pub relation: DefinitionRelation,
    pub object: PlanObjectRef,
    /// Absent for an object that does not exist yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uid: Option<String>,
    /// Cluster and namespace now, such as `in-cluster / tenant-a`. Never a credential.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination: Option<String>,
    /// Set only when the change moves it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_destination: Option<String>,
    /// The rollout step of an `ApplicationSet`, or the dependency rank of a Flux object.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rollout_group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// What evaluated the generators of an `ApplicationSet`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DefinitionEvaluator {
    /// `KubeCove` evaluated static list generators itself.
    Local,
    /// The connected Argo CD server generated the Applications.
    ArgoServer,
    /// The generators need a capable server, and none was used. The target set is not known.
    NeedsServer,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DefinitionGeneration {
    pub evaluator: DefinitionEvaluator,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DefinitionBasis {
    /// Argo CD or Flux reports the difference.
    ControllerReported,
    /// `KubeCove` rendered it from the inputs in `inputs`.
    LocalRender,
    /// The API server answered a dry run. Controllers were not involved.
    ServerDryRun,
    /// Read from the live objects.
    ObservedLive,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DefinitionDifference {
    pub basis: DefinitionBasis,
    pub object: PlanObjectRef,
    /// Redacted YAML. Absent for a new object, and when `withheld_reason` is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_yaml: Option<String>,
    /// Redacted YAML. Absent for a removed object, and when `withheld_reason` is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_yaml: Option<String>,
    /// Why no exact patch is shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub withheld_reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DefinitionPartialKind {
    MissingDecryption,
    InaccessibleValues,
    MissingSubstitution,
    UndeclaredChartInput,
    UnsupportedPlugin,
    /// Generators, templates or content that only the controller or its server can evaluate.
    NeedsServer,
    /// Kubernetes denied or failed a read.
    Unreadable,
    /// A list was cut off.
    Truncated,
}

/// Something the preview could not compare.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DefinitionPartial {
    pub kind: DefinitionPartialKind,
    /// Names inputs and fields, never their values.
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object: Option<PlanObjectRef>,
}

/// One pinned input of the comparison: an artifact digest, renderer version, path, substitution
/// name or chart input.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DefinitionFact {
    pub label: String,
    pub value: String,
}

/// What one way of retiring does. Both ways are always compared.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DefinitionRetirementOutcome {
    pub mode: DefinitionRetirementMode,
    pub effect: String,
    /// Why this way is not offered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_reason: Option<String>,
    pub removed: Vec<PlanObjectRef>,
    pub retained: Vec<PlanObjectRef>,
    /// False when objects may be missing from both lists. `partial` says why.
    pub complete: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DefinitionRetirement {
    pub mode: DefinitionRetirementMode,
    /// Cascade first.
    pub outcomes: Vec<DefinitionRetirementOutcome>,
    pub finalizers: Vec<String>,
    /// The parent recreates the object after it is deleted, and how to stop that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub regeneration: Option<String>,
    /// Prune, deletion policy, Helm uninstall settings and shared source consumers.
    pub facts: Vec<DefinitionFact>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DefinitionPreview {
    pub provider: DeliveryProvider,
    pub cluster_context: String,
    /// SHA-256 over the normalized draft or retirement.
    pub input_digest: String,
    /// SHA-256 over the definitions, their live versions, every target and the pinned inputs.
    pub target_digest: String,
    pub issues: Vec<DefinitionIssue>,
    /// Definitions first, then children or consumers.
    pub targets: Vec<DefinitionTarget>,
    /// False when targets may be missing. Then no direct change is offered.
    pub targets_complete: bool,
    /// Set for an `ApplicationSet`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<DefinitionGeneration>,
    pub differences: Vec<DefinitionDifference>,
    pub inputs: Vec<DefinitionFact>,
    /// Anything here means the preview is partial.
    pub partial: Vec<DefinitionPartial>,
    /// Set for a retirement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retirement: Option<DefinitionRetirement>,
    /// What to do in order, such as reconciling a source before its consumers.
    pub steps: Vec<String>,
    /// The normalized draft to export, one definition per file. Empty for a retirement.
    pub files: Vec<PlanInputFile>,
    /// Why no direct change is offered. The draft can still be exported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direct_blocked_reason: Option<String>,
    /// The parent to open when a definition is generated or managed from a source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<DefinitionRoute>,
}

/// A fresh preview with the Plan that changes it. `start_plan` runs it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DefinitionReview {
    pub definition: DefinitionPreview,
    pub plan: PlanPreview,
}
