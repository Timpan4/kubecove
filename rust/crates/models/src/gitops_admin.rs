//! Argo CD and Flux administration (ADR 0054).
//!
//! Shared failures are open to everyone and name only objects the user may read. The inventories
//! need the permission in [`GitOpsAdminAccess`]: a user who may only read Applications gets an
//! empty inventory and no action. Nothing here carries a credential or says whether one is set.

use super::{DeliveryObjectRef, GitOpsProvider, GitOpsProviderState, GitOpsReadGap};
use serde::{Deserialize, Serialize};

// Shared failures

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GitOpsCauseKind {
    /// A controller that is not running. Its objects wait, and may not have failed.
    Controller,
    /// A cluster that Argo CD deploys to.
    Destination,
    /// A repository Argo CD reads, by its address.
    Repository,
    /// One Flux source object.
    Source,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitOpsFailureCause {
    pub provider: GitOpsProvider,
    pub kind: GitOpsCauseKind,
    /// The address without credentials, the destination, or `Kind namespace/name`.
    pub label: String,
    /// The Flux source or the controller workload. Set only when the user may read it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object: Option<DeliveryObjectRef>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GitOpsAffectedState {
    /// The object itself reports this failure.
    Failing,
    /// The object does not report this failure, but gets nothing new until the cause is gone.
    Waiting,
}

/// An Application, `ApplicationSet`, Kustomization or `HelmRelease` that the user may read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitOpsAffectedConsumer {
    pub object: DeliveryObjectRef,
    /// The Argo CD project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub state: GitOpsAffectedState,
    /// What the object's own controller reported, without credentials.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
    /// The object it waits for, when the failure reaches it through a dependency.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<DeliveryObjectRef>,
}

/// Objects that exist or may exist and that the user may not read. Never names one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitOpsHiddenObjects {
    /// Absent when Kubernetes gives no number, which is the usual case after a denied list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<usize>,
    /// One sentence, such as `2 more consumers are in namespaces you may not read.`
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitOpsFailureGroup {
    /// Stable for one cause between reads.
    pub id: String,
    pub cause: GitOpsFailureCause,
    /// What failed, in one sentence, without credentials.
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
    pub affected: Vec<GitOpsAffectedConsumer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden: Option<GitOpsHiddenObjects>,
}

/// A failure that belongs to one object, such as a bad manifest or an unhealthy workload. It stays
/// listed while a controller group also holds the object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitOpsIndependentFailure {
    pub provider: GitOpsProvider,
    pub object: DeliveryObjectRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitOpsSharedFailures {
    pub cluster: String,
    pub read_at: String,
    /// Controllers first, then the most affected.
    pub groups: Vec<GitOpsFailureGroup>,
    pub independent: Vec<GitOpsIndependentFailure>,
    /// False when a consumer may be missing. `read_gaps` then says why.
    pub complete: bool,
    pub read_gaps: Vec<GitOpsReadGap>,
}

// Administrative inventory

/// Whether this user may see the administration of one provider. Reading Applications,
/// Kustomizations or `HelmReleases` never grants it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitOpsAdminAccess {
    pub allowed: bool,
    /// What the user needs, such as `list secrets in argocd`.
    pub required_permission: String,
    /// One sentence when `allowed` is false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GitOpsConnectionState {
    /// An object that uses it reports a successful read, and none reports a failure.
    Working,
    Failing,
    /// No object that uses it reports either.
    NotReported,
}

/// What the objects that use a repository or destination report. `KubeCove` does not connect to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitOpsConnectionHealth {
    pub state: GitOpsConnectionState,
    /// One sentence on what `state` rests on, without credentials.
    pub detail: String,
}

/// Everything readable that uses one repository, destination, project or source.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitOpsDependents {
    pub objects: Vec<DeliveryObjectRef>,
    /// Set when more may exist. An empty list alone then never means that nothing uses it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden: Option<GitOpsHiddenObjects>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ArgoRepositoryRole {
    Repository,
    /// A URL prefix whose credentials other repositories use.
    CredentialTemplate,
    /// Applications use it, and no Secret registers it.
    Unregistered,
}

/// Rust reads only `name`, `url` and `type` from the Secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArgoAdminRepository {
    /// The Secret that registers it. Absent for `Unregistered`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object: Option<DeliveryObjectRef>,
    pub role: ArgoRepositoryRole,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Without credentials.
    pub url: String,
    /// `git`, `helm` or `oci`.
    pub repository_type: String,
    /// The controller that owns the Secret and can overwrite a change, such as an `ExternalSecret`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed_by: Option<DeliveryObjectRef>,
    pub connection: GitOpsConnectionHealth,
    pub dependents: GitOpsDependents,
}

