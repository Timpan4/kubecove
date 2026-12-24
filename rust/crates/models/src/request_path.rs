//! The configured path of a request from an Ingress or Service to Pods.
//! It holds configured routing and observed endpoint state, never observed traffic.

use super::LogTimeRange;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestPath {
    pub cluster_context: String,
    pub kind: String,
    pub namespace: String,
    pub name: String,
    pub uid: Option<String>,
    pub read_at: String,
    /// Host and path backends of an Ingress. Empty for a Service.
    pub routes: Vec<RequestRoute>,
    pub omitted_routes: usize,
    /// Each Service once, in the order the routes name them.
    pub services: Vec<ServicePath>,
    pub omitted_services: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestRoute {
    pub label: String,
    pub backend: String,
    /// The Service this route names. `None` when its backend is not a Service.
    pub service: Option<String>,
    /// The first break on this route, through its own Service port only.
    pub finding: Option<PathFinding>,
    /// The outcome when nothing was found. It names the backend and claims no traffic.
    pub clear: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServicePath {
    pub service: PathObject,
    pub service_type: String,
    /// Wording for headless, selectorless and `ExternalName` Services.
    pub note: Option<String>,
    /// What the evidence supports, without a claim about traffic.
    pub summary: String,
    /// The first break in path order, then warnings and unverified parts.
    pub findings: Vec<PathFinding>,
    pub steps: Vec<PathStep>,
    /// Where to continue from the findings. `None` when there are none, or no Pod to name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub related: Option<PathRelated>,
}

/// The exact Pods behind the findings, and the time in which to read them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PathRelated {
    /// The Pods that a finding names come first.
    pub pods: Vec<PathObject>,
    pub omitted: usize,
    pub change: Option<PathChange>,
    /// From the change, else from the oldest listed Pod, to this read.
    pub window: Option<LogTimeRange>,
    /// What could not be read, and what the window therefore does not cover.
    pub gaps: Vec<String>,
}

/// The rollout that created the first of the related Pods.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PathChange {
    /// The Deployment or `StatefulSet` whose revisions show the change.
    pub workload: PathObject,
    pub revision: Option<String>,
    /// When the `ReplicaSet` of that revision was created.
    pub created_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PathStep {
    pub label: String,
    pub value: String,
    pub objects: Vec<PathObject>,
    /// Objects left out of `objects`. More may exist when the read was truncated.
    pub omitted: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PathObject {
    pub api_version: String,
    pub kind: String,
    pub namespace: String,
    pub name: String,
    pub uid: Option<String>,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PathFinding {
    pub code: PathFindingCode,
    pub severity: PathFindingSeverity,
    pub message: String,
    /// The object to open next.
    pub next: Option<PathObject>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PathFindingSeverity {
    Break,
    Warning,
    Unverified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PathFindingCode {
    BackendUnsupported,
    BackendServiceMissing,
    BackendPortMissing,
    SelectorMatchesNoPod,
    NoReadyPod,
    NamedPortMissing,
    PortNotDeclared,
    EndpointsMissing,
    /// An `EndpointSlice` names a Pod that the selector does not match.
    EndpointsOutdated,
    /// An `EndpointSlice` publishes another number than the target port.
    EndpointPortDiffers,
    ReadIncomplete,
}
