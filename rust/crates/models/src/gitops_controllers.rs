//! Read-only health of the Argo CD and Flux controllers in one context.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GitOpsProvider {
    Argo,
    Flux,
}

/// What the evidence supports about one provider. Only `NotInstalled` claims
/// absence, and it needs complete reads and no served CRD.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GitOpsProviderState {
    Ready,
    Degraded,
    /// Controllers were found, but an expected one is missing, stopped or unreadable.
    Incomplete,
    /// CRDs are served and no controller was found.
    NotFound,
    /// No controller was found and some reads failed.
    Unreadable,
    NotInstalled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GitOpsControllerState {
    Ready,
    Degraded,
    ScaledToZero,
    /// The workload status does not describe its current spec yet.
    Unknown,
}

/// Where a controller version came from, or why there is none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GitOpsVersionSource {
    ImageTag,
    VersionLabel,
    DigestOnly,
    Unavailable,
}

/// What `last_transition` measures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GitOpsTransitionSource {
    DeploymentAvailable,
    PodReady,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GitOpsReadOutcome {
    Denied,
    Failed,
}

/// A container that waits on an error or exited with one. It carries the
/// reason only, because kubelet messages can quote configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitOpsFailingContainer {
    pub pod: String,
    pub container: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitOpsController {
    /// The recognized component, such as `repo-server` or `source-controller`.
    pub component: String,
    /// `Deployment` or `StatefulSet`.
    pub kind: String,
    pub name: String,
    pub namespace: String,
    pub uid: Option<String>,
    pub ready_replicas: i32,
    pub desired_replicas: i32,
    pub state: GitOpsControllerState,
    pub version: Option<String>,
    pub version_source: GitOpsVersionSource,
    /// `None` when the controller's Pods could not be read.
    pub restarts: Option<i32>,
    /// More Pods matched than the read returned, so `restarts` is a lower bound.
    pub pods_partial: bool,
    pub failing: Vec<GitOpsFailingContainer>,
    pub last_transition: Option<String>,
    pub last_transition_source: Option<GitOpsTransitionSource>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitOpsAbsentController {
    pub component: String,
    /// The provider needs it, or its CRDs are served. An optional one is not a failure.
    pub expected: bool,
}

/// Controllers that share a namespace and `app.kubernetes.io/instance`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitOpsControllerInstance {
    pub namespace: String,
    pub instance: Option<String>,
    /// Argo CD without an API server or Dex.
    pub core: bool,
    /// Both workload kinds were read here. `absent` stays empty otherwise.
    pub complete: bool,
    pub controllers: Vec<GitOpsController>,
    pub absent: Vec<GitOpsAbsentController>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitOpsServedApi {
    pub group: String,
    pub kind: String,
    /// Every served version, the server's preferred one first.
    pub versions: Vec<String>,
}

/// One read `KubeCove` needs that the API server refused or did not answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitOpsReadGap {
    /// The verbs and resource, such as `list, watch applications.argoproj.io`.
    pub permission: String,
    /// `None` means every namespace.
    pub namespace: Option<String>,
    pub outcome: GitOpsReadOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitOpsProviderHealth {
    pub provider: GitOpsProvider,
    pub state: GitOpsProviderState,
    /// One sentence on what `state` rests on.
    pub detail: String,
    pub instances: Vec<GitOpsControllerInstance>,
    pub served_apis: Vec<GitOpsServedApi>,
    /// Known kinds the API server does not serve.
    pub missing_kinds: Vec<String>,
    /// Known kinds whose API discovery failed, so they are neither served nor missing, and each
    /// `group/version` that did not answer in a group with served kinds.
    pub unknown_kinds: Vec<String>,
    pub read_gaps: Vec<GitOpsReadGap>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitOpsControllerHealth {
    pub cluster: String,
    pub providers: Vec<GitOpsProviderHealth>,
}
