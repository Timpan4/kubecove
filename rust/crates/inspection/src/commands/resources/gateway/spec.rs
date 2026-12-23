//! The Gateway API fields this read uses, with the API's reference defaults.

use super::GATEWAY_GROUP;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::Condition;
use serde::Deserialize;
use serde_json::Value;

/// One object by group, kind, namespace and name, after defaulting.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) struct ObjectKey {
    pub group: String,
    pub kind: String,
    pub namespace: String,
    pub name: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct ParentRef {
    pub group: Option<String>,
    pub kind: Option<String>,
    pub namespace: Option<String>,
    pub name: String,
    pub section_name: Option<String>,
    pub port: Option<i64>,
}

fn non_empty(value: Option<&String>) -> Option<String> {
    value.filter(|value| !value.is_empty()).cloned()
}

impl ParentRef {
    /// An explicit empty group is the core group, so only an absent group
    /// takes the default.
    pub fn key(&self, route_namespace: &str) -> ObjectKey {
        ObjectKey {
            group: self.group.clone().unwrap_or_else(|| GATEWAY_GROUP.into()),
            kind: non_empty(self.kind.as_ref()).unwrap_or_else(|| "Gateway".into()),
            namespace: non_empty(self.namespace.as_ref())
                .unwrap_or_else(|| route_namespace.to_owned()),
            name: self.name.clone(),
        }
    }

