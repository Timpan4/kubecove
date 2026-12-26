//! Fleet comparison, API compatibility and certificate expiry (ADR 0055).
//!
//! Each report describes one context. No type here names several contexts as a target, and every
//! object carries the context it was read from, so equal names in two contexts stay two objects.

mod compare;

pub use compare::{FleetDifference, FleetDifferenceState, FleetDifferenceTopic, compare_fleet};

use crate::DeliveryObjectRef;
use serde::{Deserialize, Serialize};

/// Certificates that end within this many days are reported as expiring.
pub const FLEET_EXPIRY_WARNING_DAYS: i64 = 30;

/// One group of reads. Its known count and what is missing from it are separate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FleetArea {
    Version,
    /// Deployments, `StatefulSets` and `DaemonSets`, which add-ons are recognized from.
    Workloads,
    Nodes,
    /// Pod requests against node allocatable.
    Requests,
    /// cert-manager Certificates.
    Certificates,
    /// `caBundle` of admission webhooks and aggregated APIs.
    CaBundles,
    /// `tls.crt` of TLS Secrets, read only when asked for.
    TlsSecrets,
    /// API discovery.
    Apis,
    /// Objects of the kinds in the bundled table.
    ApiObjects,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FleetCoverageState {
    Complete,
    /// Some reads answered. `known` counts only those.
    Partial,
    /// Nothing answered, so `known` is absent. It is never zero.
    Unavailable,
    /// The user did not ask for this read.
    NotRequested,
    /// The API server does not serve the kind.
    NotInstalled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FleetCoverage {
    pub area: FleetArea,
    pub state: FleetCoverageState,
    /// Objects that were read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub known: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FleetGapReason {
    Denied,
    /// The API server did not answer.
    Unreachable,
    Failed,
    /// More objects exist than one read returns.
    Truncated,
    /// The answer holds a value that could not be parsed.
    Unreadable,
}

/// One read that is missing from a report, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FleetGap {
    pub area: FleetArea,
    /// The verb and resource, such as `list deployments.apps`.
    pub permission: String,
    /// Absent means the whole context.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    pub reason: FleetGapReason,
    /// One sentence without server text, which can quote other data.
    pub message: String,
}

/// Who manages an object, from its own labels and annotations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FleetOwner {
    /// `Application`, `Kustomization`, `HelmRelease` or `Helm release`.
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FleetVersion {
    /// As the API server reports it, such as `v1.34.2+k3s1`.
    pub git_version: String,
    /// `1.34`. Absent when the version has another shape.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minor: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FleetWorkloadState {
    Available,
    Unavailable,
    ScaledToZero,
    /// The status does not describe the current spec yet.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FleetWorkload {
    pub object: DeliveryObjectRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<FleetOwner>,
    /// Available replicas.
    pub available: i32,
    pub desired: i32,
    pub state: FleetWorkloadState,
}

/// Where an add-on version came from, or why there is none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FleetVersionSource {
    ImageTag,
    VersionLabel,
    /// The image is pinned by digest and no label names a version.
    DigestOnly,
    Unavailable,
}

/// One workload of a well-known add-on. Several workloads can share `id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FleetAddOn {
    /// Stable across contexts, such as `cert-manager`.
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub version_source: FleetVersionSource,
    pub workload: FleetWorkload,
}

/// The replicas of the workloads that were read. `FleetArea::Workloads` says what is missing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FleetWorkloadCounts {
    pub available: usize,
    pub unavailable: usize,
    pub scaled_to_zero: usize,
    pub unknown: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FleetVersionCount {
    pub version: String,
    pub count: usize,
}

