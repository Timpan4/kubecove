//! Historical metrics and cost from external providers (ADRs 0052 and 0053).
//!
//! A provider is optional. A missing sample, a missing interval and a missing price are always
//! reported as missing, never as zero.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExternalProviderKind {
    /// The Prometheus HTTP API, as Prometheus, Thanos, Mimir and `VictoriaMetrics` serve it.
    Prometheus,
    /// The `OpenCost` allocation API.
    OpenCost,
}

/// How Rust reaches the provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ExternalProviderEndpoint {
    /// Through the Kubernetes API server's Service proxy, with the user's own cluster identity.
    /// It needs `get services/proxy`. The API server reads the `Authorization` header itself, so a
    /// provider behind the proxy cannot have a credential of its own.
    ServiceProxy {
        namespace: String,
        service: String,
        port: u16,
        /// `http` or `https`.
        scheme: String,
        #[serde(default)]
        path_prefix: String,
    },
    /// Directly. Only the desktop user or the server operator can register one. A client of a
    /// server receives only the origin of an operator's URL.
    Url { base_url: String },
}

/// Which credential the provider needs. The secret never leaves Rust.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExternalProviderAuth {
    #[default]
    None,
    BearerToken,
    Basic,
}

/// A registered provider. It belongs to one cluster context and source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalProviderProfile {
    pub id: String,
    pub name: String,
    pub kind: ExternalProviderKind,
    pub cluster_context: String,
    pub endpoint: ExternalProviderEndpoint,
    pub auth: ExternalProviderAuth,
    /// Whether the secure store holds the credential.
    pub credential_stored: bool,
    /// Label matchers added to every query, for a provider that holds several clusters.
    #[serde(default)]
    pub cluster_labels: BTreeMap<String, String>,
    /// Set by the server operator. Clients cannot change it.
    pub managed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalProviderListRequest {
    pub cluster_context: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubeconfig_env_var: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalProviderList {
    pub providers: Vec<ExternalProviderProfile>,
    /// False on a server, where only the operator can register a URL.
    pub url_allowed: bool,
}

/// `secret` is accepted once, stored by Rust and never returned.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExternalProviderSaveRequest {
    /// Absent for a new provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub name: String,
    pub kind: ExternalProviderKind,
    pub cluster_context: String,
    pub endpoint: ExternalProviderEndpoint,
    #[serde(default)]
    pub auth: ExternalProviderAuth,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<String>,
    #[serde(default)]
    pub cluster_labels: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubeconfig_env_var: Option<String>,
}

impl std::fmt::Debug for ExternalProviderSaveRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ExternalProviderSaveRequest")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExternalProviderRequest {
    pub provider_id: String,
    pub cluster_context: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubeconfig_env_var: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExternalProviderState {
    Reachable,
    /// The provider or the Service proxy refused the credentials.
    Denied,
    Unreachable,
    /// It answered, but not like the declared kind.
    Incompatible,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalProviderCheck {
    pub state: ExternalProviderState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub message: String,
}

/// The queries `KubeCove` knows. Clients never send a query.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MetricTemplate {
    /// Cores in use.
    CpuUsage,
    /// The part of the CPU periods that were throttled. Only containers with a CPU limit have it.
    CpuThrottling,
    MemoryWorkingSet,
    /// 1 while the last stop of the container was an OOM kill.
    OomKills,
    /// The restart counter of the container, not the restarts in each step.
    Restarts,
}

/// The object whose history is asked for. Rust resolves its Pods.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetricTarget {
    pub kind: String,
    pub namespace: String,
    pub name: String,
}

/// Times are whole seconds since the Unix epoch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetricWindow {
    pub start: i64,
    pub end: i64,
    pub step_seconds: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MetricHistoryRequest {
    pub provider_id: String,
    pub cluster_context: String,
    pub target: MetricTarget,
    pub templates: Vec<MetricTemplate>,
    pub window: MetricWindow,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubeconfig_env_var: Option<String>,
}

/// `value` is absent where the provider has no sample.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetricPoint {
    pub time: i64,
    pub value: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetricSeries {
    pub pod: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<String>,
    /// One point for each step of the window, in order.
    pub points: Vec<MetricPoint>,
    /// The sum of the requests of all Pods of the target, in the unit of the metric. It is the
    /// same on every series and is not the request of this container. It is today's value: past
    /// samples may have run under another one. Only CPU use and memory have it, and only when
    /// every container has a request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<f64>,
    /// The same sum of the limits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MetricUnit {
    Cores,
    Bytes,
    /// Between 0 and 1.
    Ratio,
    Count,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MetricCoverage {
    Complete,
    /// Some steps, Pods or series are missing. `message` says which.
    Partial,
    /// The provider knows no such series. That is not zero.
    NoData,
    Denied,
    TimedOut,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetricHistoryResult {
    pub template: MetricTemplate,
    pub unit: MetricUnit,
    pub coverage: MetricCoverage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    pub series: Vec<MetricSeries>,
    /// More series matched than the limit allows.
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetricHistory {
    pub provider_id: String,
    pub provider_name: String,
    pub target: MetricTarget,
    /// The window that was queried, after the limits were applied.
    pub window: MetricWindow,
    /// The Pods that were asked for, from Kubernetes with the user's own access.
    pub pods: Vec<String>,
    /// What the Pod list leaves out, such as Pods that were replaced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    pub results: Vec<MetricHistoryResult>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CostGrouping {
    Namespace,
    Workload,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CostAllocationRequest {
    pub provider_id: String,
    pub cluster_context: String,
    /// Empty means every namespace the provider reports.
    #[serde(default)]
    pub namespaces: Vec<String>,
    pub grouping: CostGrouping,
    /// The object the cost is shown for. The answer then names its owners. It filters no rows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workload: Option<MetricTarget>,
    pub start: i64,
    pub end: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubeconfig_env_var: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CostAllocationRow {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workload_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workload_name: Option<String>,
    pub cpu_core_hours: Option<f64>,
    pub memory_byte_hours: Option<f64>,
    /// Absent when the provider gave no price. Never shown as zero.
    pub cost: Option<f64>,
    /// The part of the window the provider had data for, from 0 to 1.
    pub covered: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CostGap {
    pub start: i64,
    pub end: i64,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CostAllocation {
    pub provider_id: String,
    pub provider_name: String,
    pub coverage: MetricCoverage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// ISO 4217, when the provider reports it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
    /// How the provider shares cost, in its own terms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    pub start: i64,
    pub end: i64,
    pub rows: Vec<CostAllocationRow>,
    /// Belongs to the whole cluster, so it is absent when the request names namespaces.
    pub idle_cost: Option<f64>,
    pub gaps: Vec<CostGap>,
    /// The controllers above the requested `workload`, nearest first. A row of one of them is the
    /// cost of that controller with all its Pods, never of the object itself.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub owners: Vec<CostWorkload>,
    /// Why an owner could not be read, so that `owners` can miss the workload at its end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owners_message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CostWorkload {
    pub kind: String,
    pub name: String,
}
