use crate::{DiscoveredResourceKind, ResourceDetailRow};
use serde::{Deserialize, Serialize};

/// One read of a Gateway or route. Configured rules, controller-reported
/// conditions and live lookups stay in separate fields. Nothing here proves
/// that traffic reaches a backend.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayInspection {
    pub cluster: String,
    pub kind: String,
    pub namespace: String,
    pub name: String,
    /// False when discovery answered and does not serve this kind.
    pub installed: bool,
    /// The version discovery resolved for this kind.
    pub api_version: Option<String>,
    pub uid: Option<String>,
    pub generation: Option<i64>,
    pub read_at: String,
    pub route: Option<GatewayRouteDetail>,
    pub gateway: Option<GatewayDetail>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GatewayTone {
    Success,
    Warning,
    Error,
    Neutral,
}

/// The one-line summary of an item, worded for display.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayVerdict {
    pub tone: GatewayTone,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GatewayObjectState {
    Found,
    Missing,
    Denied,
    Failed,
    /// A kind this read does not look up.
    Unsupported,
    /// Skipped because the object names more references than one read follows.
    NotRead,
}

/// A referenced object with the API defaults applied.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayObject {
    pub group: String,
    pub kind: String,
    pub namespace: Option<String>,
    pub name: String,
    pub state: GatewayObjectState,
}

/// An object the user can open next.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayTarget {
    pub resource_kind: DiscoveredResourceKind,
    /// Whether details come from the discovered-kind read.
    pub dynamic: bool,
    pub namespace: Option<String>,
    pub name: String,
    pub uid: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GatewayFreshness {
    Current,
    /// The controller last observed an older generation.
    Stale,
    /// The controller did not report which generation it observed.
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayCondition {
    pub controller: Option<String>,
    #[serde(rename = "type")]
    pub condition_type: String,
    pub status: String,
    pub reason: Option<String>,
    pub message: Option<String>,
    pub observed_generation: Option<i64>,
    /// The current generation of the object that carries this condition.
    pub generation: Option<i64>,
    pub freshness: GatewayFreshness,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayRouteDetail {
    /// Empty when the route accepts every hostname its listener accepts.
    pub hostnames: Vec<String>,
    pub parents: Vec<GatewayRouteParent>,
    pub rules: Vec<GatewayRouteRule>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayRouteParent {
    /// False for a status entry whose parent is no longer in the spec.
    pub configured: bool,
    pub object: GatewayObject,
    pub section_name: Option<String>,
    pub port: Option<i64>,
    pub conditions: Vec<GatewayCondition>,
    pub verdict: GatewayVerdict,
    pub rows: Vec<ResourceDetailRow>,
    pub next: Vec<GatewayTarget>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayRouteRule {
    pub name: Option<String>,
    pub matches: Vec<String>,
    pub filters: Vec<String>,
    pub backends: Vec<GatewayBackend>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GatewayPortState {
    Exists,
    Missing,
    Unspecified,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GatewayEndpointState {
    Ready,
    NoneReady,
    Denied,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GatewayGrantState {
    /// The backend is in the route's namespace.
    NotRequired,
    Granted,
    NotGranted,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayBackend {
    /// True for the target of a request-mirror filter.
    pub mirror: bool,
    pub object: GatewayObject,
    pub port: Option<i64>,
    pub weight: Option<i64>,
    pub port_state: GatewayPortState,
    pub endpoints: GatewayEndpointState,
    pub ready_endpoints: u32,
    pub grant: GatewayGrantState,
    pub verdict: GatewayVerdict,
    pub rows: Vec<ResourceDetailRow>,
    pub next: Vec<GatewayTarget>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayDetail {
    pub class: GatewayClassDetail,
    pub conditions: Vec<GatewayCondition>,
    pub verdict: GatewayVerdict,
    pub requested_addresses: Vec<String>,
    /// Addresses the controller reports. Their reachability is not checked.
    pub assigned_addresses: Vec<String>,
    pub listeners: Vec<GatewayListener>,
    pub routes: Vec<GatewayAttachedRoute>,
    /// Route lists that were denied, failed or incomplete.
    pub route_gaps: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayClassDetail {
    pub object: GatewayObject,
    pub controller_name: Option<String>,
    pub conditions: Vec<GatewayCondition>,
    pub verdict: GatewayVerdict,
    pub next: Vec<GatewayTarget>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayListener {
    /// False for a status entry whose listener is no longer in the spec.
    pub configured: bool,
    pub name: String,
    pub attached_routes: Option<i64>,
    pub conditions: Vec<GatewayCondition>,
    pub verdict: GatewayVerdict,
    pub rows: Vec<ResourceDetailRow>,
    pub next: Vec<GatewayTarget>,
}

/// A route whose spec names this Gateway, with the status for that reference.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayAttachedRoute {
    pub target: GatewayTarget,
    pub section_name: Option<String>,
    pub port: Option<i64>,
    pub conditions: Vec<GatewayCondition>,
    pub verdict: GatewayVerdict,
}