/// One resource, summed over every Node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FleetNodeResource {
    /// `cpu` or `memory`.
    pub resource: String,
    pub allocatable: String,
    /// What Pods request, not what they use. Absent when not every Pod could be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_percent: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FleetNodes {
    pub total: usize,
    pub ready: usize,
    pub cordoned: usize,
    /// Nodes that report memory, disk or PID pressure.
    pub under_pressure: usize,
    pub kubelet_versions: Vec<FleetVersionCount>,
    pub resources: Vec<FleetNodeResource>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FleetCertificateSource {
    /// `status.notAfter` of a cert-manager Certificate.
    CertManager,
    CaBundle,
    TlsSecret,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FleetCertificateState {
    Valid,
    /// Ends within [`FLEET_EXPIRY_WARNING_DAYS`], and cert-manager does not plan to renew it first.
    Expiring,
    Expired,
    /// The object was read and gives no date.
    Unreadable,
}

/// When a certificate ends. No certificate bytes, subject or key leave the backend.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FleetCertificate {
    pub source: FleetCertificateSource,
    pub object: DeliveryObjectRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<FleetOwner>,
    /// The webhook in the object, when it has several.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    /// RFC 3339. A TLS Secret ends with the first certificate of its chain, and a `caBundle` with
    /// its last, because any certificate in a bundle can still verify the server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_after: Option<String>,
    /// Whole days from the read, negative after the end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub days_left: Option<i64>,
    pub state: FleetCertificateState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FleetFindingKind {
    WorkloadUnavailable,
    NodeNotReady,
    NodePressure,
    CertificateExpired,
    CertificateExpiring,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FleetSeverity {
    Critical,
    Warning,
}

/// One problem and the one object it is about. Opening it opens that object in its own context.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FleetFinding {
    pub kind: FleetFindingKind,
    pub severity: FleetSeverity,
    pub object: DeliveryObjectRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<FleetOwner>,
    pub message: String,
}

/// What one context reports now. A context that did not answer at all is an error instead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FleetContextReport {
    pub cluster: String,
    pub read_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<FleetVersion>,
    pub workloads: FleetWorkloadCounts,
    pub add_ons: Vec<FleetAddOn>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nodes: Option<FleetNodes>,
    /// Soonest end first.
    pub certificates: Vec<FleetCertificate>,
    /// Worst first.
    pub findings: Vec<FleetFinding>,
    /// Findings and certificates left out of the lists above, which are capped.
    pub findings_omitted: usize,
    pub certificates_omitted: usize,
    pub coverage: Vec<FleetCoverage>,
    pub gaps: Vec<FleetGap>,
}

/// What the target version does with an API version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FleetApiChange {
    /// The target version no longer serves it.
    Removed,
    /// It still works, and a later version removes it.
    Deprecated,
}

/// Whether discovery lists an API version. This says nothing about use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FleetApiServed {
    Served,
    NotServed,
    /// Discovery of the group did not answer.
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FleetApiEvidenceBasis {
    /// A field manager last wrote the object through this API version.
    ManagedFields,
    /// The manifest that `kubectl apply` last stored names this API version.
    LastApplied,
}

/// A trace of one client that used an API version. It can be old, and the client can be gone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FleetApiEvidence {
    pub basis: FleetApiEvidenceBasis,
    pub object: DeliveryObjectRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<FleetOwner>,
    /// The field manager, for `managedFields`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manager: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recorded_at: Option<String>,
}

/// One API version from the bundled table that the target version changes. `served`,
/// `kind_installed`, `stored_objects` and `evidence` are four separate facts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FleetApi {
    pub api_version: String,
    pub kind: String,
    pub change: FleetApiChange,
    /// Kubernetes minor versions, such as `1.29`.
    pub deprecated_in: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removed_in: Option<String>,
    /// The API version to move to, when Kubernetes names one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacement: Option<String>,
    pub served: FleetApiServed,
    /// Whether any version of the kind is served. Absent when discovery did not answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind_installed: Option<bool>,
    /// Objects of the kind that were read, through any version. They are not evidence that a
    /// client uses this version. Absent when none could be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stored_objects: Option<usize>,
    /// Whether every object of the kind was read.
    pub objects_complete: bool,
    pub evidence: Vec<FleetApiEvidence>,
    /// Objects with evidence, including those left out of the capped `evidence`.
    pub evidence_objects: usize,
}

/// How one context fits a Kubernetes version it could be upgraded to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FleetApiReport {
    pub cluster: String,
    pub read_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_version: Option<FleetVersion>,
    /// The minor version the report is about, such as `1.35`.
    pub target_version: String,
    /// The last minor version the bundled table covers. A later target can remove more.
    pub table_version: String,
    /// Changes that this context serves or has evidence for, removals first.
    pub apis: Vec<FleetApi>,
    pub coverage: Vec<FleetCoverage>,
    pub gaps: Vec<FleetGap>,
}
