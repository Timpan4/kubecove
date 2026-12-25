//! Reviewed Helm release operations and chart sources (ADR 0050).
//!
//! The client names a release, an operation, a chart that Rust already holds and the values the
//! user wrote. Rust renders, reviews, writes the release record and applies the objects. A values
//! document can hold credentials, so nothing here derives `Debug` over one.

use super::{PlanItem, PlanItemOutcome, PlanItemOutcomeState, PlanObjectRef, PlanRunState};
use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HelmOperationKind {
    Install,
    Upgrade,
    Rollback,
    Uninstall,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HelmOperationTarget {
    pub cluster_context: String,
    pub namespace: String,
    pub name: String,
}

/// `Secret` or `ConfigMap`, as in `HelmReleaseSummary`. A new release always uses a Secret.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum HelmStorageKind {
    #[default]
    Secret,
    ConfigMap,
}

// State.

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HelmOperationStateRequest {
    pub target: HelmOperationTarget,
    #[serde(default)]
    pub storage_kind: HelmStorageKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubeconfig_env_var: Option<String>,
}

/// The status in the latest release record. It says nothing about the health of the workloads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HelmReleaseCondition {
    /// No record exists.
    NotInstalled,
    Deployed,
    Failed,
    PendingInstall,
    PendingUpgrade,
    PendingRollback,
    Uninstalling,
    /// Uninstalled with its history kept.
    Uninstalled,
    Superseded,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelmReleaseRevision {
    pub revision: i32,
    pub status: HelmReleaseCondition,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chart: Option<HelmChartIdentity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Why this revision cannot be rolled back to, such as an unreadable record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rollback_blocked_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelmChartIdentity {
    pub name: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_version: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HelmOwnerController {
    ArgoCd,
    Flux,
}

/// A `GitOps` object that manages the release or its objects. It can overwrite a direct change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelmReleaseOwner {
    pub controller: HelmOwnerController,
    pub object: PlanObjectRef,
    /// What a direct change meets, in one sentence.
    pub message: String,
    /// Where a lasting change belongs, such as the chart and values references of a `HelmRelease`.
    pub durable_source: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelmOperationAvailability {
    pub operation: HelmOperationKind,
    pub available: bool,
    /// Why the release state, the permissions or the engine rule it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_reason: Option<String>,
}

/// The renderer. It also reads stored manifests as Helm does, so only an uninstall works without it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelmEngineStatus {
    pub available: bool,
    /// The Helm version it is built from, such as `v4.3.3`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub helm_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// One value the user supplied for the current revision. Chart defaults are not listed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelmValue {
    /// Such as `image.tag` or `ingress.hosts[0]`.
    pub path: String,
    /// JSON for a number, a boolean, a list or null. Plain text for a string. Absent when redacted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    pub redacted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelmOperationState {
    pub target: HelmOperationTarget,
    pub storage_kind: HelmStorageKind,
    pub status: HelmReleaseCondition,
    /// What the status means for the next operation, such as an unfinished upgrade.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_message: Option<String>,
    /// Absent when no record exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_revision: Option<i32>,
    /// Newest first.
    pub revisions: Vec<HelmReleaseRevision>,
    pub values: Vec<HelmValue>,
    pub owners: Vec<HelmReleaseOwner>,
    /// Owner evidence that could not be read. An empty `owners` is then not proof.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owners_gap: Option<String>,
    /// In display order.
    pub operations: Vec<HelmOperationAvailability>,
    pub engine: HelmEngineStatus,
}

// Review.

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HelmValuesMode {
    /// The current user-supplied values stay and the document wins over them. Helm calls this
    /// `--reset-then-reuse-values`.
    #[default]
    Merge,
    /// The document replaces every user-supplied value.
    Replace,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "operation",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum HelmOperationIntent {
    Install {
        /// SHA-256 of a chart that this session holds (`HelmChartDetails::digest`).
        chart_digest: String,
        #[serde(default)]
        values_yaml: String,
        #[serde(default)]
        create_namespace: bool,
    },
    Upgrade {
        chart_digest: String,
        #[serde(default)]
        values_yaml: String,
        #[serde(default)]
        values_mode: HelmValuesMode,
        /// The revision the user is looking at. Another current revision is refused.
        expected_revision: i32,
    },
    Rollback {
        to_revision: i32,
        expected_revision: i32,
    },
    Uninstall {
        expected_revision: i32,
        #[serde(default)]
        keep_history: bool,
    },
}

impl HelmOperationIntent {
    pub fn kind(&self) -> HelmOperationKind {
        match self {
            Self::Install { .. } => HelmOperationKind::Install,
            Self::Upgrade { .. } => HelmOperationKind::Upgrade,
            Self::Rollback { .. } => HelmOperationKind::Rollback,
            Self::Uninstall { .. } => HelmOperationKind::Uninstall,
        }
    }
}

impl fmt::Debug for HelmOperationIntent {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("HelmOperationIntent")
            .field("operation", &self.kind())
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelmOperationRequest {
    pub target: HelmOperationTarget,
    #[serde(default)]
    pub storage_kind: HelmStorageKind,
    pub intent: HelmOperationIntent,
    /// Leaves every hook out, as `--no-hooks` does.
    #[serde(default)]
    pub skip_hooks: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubeconfig_env_var: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HelmValueChangeKind {
    Added,
    Changed,
    Removed,
}

/// A change of one user-supplied value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelmValueChange {
    pub path: String,
    pub change: HelmValueChangeKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    /// The value is sensitive or ends up in a rendered Secret, so both sides are withheld.
    pub redacted: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HelmHookEvent {
    PreInstall,
    PostInstall,
    PreUpgrade,
    PostUpgrade,
    PreRollback,
    PostRollback,
    PreDelete,
    PostDelete,
}

/// A hook that this operation runs. What its containers do is unknown before they run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelmHookEffect {
    /// Stable inside one review. [`HelmHookOutcome::id`] refers to it.
    pub id: String,
    pub event: HelmHookEvent,
    pub target: PlanObjectRef,
    pub weight: i32,
    /// Every deletion that its policies can cause, also of an existing object of the release.
    pub cleanup: String,
    pub effect: String,
    /// The redacted manifest.
    pub manifest_yaml: String,
    /// Why Kubernetes would refuse it. The review is then blocked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HelmCrdState {
    /// An install creates it before everything else.
    Create,
    /// It exists. Helm never changes or deletes a CRD of a chart's `crds` directory.
    Kept,
    /// The chart has another version than the cluster, and it stays as it is.
    Differs,
    /// The chart needs it, and this operation does not create it, such as in an upgrade.
    Missing,
    Unavailable,
}

/// A CRD from the chart's `crds` directory. A CRD in `templates` is an ordinary item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelmCrdEffect {
    pub id: String,
    pub name: String,
    pub state: HelmCrdState,
    pub effect: String,
}

/// An object that a template read with `lookup` while it rendered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelmTemplateLookup {
    pub api_version: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    /// Absent for a list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub found: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HelmSchemaState {
    Passed,
    /// `HelmOperationPreview::schema_message` names the values.
    Failed,
    /// The chart has no `values.schema.json`, so the values were not checked.
    Absent,
    /// The operation renders nothing.
    NotApplicable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelmOperationPreview {
    /// Absent when nothing can be confirmed. `blocked_reason` then says why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_reason: Option<String>,
    pub target: HelmOperationTarget,
    pub operation: HelmOperationKind,
    /// What confirming does, in one or two sentences.
    pub effect: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_revision: Option<i32>,
    /// The revision this operation records. Absent for an uninstall.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_revision: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chart_before: Option<HelmChartIdentity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chart_after: Option<HelmChartIdentity>,
    /// SHA-256 of the chart archive. Set for an install and an upgrade.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chart_digest: Option<String>,
    /// Session-keyed digest of the resulting user-supplied values. It is not a plain hash, because
    /// a plain hash of a short secret can be guessed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub values_digest: Option<String>,
    pub owners: Vec<HelmReleaseOwner>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owners_gap: Option<String>,
    pub values: Vec<HelmValueChange>,
    pub schema: HelmSchemaState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_message: Option<String>,
    /// Declared in `Chart.yaml` and not packaged. `KubeCove` does not fetch them.
    pub missing_dependencies: Vec<HelmChartDependency>,
    /// The objects of the release manifest, in execution order. Hooks and CRDs are not in here.
    pub items: Vec<PlanItem>,
    /// In the order they run.
    pub hooks: Vec<HelmHookEffect>,
    pub crds: Vec<HelmCrdEffect>,
    pub lookups: Vec<HelmTemplateLookup>,
    /// Facts to read before confirming, most important first.
    pub notices: Vec<String>,
}

// Run.

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HelmOperationConfirmation {
    pub review_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HelmOperationRunRequest {
    pub run_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelmHookOutcome {
    pub id: String,
    pub event: HelmHookEvent,
    pub target: PlanObjectRef,
    /// `applied` means that a Job or Pod completed, and that another kind was created.
    pub state: PlanItemOutcomeState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelmCrdOutcome {
    pub id: String,
    pub name: String,
    pub state: PlanItemOutcomeState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// The write of the release record, which is separate from the objects.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelmRecordOutcome {
    /// Absent once an uninstall removed the history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<i32>,
    /// The status that was last stored.
    pub status: HelmReleaseCondition,
    pub state: PlanItemOutcomeState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// The backend session owns the run. A client that reconnects reads it again and never starts it
/// again. It is not atomic, and a failed run is not rolled back by itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelmOperationRun {
    pub run_id: String,
    pub target: HelmOperationTarget,
    pub operation: HelmOperationKind,
    pub state: PlanRunState,
    /// What the run shows so far. `completed` says that Kubernetes accepted the writes, not that a
    /// workload is healthy.
    pub message: String,
    pub record: HelmRecordOutcome,
    pub items: Vec<PlanItemOutcome>,
    pub hooks: Vec<HelmHookOutcome>,
    pub crds: Vec<HelmCrdOutcome>,
    pub started_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
}

// Chart sources.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HelmChartSourceKind {
    /// An `index.yaml` below an `https://` address.
    Repository,
    /// An `oci://` address. It has no chart list, so the user names the chart.
    Registry,
}

/// A source the user approved in this session. Nothing is fetched until the user asks for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelmChartSource {
    pub id: String,
    pub name: String,
    pub kind: HelmChartSourceKind,
    /// Without credentials, query and fragment.
    pub url: String,
    pub has_credentials: bool,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HelmChartSourceApproval {
    pub name: String,
    /// The scheme decides the kind. An address with credentials in it is refused.
    pub url: String,
    /// Held in the session's memory, sent only to this source's origin and never returned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
}

impl fmt::Debug for HelmChartSourceApproval {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("HelmChartSourceApproval")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HelmChartSourceRequest {
    pub source_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HelmChartSearchRequest {
    pub source_id: String,
    #[serde(default)]
    pub query: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelmChartSearchResult {
    pub charts: Vec<HelmChartSummary>,
    pub total: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelmChartSummary {
    pub name: String,
    pub latest_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub deprecated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HelmChartVersionsRequest {
    pub source_id: String,
    pub chart: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelmChartVersion {
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    pub deprecated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HelmChartFetchRequest {
    pub source_id: String,
    pub chart: String,
    pub version: String,
}

/// A packaged chart (`.tgz`) the user picked, in base64.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HelmChartFile {
    pub file_name: String,
    pub content: String,
}

impl fmt::Debug for HelmChartFile {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("HelmChartFile")
            .field("file_name", &self.file_name)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelmChartDependency {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    pub missing: bool,
}

/// A chart the session holds. The digest pins it for the review and the execution.
#[expect(
    clippy::struct_excessive_bools,
    reason = "each one is a separate fact about the chart"
)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelmChartDetails {
    /// SHA-256 of the archive in lowercase hex.
    pub digest: String,
    /// Such as `oci://ghcr.io/stefanprodan/charts/podinfo` or the picked file's name.
    pub origin: String,
    /// True when the source published a digest and it matched.
    pub digest_verified: bool,
    pub chart: HelmChartIdentity,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kube_version: Option<String>,
    pub deprecated: bool,
    /// The chart's own `values.yaml` with its comments.
    pub default_values_yaml: String,
    pub has_schema: bool,
    pub dependencies: Vec<HelmChartDependency>,
    /// Files of the `crds` directory.
    pub crds: Vec<String>,
    /// A template calls `lookup`, so rendering reads the cluster with the user's permissions.
    pub uses_lookup: bool,
}
