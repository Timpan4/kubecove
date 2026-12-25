//! Offline manifest projects and Kustomize rendering (ADR 0047).
//!
//! A project is a set of files the user picked. Reading and rendering it needs no cluster, and
//! nothing in these results says that a cluster would accept an object.

use super::{PlanInputFile, PlanItemOrigin, PlanObjectRef, PlanSelectedObject, YamlEncoding};
use serde::{Deserialize, Serialize};

/// The server refuses a request body above 2 MiB, so all files have to fit below it as JSON.
pub const MANIFEST_PROJECT_MAX_BYTES: usize = 1_572_864;
pub const MANIFEST_PROJECT_MAX_FILE_BYTES: usize = 524_288;
pub const MANIFEST_PROJECT_MAX_FILES: usize = 400;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ManifestProjectRequest {
    pub files: Vec<PlanInputFile>,
    /// One of the project's entries. Absent picks the first entry of the result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<ManifestEntryRef>,
    /// Checks objects against known schemas. The check can download a schema that is not cached,
    /// so it only runs when the user asks for it.
    #[serde(default)]
    pub check_schemas: bool,
    #[serde(default)]
    pub yaml_encoding: YamlEncoding,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ManifestEntryKind {
    /// Every plain manifest that no Kustomize entry or chart owns.
    Manifests,
    /// A directory with a `kustomization.yaml`.
    Kustomize,
    /// A directory with a `Chart.yaml`. Its templates are not rendered here.
    HelmChart,
}

/// `path` is a directory with `/`, or empty for the project root.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestEntryRef {
    pub kind: ManifestEntryKind,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestProjectEntry {
    #[serde(flatten)]
    pub entry: ManifestEntryRef,
    /// The directory name, the chart name, or `Manifests`.
    pub label: String,
    /// Another entry already builds on this one, such as the base of an overlay.
    pub used_by_entry: bool,
    pub file_count: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ManifestFileRole {
    Manifest,
    Kustomization,
    HelmChart,
    HelmTemplate,
    HelmValues,
    /// Named by a kustomization, such as a patch or a generator source.
    KustomizeInput,
    /// Not used by anything `KubeCove` knows.
    Other,
}

/// Something in the project that reads a file. Shared values and bases have several.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ManifestFileUse {
    Entry {
        entry: ManifestEntryRef,
    },
    /// A Flux `HelmRelease` or Argo CD Application in the project that names the file.
    Object {
        object: PlanObjectRef,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestProjectFile {
    pub path: String,
    pub role: ManifestFileRole,
    pub bytes: u32,
    pub used_by: Vec<ManifestFileUse>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ManifestReferenceState {
    Resolved,
    /// The project does not contain the path.
    Missing,
    /// It leaves the project, is remote, or needs an unsupported feature.
    Refused,
}

/// One reference in a file, such as a Kustomize resource or a chart's values file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestReference {
    pub from: PlanItemOrigin,
    /// The field that names it, such as `resources` or `spec.chart.spec.valuesFiles`.
    pub field: String,
    /// The reference as the file writes it.
    pub target: String,
    pub state: ManifestReferenceState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ManifestDiagnosticSeverity {
    /// The entry cannot be applied as it is.
    Error,
    Warning,
    Info,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ManifestDiagnosticCode {
    YamlError,
    /// `apiVersion`, `kind` or `metadata.name` is missing.
    IdentityMissing,
    DuplicateIdentity,
    MissingReference,
    /// A path that leaves the project root.
    ReferenceOutsideProject,
    /// A kustomization includes itself.
    ReferenceCycle,
    UnsupportedKustomizeFeature,
    RemoteBaseRefused,
    InvalidKustomization,
    /// A patch or replacement matched no object, or could not be applied.
    PatchFailed,
    SchemaUnknown,
    SchemaViolation,
    /// Chart templates are not rendered in this view.
    HelmNotRendered,
    /// A field that the API server owns, such as `status`.
    ServerOwnedField,
    /// `KubeCove` withholds the values of a Secret, so the object is not complete.
    SecretWithheld,
    LimitExceeded,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestDiagnostic {
    pub severity: ManifestDiagnosticSeverity,
    pub code: ManifestDiagnosticCode,
    /// A plain sentence. It never quotes file content.
    pub message: String,
    /// Absent when no single file causes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<PlanItemOrigin>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object: Option<PlanObjectRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestProjectObject {
    pub object: PlanObjectRef,
    pub origin: PlanItemOrigin,
    /// Secret values read as `REDACTED`.
    pub yaml: String,
    pub redacted: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ManifestSchemaState {
    NotRequested,
    /// Every object had a known schema.
    Checked,
    /// Some objects had no known schema. The diagnostics name them.
    Partial,
    /// The checker or its schemas could not be used.
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestSchemaCheck {
    pub state: ManifestSchemaState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestProjectInspection {
    /// SHA-256 over the sorted files.
    pub input_digest: String,
    /// Overlays first, then other entries by path.
    pub entries: Vec<ManifestProjectEntry>,
    /// The entry that `objects` belongs to. Absent when the project has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected: Option<ManifestEntryRef>,
    pub files: Vec<ManifestProjectFile>,
    pub references: Vec<ManifestReference>,
    /// Errors first.
    pub diagnostics: Vec<ManifestDiagnostic>,
    /// In render order.
    pub objects: Vec<ManifestProjectObject>,
    /// False when an error left objects out of `objects`.
    pub complete: bool,
    pub schemas: ManifestSchemaCheck,
}

/// One side of an offline comparison.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ManifestCompareSource {
    /// The objects an entry renders.
    Entry { entry: ManifestEntryRef },
    /// The values in one Helm values file.
    Values { path: String },
}

/// Both sides have the same type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ManifestCompareRequest {
    pub files: Vec<PlanInputFile>,
    pub left: ManifestCompareSource,
    pub right: ManifestCompareSource,
    #[serde(default)]
    pub yaml_encoding: YamlEncoding,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ManifestChange {
    /// Only on the right.
    Added,
    /// Only on the left.
    Removed,
    Changed,
    /// A value was withheld on either side, so nothing says that the two are equal.
    NotCompared,
    Unchanged,
}

/// Values are compact JSON. An absent side has no value there. When a value and a map or a list replace
/// each other, the value and each field of the map or list are changes of their own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestFieldChange {
    /// Such as `spec.template.spec.containers[name=api].image`.
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right: Option<String>,
    /// The values differ and are withheld.
    pub redacted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestObjectChange {
    pub object: PlanObjectRef,
    pub change: ManifestChange,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<ManifestProjectObject>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right: Option<ManifestProjectObject>,
    /// For `notCompared`, only the differences that are known.
    pub fields: Vec<ManifestFieldChange>,
    /// Set only when `change` is `notCompared`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestComparison {
    /// Changed objects first. Empty for values.
    pub objects: Vec<ManifestObjectChange>,
    /// Empty for entries.
    pub values: Vec<ManifestFieldChange>,
    /// Errors from either side. A missing object can come from one of them.
    pub diagnostics: Vec<ManifestDiagnostic>,
    /// Absent when both sides are complete. Withheld Helm values are named here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partial_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ManifestOwnerRequest {
    pub cluster_context: String,
    pub object: PlanSelectedObject,
    /// The field the user wants to change, such as `spec.template.spec.containers[name=api].image`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    /// The open project, if any. It can hold the durable source.
    #[serde(default)]
    pub files: Vec<PlanInputFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubeconfig_env_var: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ManifestOwnerKind {
    StandaloneManifest,
    /// A value of a Helm release that no `GitOps` controller owns.
    HelmValue,
    KustomizeOverlay,
    /// The source of an Argo CD Application. A chart it renders has no Helm release.
    ArgoSource,
    /// The source of a Flux Kustomization, or the chart and values of a Flux `HelmRelease`.
    FluxSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ManifestOwnerDecision {
    /// Exactly one candidate fits all evidence.
    Decided,
    /// Several candidates fit, or several sources name the same path. Nothing is chosen.
    Ambiguous,
    /// No evidence names a source.
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ManifestEvidenceBasis {
    /// A label, annotation or owner reference of the live object.
    LiveMetadata,
    /// `metadata.managedFields` names the last writer of the field.
    FieldManager,
    /// A file of the open project.
    ProjectFile,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestOwnerEvidence {
    pub basis: ManifestEvidenceBasis,
    /// A plain sentence.
    pub detail: String,
    /// Such as `metadata.labels["helm.toolkit.fluxcd.io/name"]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<PlanItemOrigin>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestOwnerCandidate {
    pub kind: ManifestOwnerKind,
    /// The Application, Kustomization or `HelmRelease`. A plain Helm release has only `release`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub controller: Option<PlanObjectRef>,
    /// `namespace/name` of the Helm release.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release: Option<String>,
    /// The project file and line to edit, when the open project holds it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<PlanItemOrigin>,
    pub evidence: Vec<ManifestOwnerEvidence>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ManifestEditRouteKind {
    /// Edit the project file and preview it. Nothing is written to the cluster.
    LocalDraft,
    /// A reviewed change of the live object.
    LiveChange,
    /// Open the Application, Kustomization, `HelmRelease` or Helm release.
    OwningSource,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestEditRoute {
    pub kind: ManifestEditRouteKind,
    pub available: bool,
    /// Why it is not available, or what happens to the change, such as a controller undoing it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<PlanItemOrigin>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<PlanObjectRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestOwnership {
    pub object: PlanSelectedObject,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    pub decision: ManifestOwnerDecision,
    /// One when decided, all competing ones when ambiguous.
    pub candidates: Vec<ManifestOwnerCandidate>,
    /// Always the three routes, in the order to offer them.
    pub routes: Vec<ManifestEditRoute>,
    /// What could not be read or matched.
    pub gaps: Vec<String>,
}

/// Compares one rendered object with the API server's dry run and the live object. Nothing is
/// written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ManifestLiveComparisonRequest {
    pub cluster_context: String,
    pub files: Vec<PlanInputFile>,
    pub entry: ManifestEntryRef,
    /// As the inspection lists it.
    pub object: PlanObjectRef,
    /// Used when a namespaced object names none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_namespace: Option<String>,
    #[serde(default)]
    pub yaml_encoding: YamlEncoding,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubeconfig_env_var: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ManifestPartState {
    Available,
    /// The live object does not exist.
    NotFound,
    /// Kubernetes denied the request.
    Denied,
    /// Admission or validation refused the dry run.
    Refused,
    /// Not compared by design: a Secret, or an object with a withheld value.
    Withheld,
    /// It could not be read. It says nothing about the object.
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestPart {
    pub state: ManifestPartState,
    /// Set only when `state` is `available`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yaml: Option<String>,
    /// Set whenever `state` is not `available`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// An absent value means the part does not have the field, or that the part is not available.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestPartField {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admission: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestLiveComparison {
    pub cluster_context: String,
    pub object: PlanObjectRef,
    pub origin: PlanItemOrigin,
    pub local: ManifestPart,
    /// What the API server returned for a dry run. It says nothing about a later apply.
    pub admission: ManifestPart,
    pub live: ManifestPart,
    /// Fields where the available parts differ. Defaults the server adds have no `local`.
    pub fields: Vec<ManifestPartField>,
}

/// Files read below a root the user picked on the desktop. The path of the root is not included.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestProjectFiles {
    /// The name of the picked directory or file.
    pub label: String,
    pub files: Vec<PlanInputFile>,
    /// Paths that were left out, and why.
    pub skipped: Vec<ManifestSkippedFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestSkippedFile {
    pub path: String,
    pub reason: String,
}

/// Words in the name of a value that is likely secret. `tests/fixtures/kubernetes/manifest-sensitive-names.json`
/// holds the web client to the same list.
const SENSITIVE_WORDS: [&str; 11] = [
    "password",
    "passwd",
    "passphrase",
    "secret",
    "token",
    "key",
    "credential",
    "cert",
    "auth",
    "dsn",
    "connection",
];

/// Whether a Helm value with this key or field path is likely secret. Case, dashes, underscores
/// and spaces do not count. The other characters stay, so a word never spans two keys of a path.
pub fn is_sensitive_name(name: &str) -> bool {
    let name: String = name
        .chars()
        .filter(|char| !matches!(char, '-' | '_') && !char.is_whitespace())
        .map(|char| char.to_ascii_lowercase())
        .collect();
    SENSITIVE_WORDS.iter().any(|word| name.contains(word))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    struct Contract {
        words: Vec<String>,
        hidden: Vec<String>,
        shown: Vec<String>,
    }

    #[test]
    fn sensitive_names_follow_the_contract_shared_with_the_web_client() {
        let contract: Contract = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/kubernetes/manifest-sensitive-names.json"
        ))
        .unwrap();
        assert_eq!(contract.words, SENSITIVE_WORDS);
        for name in contract.words.iter().chain(&contract.hidden) {
            assert!(is_sensitive_name(name), "{name}");
        }
        for name in &contract.shown {
            assert!(!is_sensitive_name(name), "{name}");
        }
    }
}