/// Rust reads only `name` and `server` from the Secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArgoAdminDestination {
    /// Absent for the cluster Argo CD runs in, and for one that Applications use and no Secret
    /// registers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object: Option<DeliveryObjectRef>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    /// False when Applications name a destination that is not registered, such as a removed one.
    pub registered: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed_by: Option<DeliveryObjectRef>,
    pub connection: GitOpsConnectionHealth,
    pub dependents: GitOpsDependents,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArgoProjectRole {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub policies: Vec<String>,
    /// SSO groups bound to the role.
    pub groups: Vec<String>,
    /// Issued JWTs. The object holds only their IDs and times.
    pub tokens: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArgoOrphanMonitoring {
    pub enabled: bool,
    /// Whether an orphan adds a warning to the Application.
    pub warns: bool,
    pub ignored: usize,
    /// Readable Applications of the project that report orphaned resources.
    pub reporting: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArgoProjectDestination {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub namespace: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArgoAdminProject {
    pub object: DeliveryObjectRef,
    /// An edit sends it back, so that it only replaces what the user saw.
    pub resource_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Without users, passwords and queries.
    pub source_repos: Vec<String>,
    pub destinations: Vec<ArgoProjectDestination>,
    pub roles: Vec<ArgoProjectRole>,
    pub orphans: ArgoOrphanMonitoring,
    pub dependents: GitOpsDependents,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GitOpsConfigurationState {
    Configured,
    NotConfigured,
    /// The `ConfigMap` could not be read. Never show it as not configured.
    Unreadable,
}

/// From `argocd-cm` and `argocd-rbac-cm`. Carries types only, never an issuer secret or connector
/// configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArgoSignIn {
    pub state: GitOpsConfigurationState,
    /// `OIDC`, or `Dex: github` for each connector type.
    pub types: Vec<String>,
    /// Whether the built-in admin account can sign in. Argo CD allows it unless told otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admin_enabled: Option<bool>,
    /// The role of a signed-in user without another one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_role: Option<String>,
}

/// From the keys of `argocd-notifications-cm`. Its values can hold tokens and are not returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArgoNotifications {
    pub state: GitOpsConfigurationState,
    pub services: Vec<String>,
    pub triggers: Vec<String>,
    pub templates: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArgoAdminInstance {
    pub namespace: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    /// The version its application controller reports.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Access differs per instance, because each has its own namespace.
    pub access: GitOpsAdminAccess,
    /// Everything below is empty when `access` is not allowed.
    pub repositories: Vec<ArgoAdminRepository>,
    pub destinations: Vec<ArgoAdminDestination>,
    pub projects: Vec<ArgoAdminProject>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sign_in: Option<ArgoSignIn>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notifications: Option<ArgoNotifications>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArgoAdminInventory {
    pub cluster: String,
    pub read_at: String,
    /// The controller panel's verdict. `NotInstalled` is the only claim of absence.
    pub state: GitOpsProviderState,
    pub instances: Vec<ArgoAdminInstance>,
    pub read_gaps: Vec<GitOpsReadGap>,
}

/// One Flux controller and the flags that set tenant boundaries. `None` means that its workload
/// could not be read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FluxAdminController {
    pub component: String,
    pub namespace: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// `--no-cross-namespace-refs`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cross_namespace_refs_blocked: Option<bool>,
    /// `--default-service-account`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_service_account: Option<String>,
}

/// The last finished reconciliation of one object that is late, slow or both.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FluxReconciliationLatency {
    pub object: DeliveryObjectRef,
    /// `spec.interval`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interval: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_reconciled_at: Option<String>,
    /// How long the last one took. Flux before 2.7 does not report it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<String>,
    /// No reconciliation finished within twice the interval.
    pub overdue: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FluxSourceFailure {
    pub object: DeliveryObjectRef,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
    pub dependents: GitOpsDependents,
}

/// Whose permissions the Flux objects of a namespace apply with. None of these says that the
/// namespace is isolated: `KubeCove` does not check what a service account may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FluxTenantIdentity {
    /// Every object applies as a service account of its own namespace.
    OwnAccounts,
    /// At least one object applies with the permissions of its controller.
    Controller,
    NotKnown,
}

/// One namespace with Flux objects, and the identity they apply with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FluxTenantBoundary {
    pub namespace: String,
    pub objects: usize,
    pub identity: FluxTenantIdentity,
    /// What `identity` rests on, and what was not checked.
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FluxCrossNamespaceReference {
    pub object: DeliveryObjectRef,
    pub target: DeliveryObjectRef,
    /// Such as `spec.sourceRef`.
    pub field: String,
    /// The controller's flag stops it. `None` when the flag could not be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FluxImpersonation {
    pub namespace: String,
    pub service_account: String,
    /// `None` when service accounts could not be read, or the target is another cluster.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exists: Option<bool>,
    /// From the controller's default, not from the object's spec.
    pub defaulted: bool,
    pub objects: Vec<DeliveryObjectRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FluxInstanceSummary {
    pub object: DeliveryObjectRef,
    /// `spec.distribution.version`, which can be a range.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied_revision: Option<String>,
    pub components: Vec<String>,
    /// The repository it syncs, without credentials.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FluxResourceSetSummary {
    pub object: DeliveryObjectRef,
    /// `ResourceSetInputProviders` it reads.
    pub input_providers: Vec<DeliveryObjectRef>,
    /// Inputs written in the `ResourceSet` itself. Their values are not returned.
    pub inline_inputs: usize,
    /// From `status.inventory`.
    pub generated: Vec<DeliveryObjectRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FluxOperatorInventory {
    pub instances: Vec<FluxInstanceSummary>,
    pub resource_sets: Vec<FluxResourceSetSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FluxAdminInventory {
    pub cluster: String,
    pub read_at: String,
    /// The controller panel's verdict. `NotInstalled` is the only claim of absence.
    pub state: GitOpsProviderState,
    pub access: GitOpsAdminAccess,
    /// Everything below is empty when `access` is not allowed.
    pub controllers: Vec<FluxAdminController>,
    pub missing_kinds: Vec<String>,
    pub unknown_kinds: Vec<String>,
    /// The slowest and the overdue ones first.
    pub latency: Vec<FluxReconciliationLatency>,
    pub source_failures: Vec<FluxSourceFailure>,
    pub tenants: Vec<FluxTenantBoundary>,
    pub cross_namespace: Vec<FluxCrossNamespaceReference>,
    pub impersonation: Vec<FluxImpersonation>,
    /// Absent when the cluster does not serve the Flux Operator kinds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operator: Option<FluxOperatorInventory>,
    pub read_gaps: Vec<GitOpsReadGap>,
}

// Administrative writes. They can be removed without touching anything above.

/// Names a credential the backend reads itself. No client sends or receives a value. A review holds
/// this reference, never the value: Rust reads it for the one confirmed write and drops it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "source",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum GitOpsCredentialReference {
    /// A Secret in the Argo CD namespace, such as one an external secret store writes.
    Secret { name: String, uid: String },
}

/// One reviewed object. The UID binds the selection, so a replaced object is refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GitOpsAdminTarget {
    pub name: String,
    pub uid: String,
}

/// The project fields `KubeCove` edits. Roles, windows and signature keys keep their live values.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArgoProjectSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// An entry that reads as the inventory showed it keeps its live value, with the user or
    /// password that the inventory hides.
    pub source_repos: Vec<String>,
    pub destinations: Vec<ArgoProjectDestination>,
    /// Absent turns orphan monitoring off. `true` also adds warnings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orphan_warnings: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum GitOpsAdminChange {
    RegisterRepository {
        name: String,
        /// Refused when it holds a user, password or query.
        url: String,
        /// `git`, `helm` or `oci`.
        repository_type: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        credential: Option<GitOpsCredentialReference>,
    },
    RegisterDestination {
        name: String,
        server: String,
        credential: GitOpsCredentialReference,
    },
    CreateProject {
        name: String,
        settings: ArgoProjectSettings,
    },
    EditProject {
        target: GitOpsAdminTarget,
        /// From the inventory that the settings start from. Another one is refused.
        resource_version: String,
        settings: ArgoProjectSettings,
    },
    RotateRepositoryCredential {
        target: GitOpsAdminTarget,
        credential: GitOpsCredentialReference,
    },
    RotateDestinationCredential {
        target: GitOpsAdminTarget,
        credential: GitOpsCredentialReference,
    },
    RemoveRepository {
        target: GitOpsAdminTarget,
    },
    RemoveDestination {
        target: GitOpsAdminTarget,
    },
    RemoveProject {
        target: GitOpsAdminTarget,
    },
}

/// Answered with a `PlanPreview` of kind `GitOpsAdministration`, which `start_plan` confirms. Its
/// notices name what uses the object before a removal or a credential rotation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitOpsAdminRequest {
    pub cluster_context: String,
    /// The namespace of the Argo CD instance.
    pub namespace: String,
    pub change: GitOpsAdminChange,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubeconfig_env_var: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FluxExportPurpose {
    Bootstrap,
    Upgrade,
    Recovery,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FluxAdminExportRequest {
    pub cluster_context: String,
    pub purpose: FluxExportPurpose,
    /// Such as `2.7.5`. Required for an upgrade. `KubeCove` does not look versions up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubeconfig_env_var: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FluxExportFile {
    /// Relative to the owning repository, with `/`.
    pub path: String,
    /// Holds no Secret. A required one is named in `steps`.
    pub content: String,
}

/// A change for the owning repository. `KubeCove` never applies or pushes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FluxAdminExport {
    pub purpose: FluxExportPurpose,
    /// The repository to change, without credentials. Absent when no source names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    pub files: Vec<FluxExportFile>,
    /// What a person does with the files, in order.
    pub steps: Vec<String>,
    pub notices: Vec<String>,
}