    /// Whether both name the same parent, listener and port.
    pub fn same_parent(&self, other: &Self, route_namespace: &str) -> bool {
        self.key(route_namespace) == other.key(route_namespace)
            && non_empty(self.section_name.as_ref()) == non_empty(other.section_name.as_ref())
            && self.port == other.port
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct BackendRef {
    pub group: Option<String>,
    pub kind: Option<String>,
    pub namespace: Option<String>,
    pub name: String,
    pub port: Option<i64>,
    pub weight: Option<i64>,
}

impl BackendRef {
    pub fn key(&self, route_namespace: &str) -> ObjectKey {
        ObjectKey {
            group: self.group.clone().unwrap_or_default(),
            kind: non_empty(self.kind.as_ref()).unwrap_or_else(|| "Service".into()),
            namespace: non_empty(self.namespace.as_ref())
                .unwrap_or_else(|| route_namespace.to_owned()),
            name: self.name.clone(),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct RouteSpec {
    pub parent_refs: Vec<ParentRef>,
    pub hostnames: Vec<String>,
    pub rules: Vec<RouteRule>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct RouteRule {
    pub name: Option<String>,
    pub matches: Vec<RouteMatch>,
    pub filters: Vec<RouteFilter>,
    pub backend_refs: Vec<RuleBackend>,
}

/// A backend of a rule, with the filters for requests to that backend only.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(super) struct RuleBackend {
    #[serde(flatten)]
    pub reference: BackendRef,
    pub filters: Vec<RouteFilter>,
}

/// The targets of the request-mirror filters in `filters`.
pub(super) fn mirrors(filters: &[RouteFilter]) -> impl Iterator<Item = &BackendRef> {
    filters
        .iter()
        .filter_map(|filter| Some(&filter.request_mirror.as_ref()?.backend_ref))
}

impl RouteRule {
    /// Every object this rule sends requests to, mirrored ones included.
    pub fn references(&self) -> impl Iterator<Item = &BackendRef> {
        let backends = self.backend_refs.iter().flat_map(|backend| {
            std::iter::once(&backend.reference).chain(mirrors(&backend.filters))
        });
        backends.chain(mirrors(&self.filters))
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct RouteFilter {
    #[serde(rename = "type")]
    pub filter_type: String,
    pub request_mirror: Option<MirrorFilter>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct MirrorFilter {
    pub backend_ref: BackendRef,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct ValueMatch {
    #[serde(rename = "type")]
    pub match_type: Option<String>,
    pub name: Option<String>,
    pub value: Option<String>,
    /// `GRPCRoute` method matches only.
    pub service: Option<String>,
    pub method: Option<String>,
}

/// `HTTPRoute` sets `method` to a verb, `GRPCRoute` to a service and method.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub(super) enum MethodMatch {
    Http(String),
    Grpc(ValueMatch),
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct RouteMatch {
    pub path: Option<ValueMatch>,
    pub method: Option<MethodMatch>,
    pub headers: Vec<ValueMatch>,
    pub query_params: Vec<ValueMatch>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(super) struct RouteStatus {
    pub parents: Vec<ParentStatus>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct ParentStatus {
    pub parent_ref: ParentRef,
    pub controller_name: Option<String>,
    pub conditions: Vec<Condition>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct GatewaySpec {
    pub gateway_class_name: String,
    pub addresses: Vec<Address>,
    pub listeners: Vec<ListenerSpec>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(super) struct Address {
    #[serde(rename = "type")]
    pub address_type: Option<String>,
    pub value: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct ListenerSpec {
    pub name: String,
    pub hostname: Option<String>,
    pub port: Option<i64>,
    pub protocol: String,
    pub tls: Option<ListenerTls>,
    /// `namespaces.from` and `kinds`; read by pointer because only text is shown.
    pub allowed_routes: Value,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct ListenerTls {
    pub mode: Option<String>,
    pub certificate_refs: Vec<BackendRef>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct GatewayStatus {
    pub addresses: Vec<Address>,
    pub conditions: Vec<Condition>,
    pub listeners: Vec<ListenerStatus>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct ListenerStatus {
    pub name: String,
    pub attached_routes: Option<i64>,
    pub conditions: Vec<Condition>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(super) struct GrantSpec {
    pub from: Vec<GrantFrom>,
    pub to: Vec<GrantTo>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(super) struct GrantFrom {
    pub group: String,
    pub kind: String,
    pub namespace: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(super) struct GrantTo {
    pub group: String,
    pub kind: String,
    pub name: Option<String>,
}

impl GrantSpec {
    /// Whether this grant lets `route_kind` in `route_namespace` name `backend`.
    /// The caller checks that the grant is in the backend's namespace.
    pub fn allows(&self, route_kind: &str, route_namespace: &str, backend: &ObjectKey) -> bool {
        self.from.iter().any(|from| {
            from.group == GATEWAY_GROUP
                && from.kind == route_kind
                && from.namespace == route_namespace
        }) && self.to.iter().any(|to| {
            to.group == backend.group
                && to.kind == backend.kind
                && to
                    .name
                    .as_deref()
                    .is_none_or(|name| name.is_empty() || name == backend.name)
        })
    }
}

fn value_match(label: &str, item: &ValueMatch) -> String {
    format!(
        "{label} {} {} {}",
        item.name.as_deref().unwrap_or("(unnamed)"),
        item.match_type.as_deref().unwrap_or("Exact"),
        item.value.as_deref().unwrap_or("(no value)"),
    )
}

/// One match as text. A field the route omits takes the API default.
pub(super) fn match_text(item: &RouteMatch, http: bool) -> String {
    let mut parts = Vec::new();
    if http {
        let path = item.path.as_ref();
        parts.push(format!(
            "{} {}",
            path.and_then(|path| path.match_type.as_deref())
                .unwrap_or("PathPrefix"),
            path.and_then(|path| path.value.as_deref()).unwrap_or("/"),
        ));
    }
    match &item.method {
        Some(MethodMatch::Http(verb)) => parts.push(format!("Method {verb}")),
        Some(MethodMatch::Grpc(method)) => parts.push(format!(
            "{} {}/{}",
            method.match_type.as_deref().unwrap_or("Exact"),
            method.service.as_deref().unwrap_or("any service"),
            method.method.as_deref().unwrap_or("any method"),
        )),
        None if !http => parts.push("Any service and method".into()),
        None => {}
    }
    parts.extend(item.headers.iter().map(|item| value_match("Header", item)));
    parts.extend(
        item.query_params
            .iter()
            .map(|item| value_match("Query", item)),
    );
    parts.join(" · ")
}
