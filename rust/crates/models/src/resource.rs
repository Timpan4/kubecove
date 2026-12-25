use serde::{Deserialize, Serialize};
use std::ops::{Deref, DerefMut};
use std::sync::Arc;

use super::{AppError, DiscoveredResourceKind, HealthAssessment, PrinterCells};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ResourceHealth {
    Healthy,
    Attention,
    Degraded,
    Restarted,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnerReferenceSummary {
    pub api_version: String,
    pub kind: String,
    pub name: String,
    pub uid: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitOpsOwnerSummary {
    pub provider: String,
    pub kind: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    pub confidence: String,
    pub provenance: String,
    pub partial: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", expecting = "struct ResourceSummary")]
pub struct ResourceFields {
    pub kind: String,
    pub cluster: String,
    pub name: String,
    pub namespace: Option<String>,
    pub age: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plural: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespaced: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dynamic: Option<bool>,
    #[serde(default)]
    pub health: ResourceHealth,
    #[serde(default)]
    pub health_assessment: HealthAssessment,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restarts: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub controller_owner: Option<Arc<OwnerReferenceSummary>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub argo_app: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub helm_release: Option<String>,
    #[serde(default)]
    pub git_ops_ownership_partial: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_ops_owner: Option<GitOpsOwnerSummary>,
    /// The columns a custom resource's definition declares. Built-in rows have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub printer: Option<Arc<PrinterCells>>,
}

/// A shared resource row. The list cache, live views, tables and maps hold
/// handles to the same fields, so copying a row does not copy its strings.
/// Writing through a clone copies the fields first, so guard writes that may
/// change nothing. It serializes exactly as [`ResourceFields`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ResourceSummary(Arc<ResourceFields>);

impl ResourceSummary {
    /// The fields, moved out when this is the only handle and copied otherwise.
    pub fn into_fields(self) -> ResourceFields {
        Arc::unwrap_or_clone(self.0)
    }
}

impl From<ResourceFields> for ResourceSummary {
    fn from(fields: ResourceFields) -> Self {
        Self(Arc::new(fields))
    }
}

impl Deref for ResourceSummary {
    type Target = ResourceFields;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for ResourceSummary {
    fn deref_mut(&mut self) -> &mut Self::Target {
        Arc::make_mut(&mut self.0)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceListRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource_kind: Option<DiscoveredResourceKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceScopeFailure {
    pub cluster_context: String,
    pub request: ResourceListRequest,
    pub error: AppError,
}

/// The `metadata.resourceVersion` of the list a completed request's rows came
/// from. A view starts its watch of that kind and namespace at this version.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceListVersion {
    pub request: ResourceListRequest,
    pub resource_version: String,
}

/// One kind's list with the `metadata.resourceVersion` it came from. A view
/// starts its watch of that kind at this version.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionedList<T> {
    pub items: Vec<T>,
    /// None when no list ran, such as when the kind is not installed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource_version: Option<String>,
}

impl<T> Default for VersionedList<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            resource_version: None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceScopeResult {
    pub resources: Vec<ResourceSummary>,
    pub completed_requests: Vec<ResourceListRequest>,
    /// One entry per completed request whose list reported a version.
    #[serde(default)]
    pub resource_versions: Vec<ResourceListVersion>,
    pub failures: Vec<ResourceScopeFailure>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeploymentRevision {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change_cause: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    pub pod_template_yaml: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatefulSetRevisions {
    pub current_revision: Option<String>,
    pub update_revision: Option<String>,
    pub revisions: Vec<StatefulSetRevision>,
    pub truncated: bool,
    pub forbidden: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatefulSetRevision {
    pub name: String,
    /// Kubernetes uses int64, which can exceed JavaScript's safe integer range.
    pub revision: Option<String>,
    pub created_at: Option<String>,
    pub images: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResourceDetailRow {
    pub label: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResourceDetailSection {
    pub title: String,
    pub rows: Vec<ResourceDetailRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceContainerPort {
    pub container: String,
    pub port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub protocol: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceDetailsFull {
    pub summary: ResourceSummary,
    pub yaml: String,
    pub metadata: serde_json::Value,
    pub status: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub detail_sections: Vec<ResourceDetailSection>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub container_ports: Vec<ResourceContainerPort>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum YamlViewMode {
    #[default]
    Kubectl,
    ApplyClean,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum YamlEncoding {
    #[default]
    Yaml,
    Kyaml,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YamlApplyRequest {
    pub cluster_context: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubeconfig_env_var: Option<String>,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plural: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespaced: Option<bool>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    pub yaml: String,
    #[serde(default)]
    pub yaml_encoding: YamlEncoding,
    #[serde(default)]
    pub force_conflicts: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_uid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_resource_version: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YamlApplyTarget {
    pub cluster_context: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_version: Option<String>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YamlApplyPreview {
    pub target: YamlApplyTarget,
    pub current_yaml: String,
    pub dry_run_yaml: String,
    pub uid: String,
    pub resource_version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YamlApplyResult {
    pub target: YamlApplyTarget,
    pub applied_yaml: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum KubernetesYamlLintSeverity {
    Error,
    Warning,
    Info,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KubernetesYamlLintDiagnostic {
    pub severity: KubernetesYamlLintSeverity,
    pub source: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KubernetesYamlLintStatusNote {
    pub severity: KubernetesYamlLintSeverity,
    pub source: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KubernetesYamlLintResult {
    pub diagnostics: Vec<KubernetesYamlLintDiagnostic>,
    #[serde(default)]
    pub notes: Vec<KubernetesYamlLintStatusNote>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TopologyRelation {
    Owns,
    Creates,
    RoutesTo,
    Selects,
    Targets,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TopologyReference {
    pub target: String,
    pub usage: TopologyUsage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TopologyUsage {
    Environment,
    Files,
    Service,
    Storage,
    ImagePull,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TopologyNode {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<TopologyReference>,
    pub id: String,
    pub kind: String,
    pub name: String,
    pub namespace: Option<String>,
    pub status: Option<String>,
    pub health: ResourceHealth,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub port_hints: Vec<String>,
    pub selectable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deployment_revision: Option<u64>,
    pub summary: ResourceSummary,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TopologyEdge {
    pub id: String,
    pub source: String,
    pub target: String,
    pub relation: TopologyRelation,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceTopology {
    pub nodes: Vec<TopologyNode>,
    pub edges: Vec<TopologyEdge>,
    pub warnings: Vec<String>,
    /// Per node, the position of the node that heads its workload, or -1. The ownership
    /// graph fills it (`topology_workloads`), and network flow leaves it empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workloads: Vec<i32>,
}
