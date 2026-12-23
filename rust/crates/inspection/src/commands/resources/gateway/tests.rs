use super::*;
use crate::commands::FixedClusterAccess;
use crate::models::{
    GatewayBackend, GatewayEndpointState, GatewayFreshness, GatewayGrantState, GatewayObjectState,
    GatewayPortState, GatewayTone,
};
use http::{Request, Response};
use kube::{Client, client::Body};
use serde_json::json;
use std::collections::BTreeMap;

const DENIED: u16 = 403;
const UNAVAILABLE: u16 = 503;
const ROUTE: &str = "/apis/gateway.networking.k8s.io/v1/namespaces/shop/httproutes/web";
const GATEWAY: &str = "/apis/gateway.networking.k8s.io/v1/namespaces/infra/gateways/edge";
const CLASS: &str = "/apis/gateway.networking.k8s.io/v1/gatewayclasses/example";
const GRANTS: &str = "/apis/gateway.networking.k8s.io/v1beta1/namespaces/data/referencegrants";

/// Answers by exact path. Everything else is a 404, as on a real API server.
#[derive(Clone, Default)]
struct Cluster(BTreeMap<String, (u16, Value)>);

impl Cluster {
    /// Discovery with `v1` preferred and `ReferenceGrant` only in `v1beta1`.
    fn installed() -> Self {
        let resource = |name: &str, kind: &str, namespaced: bool| json!({"name": name, "singularName": "", "kind": kind, "namespaced": namespaced, "verbs": ["get", "list"]});
        let version = |version: &str| json!({"groupVersion": format!("{GATEWAY_GROUP}/{version}"), "version": version});
        let list = |version: &str, resources: Value| {
            json!({"kind": "APIResourceList", "apiVersion": "v1",
                "groupVersion": format!("{GATEWAY_GROUP}/{version}"), "resources": resources})
        };
        let v1 = json!([
            resource("gatewayclasses", "GatewayClass", false),
            resource("gateways", "Gateway", true),
            resource("httproutes", "HTTPRoute", true),
            resource("grpcroutes", "GRPCRoute", true),
        ]);
        let v1beta1 = json!([
            resource("httproutes", "HTTPRoute", true),
            resource("referencegrants", "ReferenceGrant", true),
        ]);
        Self::default()
            .with(
                "/apis",
                json!({"kind": "APIGroupList", "apiVersion": "v1", "groups": [{
                    "name": GATEWAY_GROUP, "versions": [version("v1beta1"), version("v1")],
                    "preferredVersion": version("v1"),
                }]}),
            )
            .with(&format!("/apis/{GATEWAY_GROUP}/v1"), list("v1", v1))
            .with(
                &format!("/apis/{GATEWAY_GROUP}/v1beta1"),
                list("v1beta1", v1beta1),
            )
    }

    fn with(mut self, path: &str, body: Value) -> Self {
        self.0.insert(path.into(), (200, body));
        self
    }

    fn denied(mut self, path: &str) -> Self {
        self.0.insert(path.into(), (DENIED, Value::Null));
        self
    }

    fn unavailable(mut self, path: &str) -> Self {
        self.0.insert(path.into(), (UNAVAILABLE, Value::Null));
        self
    }

    fn list(self, path: &str, items: Value) -> Self {
        self.with(
            path,
            json!({"apiVersion": "v1", "kind": "List", "metadata": {}, "items": items}),
        )
    }

    fn service(self, namespace: &str, name: &str, port: i64) -> Self {
        self.with(
            &format!("/api/v1/namespaces/{namespace}/services/{name}"),
            json!({"apiVersion": "v1", "kind": "Service",
                "metadata": {"name": name, "namespace": namespace, "uid": format!("uid-{name}")},
                "spec": {"ports": [{"name": "http", "port": port}, {"name": "metrics", "port": 9090}]}}),
        )
    }

    fn slices(self, namespace: &str, slices: Value) -> Self {
        self.list(&slice_path(namespace), slices)
    }

    async fn inspect(
        self,
        kind: &str,
        namespace: &str,
        name: &str,
    ) -> Result<GatewayInspection, AppError> {
        let service = tower::service_fn(move |request: Request<Body>| {
            let path = request.uri().path().to_owned();
            let (code, body) = self.0.get(&path).cloned().unwrap_or((404, Value::Null));
            let body = if code == 200 {
                body
            } else {
                json!({"kind": "Status", "apiVersion": "v1", "metadata": {}, "status": "Failure",
                    "message": path, "reason": if code == DENIED { "Forbidden" } else { "NotFound" }, "code": code})
            };
            async move {
                Ok::<_, std::convert::Infallible>(
                    Response::builder()
                        .status(code)
                        .body(Body::from(body.to_string().into_bytes()))
                        .expect("test response"),
                )
            }
        });
        let access = FixedClusterAccess::new(Client::new(service, "default")).access();
        gateway_inspection_from(
            &access,
            "prod".into(),
            kind.into(),
            name.into(),
            namespace.into(),
        )
        .await
    }

    async fn route(self) -> GatewayRouteDetailAt {
        let read = self.inspect("HTTPRoute", "shop", "web").await.unwrap();
        GatewayRouteDetailAt(read)
    }
}

struct GatewayRouteDetailAt(GatewayInspection);

impl GatewayRouteDetailAt {
    fn backend(&self) -> &GatewayBackend {
        &self.0.route.as_ref().unwrap().rules[0].backends[0]
    }
}

fn slice_path(namespace: &str) -> String {
    format!("/apis/discovery.k8s.io/v1/namespaces/{namespace}/endpointslices")
}

fn slice(port: &str, endpoints: Value) -> Value {
    json!({"apiVersion": "discovery.k8s.io/v1", "kind": "EndpointSlice",
        "metadata": {"name": port, "labels": {"kubernetes.io/service-name": "api"}},
        "addressType": "IPv4", "ports": [{"name": port, "port": 8080}], "endpoints": endpoints})
}

fn ready_pod(name: &str) -> Value {
    json!({"addresses": ["10.0.0.1"], "conditions": {"ready": true}, "targetRef": {"kind": "Pod", "name": name}})
}

fn condition(kind: &str, status: &str, reason: &str, observed: Option<i64>) -> Value {
    let mut value = json!({"type": kind, "status": status, "reason": reason, "message": "from the controller",
        "lastTransitionTime": "2026-01-01T00:00:00Z"});
    if let Some(observed) = observed {
        value["observedGeneration"] = json!(observed);
    }
    value
}

fn route(parents: Value, rules: Value, statuses: Value) -> Value {
    json!({"apiVersion": "gateway.networking.k8s.io/v1", "kind": "HTTPRoute",
        "metadata": {"name": "web", "namespace": "shop", "uid": "route-uid", "generation": 4},
        "spec": {"parentRefs": parents, "rules": rules}, "status": {"parents": statuses}})
}

fn route_to(backend: Value) -> Value {
    route(json!([]), json!([{"backendRefs": [backend]}]), json!([]))
}

#[tokio::test]
async fn absent_group_is_not_installed_but_denied_reads_are_errors() {
    let absent = Cluster::default().with(
        "/apis",
        json!({"kind": "APIGroupList", "apiVersion": "v1", "groups": []}),
    );
    let read = absent.inspect("HTTPRoute", "shop", "web").await.unwrap();
    assert!(!read.installed && read.api_version.is_none() && read.route.is_none());

    for path in ["/apis", ROUTE] {
        let error = Cluster::installed()
            .denied(path)
            .inspect("HTTPRoute", "shop", "web")
            .await
            .unwrap_err();
        assert_eq!(error.kind, AppErrorKind::Forbidden, "{path}");
    }
}

#[tokio::test]
async fn references_take_api_defaults_and_the_preferred_version() {
    let read = Cluster::installed()
        .with(ROUTE, route(json!([{"name": "edge"}]), json!([{"backendRefs": [{"name": "api", "port": 80}]}]), json!([])))
        .with(
            "/apis/gateway.networking.k8s.io/v1/namespaces/shop/gateways/edge",
            json!({"apiVersion": "gateway.networking.k8s.io/v1", "kind": "Gateway", "metadata": {"name": "edge", "uid": "gw"}}),
        )
        .service("shop", "api", 80)
        .slices("shop", json!([slice("http", json!([ready_pod("a"), ready_pod("a"), {"addresses": ["10.0.0.9"]}]))]))
        .route()
        .await;
    assert_eq!(
        read.0.api_version.as_deref(),
        Some("gateway.networking.k8s.io/v1")
    );
    assert_eq!(read.0.uid.as_deref(), Some("route-uid"));

    let detail = read.0.route.as_ref().unwrap();
    let parent = &detail.parents[0];
    assert_eq!(parent.object.group, GATEWAY_GROUP);
    assert_eq!(parent.object.kind, "Gateway");
    assert_eq!(parent.object.namespace.as_deref(), Some("shop"));
    assert_eq!(parent.object.state, GatewayObjectState::Found);
    // A found parent without controller status is not accepted by implication.
    assert_eq!(parent.verdict.tone, GatewayTone::Warning);
    assert_eq!(parent.verdict.text, "No controller status");
    assert_eq!(detail.rules[0].matches, ["PathPrefix /"]);

    let backend = read.backend();
    assert_eq!(
        (backend.object.group.as_str(), backend.object.kind.as_str()),
        ("", "Service")
    );
    assert_eq!(backend.object.namespace.as_deref(), Some("shop"));
    assert_eq!(backend.port_state, GatewayPortState::Exists);
    assert_eq!(backend.grant, GatewayGrantState::NotRequired);
    // One dual-listed Pod plus one endpoint without a `ready` value.
    assert_eq!(backend.ready_endpoints, 2);
    assert!(!backend.next[0].dynamic);
}

#[tokio::test]
async fn parent_status_is_matched_per_listener_and_labelled_when_stale() {
    let status = |section: &str, conditions: Value| {
        json!({"parentRef": {"group": GATEWAY_GROUP, "kind": "Gateway", "namespace": "infra", "name": "edge", "sectionName": section},
            "controllerName": "example.com/gateway", "conditions": conditions})
    };
    let parent =
        |section: &str| json!({"name": "edge", "namespace": "infra", "sectionName": section});
    let read = Cluster::installed()
        .with(
            ROUTE,
            route(
                json!([
                    parent("http"),
                    parent("https"),
                    parent("admin"),
                    parent("undated")
                ]),
                json!([]),
                json!([
                    status(
                        "http",
                        json!([
                            condition("Accepted", "True", "Accepted", Some(3)),
                            condition("ResolvedRefs", "True", "ResolvedRefs", Some(4))
                        ])
                    ),
                    status(
                        "https",
                        json!([condition(
                            "Accepted",
                            "False",
                            "NoMatchingListenerHostname",
                            Some(4)
                        )])
                    ),
                    status(
                        "admin",
                        json!([
                            condition("Accepted", "True", "Accepted", Some(4)),
                            condition("ResolvedRefs", "False", "BackendNotFound", Some(4))
                        ])
                    ),
                    status(
                        "undated",
                        json!([
                            condition("Accepted", "True", "Accepted", Some(4)),
                            condition("ResolvedRefs", "True", "ResolvedRefs", None)
                        ])
                    ),
                    status(
                        "removed",
                        json!([condition("Accepted", "True", "Accepted", Some(4))])
                    ),
                ]),
            ),
        )
        .denied(GATEWAY)
        .route()
        .await;
    let parents = &read.0.route.as_ref().unwrap().parents;
    assert_eq!(parents.len(), 5);
    assert_eq!(parents[0].conditions[0].freshness, GatewayFreshness::Stale);
    assert_eq!(parents[0].conditions[0].observed_generation, Some(3));
    assert_eq!(
        (parents[0].verdict.tone, parents[0].verdict.text.as_str()),
        (GatewayTone::Warning, "Accepted, stale status")
    );
    assert_eq!(parents[0].object.state, GatewayObjectState::Denied);
    assert_eq!(
        parents[1].verdict.text,
        "Not accepted: NoMatchingListenerHostname"
    );
    assert_eq!(parents[2].verdict.tone, GatewayTone::Error);
    assert!(parents[2].verdict.text.contains("BackendNotFound"));
    assert_eq!(
        (parents[3].verdict.tone, parents[3].verdict.text.as_str()),
        (
            GatewayTone::Warning,
            "Accepted, reference status generation not reported"
        )
    );
    assert!(!parents[4].configured);
    assert_ne!(parents[4].verdict.tone, GatewayTone::Success);
}

#[tokio::test]
async fn missing_backend_offers_the_closest_services() {
    let service =
        |name: &str| json!({"metadata": {"name": name, "namespace": "shop", "uid": name}});
    let read = Cluster::installed()
        .with(ROUTE, route_to(json!({"name": "checkout", "port": 80})))
        .list(
            "/api/v1/namespaces/shop/services",
            json!([
                service("web"),
                service("checkout-v2"),
                service("api"),
                service("cart")
            ]),
        )
        .route()
        .await;
    let backend = read.backend();
    assert_eq!(backend.object.state, GatewayObjectState::Missing);
    assert_eq!(backend.verdict.text, "Service not found");
    let next: Vec<_> = backend.next.iter().map(|next| next.name.as_str()).collect();
    assert_eq!(next, ["checkout-v2", "cart", "api"]);
}

#[tokio::test]
async fn port_and_endpoint_gaps_are_not_reported_as_ready() {
    let base = |port: Value| {
        Cluster::installed()
            .with(ROUTE, route_to(json!({"name": "api", "port": port})))
            .service("shop", "api", 80)
    };
    let wrong_port = base(json!(81)).slices("shop", json!([])).route().await;
    assert_eq!(wrong_port.backend().port_state, GatewayPortState::Missing);
    assert_eq!(wrong_port.backend().verdict.text, "Port not exposed");

    let no_port = base(Value::Null).slices("shop", json!([])).route().await;
    assert_eq!(no_port.backend().port_state, GatewayPortState::Unspecified);

    // Ready endpoints of another Service port do not serve this one.
    let other_port = base(json!(80))
        .slices(
            "shop",
            json!([
                slice("metrics", json!([ready_pod("a")])),
                slice(
                    "http",
                    json!([{"addresses": ["10.0.0.2"], "conditions": {"ready": false}}])
                ),
            ]),
        )
        .route()
        .await;
    assert_eq!(
        other_port.backend().endpoints,
        GatewayEndpointState::NoneReady
    );

    // A slice of an earlier Service with this name does not count, as on the Service's own page.
    let mut earlier = slice("http", json!([ready_pod("a")]));
    earlier["metadata"]["ownerReferences"] =
        json!([{"apiVersion": "v1", "kind": "Service", "name": "api", "uid": "uid-before"}]);
    let replaced = base(json!(80))
        .slices("shop", json!([earlier]))
        .route()
        .await;
    assert_eq!(
        replaced.backend().endpoints,
        GatewayEndpointState::NoneReady
    );

    let denied = base(json!(80)).denied(&slice_path("shop")).route().await;
    assert_eq!(denied.backend().endpoints, GatewayEndpointState::Denied);
    assert_eq!(denied.backend().verdict.tone, GatewayTone::Warning);

    let partial = base(json!(80))
        .with(&slice_path("shop"), json!({"apiVersion": "v1", "kind": "List", "metadata": {"continue": "more"}, "items": []}))
        .route()
        .await;
    assert_eq!(partial.backend().endpoints, GatewayEndpointState::Unknown);

    // More pages can hold more ready targets, so the count is a minimum everywhere.
    let first_page = base(json!(80))
        .with(
            &slice_path("shop"),
            json!({"apiVersion": "v1", "kind": "List", "metadata": {"continue": "more"},
            "items": [slice("http", json!([ready_pod("a"), ready_pod("b")]))]}),
        )
        .route()
        .await;
    assert_eq!(
        first_page.backend().verdict.text,
        "At least 2 ready endpoints"
    );
}

#[tokio::test]
async fn a_route_uses_the_tcp_port_when_udp_shares_its_number() {
    let read = |ports: Value| {
        let mut udp = slice("quic", json!([ready_pod("a")]));
        udp["ports"][0]["protocol"] = json!("UDP");
        Cluster::installed()
            .with(ROUTE, route_to(json!({"name": "api", "port": 443})))
            .with(
                "/api/v1/namespaces/shop/services/api",
                json!({"apiVersion": "v1", "kind": "Service",
                    "metadata": {"name": "api", "namespace": "shop"}, "spec": {"ports": ports}}),
            )
            .slices("shop", json!([udp]))
            .route()
    };
    let udp = json!({"name": "quic", "port": 443, "protocol": "UDP"});
    let both = read(json!([udp, {"name": "https", "port": 443}])).await;
    assert_eq!(both.backend().port_state, GatewayPortState::Exists);
    assert_eq!(both.backend().endpoints, GatewayEndpointState::NoneReady);

    let only_udp = read(json!([udp])).await;
    assert_eq!(only_udp.backend().port_state, GatewayPortState::Missing);
    assert_eq!(only_udp.backend().verdict.tone, GatewayTone::Error);
    assert_eq!(
        only_udp.backend().rows[1].value,
        "443 · Exposed for UDP, not for TCP. This route needs TCP"
    );
}

#[tokio::test]
async fn a_mirror_on_one_backend_is_followed_and_names_that_backend() {
    let mirror = json!({"type": "RequestMirror", "requestMirror": {"backendRef": {"name": "shadow", "port": 80}}});
    let read = Cluster::installed()
        .with(
            ROUTE,
            route_to(json!({"name": "api", "port": 80, "filters": [mirror]})),
        )
        .service("shop", "api", 80)
        .route()
        .await;
    let backends = &read.0.route.as_ref().unwrap().rules[0].backends;
    let row = |index: usize, label: &str| {
        let rows = &backends[index].rows;
        let row = rows.iter().find(|row| row.label == label);
        row.map(|row| row.value.as_str())
    };
    assert_eq!(backends.len(), 2);
    assert_eq!(row(0, "Filters"), Some("RequestMirror"));
    assert!(backends[1].mirror);
    assert_eq!(backends[1].object.state, GatewayObjectState::Missing);
    assert_eq!(row(1, "Mirrors"), Some("Requests to Service shop/api:80"));
}

#[tokio::test]
async fn a_section_of_a_service_parent_is_a_port_name() {
    let parents = json!([
        {"group": "", "kind": "Service", "name": "api", "sectionName": "http"},
        {"name": "edge", "sectionName": "http"},
    ]);
    let read = Cluster::installed()
        .with(ROUTE, route(parents, json!([]), json!([])))
        .route()
        .await;
    let labels: Vec<_> = read
        .0
        .route
        .as_ref()
        .unwrap()
        .parents
        .iter()
        .map(|parent| parent.rows[1].label.as_str())
        .collect();
    assert_eq!(labels, ["Port name", "Listener"]);
}

// Failure mode: the controller that accepts a route hides the one that rejects it.
#[tokio::test]
async fn the_least_favorable_controller_report_on_a_parent_wins() {
    let parent = json!({"name": "edge", "namespace": "infra"});
    let accepted = |generation| condition("Accepted", "True", "Accepted", Some(generation));
    for (other, tone) in [
        (accepted(4), GatewayTone::Success),
        (accepted(3), GatewayTone::Warning),
        (
            condition("Accepted", "False", "NotAllowed", Some(4)),
            GatewayTone::Error,
        ),
    ] {
        let statuses: Vec<_> = [("one", accepted(4)), ("two", other)]
            .into_iter()
            .map(|(name, accepted)| {
                let resolved = condition("ResolvedRefs", "True", "ResolvedRefs", Some(4));
                json!({"parentRef": parent, "controllerName": format!("example.com/{name}"),
                    "conditions": [accepted, resolved]})
            })
            .collect();
        let read = Cluster::installed()
            .with(ROUTE, route(json!([parent]), json!([]), json!(statuses)))
            .denied(GATEWAY)
            .route()
            .await;
        assert_eq!(read.0.route.unwrap().parents[0].verdict.tone, tone);
    }
}

#[tokio::test]
async fn cross_namespace_backends_need_a_matching_grant() {
    let grant = |from_namespace: &str, from_kind: &str, to_name: Option<&str>| {
        json!({"metadata": {"name": "allow", "namespace": "data"}, "spec": {
            "from": [{"group": GATEWAY_GROUP, "kind": from_kind, "namespace": from_namespace}],
            "to": [{"group": "", "kind": "Service", "name": to_name}]}})
    };
    let base = || {
        Cluster::installed()
            .with(
                ROUTE,
                route_to(json!({"name": "api", "namespace": "data", "port": 80})),
            )
            .service("data", "api", 80)
            .slices("data", json!([slice("http", json!([ready_pod("a")]))]))
    };
    for (grants, expected) in [
        (
            json!([grant("shop", "HTTPRoute", None)]),
            GatewayGrantState::Granted,
        ),
        (
            json!([grant("shop", "HTTPRoute", Some("api"))]),
            GatewayGrantState::Granted,
        ),
        (
            json!([grant("shop", "HTTPRoute", Some("db"))]),
            GatewayGrantState::NotGranted,
        ),
        (
            json!([grant("other", "HTTPRoute", None)]),
            GatewayGrantState::NotGranted,
        ),
        (
            json!([grant("shop", "GRPCRoute", None)]),
            GatewayGrantState::NotGranted,
        ),
        (json!([]), GatewayGrantState::NotGranted),
        // A grant that cannot be read may be the one that allows it.
        (
            json!([{"metadata": {"name": "odd"}, "spec": {"from": "x"}}]),
            GatewayGrantState::Unknown,
        ),
    ] {
        let read = base().list(GRANTS, grants.clone()).route().await;
        assert_eq!(read.backend().grant, expected, "{grants}");
        assert_eq!(
            read.backend().verdict.tone == GatewayTone::Success,
            expected == GatewayGrantState::Granted
        );
    }
    let denied = base().denied(GRANTS).route().await;
    assert_eq!(denied.backend().grant, GatewayGrantState::Unknown);
    assert_eq!(denied.backend().verdict.text, "ReferenceGrant unknown");

    // The version that serves ReferenceGrant did not answer, so it may be installed.
    let undiscovered = base()
        .unavailable(&format!("/apis/{GATEWAY_GROUP}/v1beta1"))
        .route()
        .await;
    let backend = undiscovered.backend();
    assert_eq!(backend.grant, GatewayGrantState::Unknown);
    assert_eq!(backend.verdict.text, "ReferenceGrant unknown");
    assert!(
        backend
            .rows
            .iter()
            .any(|row| row.value.contains("discovery is unavailable for")
                && row.value.contains("v1beta1"))
    );
}

#[tokio::test]
async fn grants_are_read_only_for_the_backends_that_are_read() {
    let backends: Vec<_> = (0..65)
        .map(|index| json!({"name": "api", "namespace": format!("ns-{index:02}"), "port": 80}))
        .collect();
    let grants = |namespace: &str| {
        format!("/apis/{GATEWAY_GROUP}/v1beta1/namespaces/{namespace}/referencegrants")
    };
    let read = Cluster::installed()
        .with(
            ROUTE,
            route(json!([]), json!([{"backendRefs": backends}]), json!([])),
        )
        .list(&grants("ns-63"), json!([]))
        .list(&grants("ns-64"), json!([]))
        .route()
        .await;
    let backends = &read.0.route.as_ref().unwrap().rules[0].backends;
    assert_eq!(backends[63].grant, GatewayGrantState::NotGranted);
    assert_eq!(backends[64].object.state, GatewayObjectState::NotRead);
    assert_eq!(backends[64].grant, GatewayGrantState::Unknown);
}

#[tokio::test]
async fn a_cluster_scoped_parent_has_no_namespace() {
    let class = |name: &str| json!({"kind": "GatewayClass", "name": name});
    let read = Cluster::installed()
        .with(
            ROUTE,
            route(
                json!([class("example"), {"name": "edge"}]),
                json!([]),
                json!([{"parentRef": class("removed"), "controllerName": "example.com/gateway", "conditions": []}]),
            ),
        )
        .with(CLASS, self::class())
        .route()
        .await;
    let parents = &read.0.route.as_ref().unwrap().parents;
    let namespaces: Vec<_> = parents
        .iter()
        .map(|parent| parent.object.namespace.as_deref())
        .collect();
    assert_eq!(namespaces, [None, Some("shop"), None]);
    assert_eq!(parents[0].object.state, GatewayObjectState::Found);
}

fn gateway(listener_conditions: Value) -> Value {
    json!({"apiVersion": "gateway.networking.k8s.io/v1", "kind": "Gateway",
        "metadata": {"name": "edge", "namespace": "infra", "generation": 2},
        "spec": {"gatewayClassName": "example", "listeners": [{"name": "https", "port": 443, "protocol": "HTTPS",
            "tls": {"certificateRefs": [{"name": "edge-cert"}]}}]},
        "status": {"addresses": [{"type": "IPAddress", "value": "192.0.2.10"}],
            "conditions": [condition("Programmed", "True", "Programmed", Some(2))],
            "listeners": [{"name": "https", "attachedRoutes": 1, "conditions": listener_conditions}]}})
}

fn class() -> Value {
    json!({"apiVersion": "gateway.networking.k8s.io/v1", "kind": "GatewayClass", "metadata": {"name": "example", "generation": 1},
        "spec": {"controllerName": "example.com/gateway"},
        "status": {"conditions": [condition("Accepted", "True", "Accepted", Some(1))]}})
}

#[tokio::test]
async fn unprogrammed_listener_offers_its_certificate_and_class() {
    let read = Cluster::installed()
        .with(
            GATEWAY,
            gateway(json!([
                condition("Programmed", "False", "Invalid", Some(2)),
                condition("ResolvedRefs", "False", "InvalidCertificateRef", Some(2)),
            ])),
        )
        .with(CLASS, class())
        .inspect("Gateway", "infra", "edge")
        .await
        .unwrap();
    let detail = read.gateway.unwrap();
    assert_eq!(
        detail.class.controller_name.as_deref(),
        Some("example.com/gateway")
    );
    assert_eq!(detail.assigned_addresses, ["IPAddress 192.0.2.10"]);
    let listener = &detail.listeners[0];
    assert_eq!(listener.verdict.text, "Not programmed: Invalid");
    let next: Vec<_> = listener
        .next
        .iter()
        .map(|next| {
            (
                next.resource_kind.kind.as_str(),
                next.name.as_str(),
                next.namespace.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        next,
        [
            ("Secret", "edge-cert", Some("infra")),
            ("GatewayClass", "example", None)
        ]
    );
}

#[tokio::test]
async fn a_listener_conflict_of_an_older_generation_is_stale() {
    for (observed, expected) in [
        (1, "Conflicted: ProtocolConflict (stale status)"),
        (2, "Conflicted: ProtocolConflict"),
    ] {
        let conflict = condition("Conflicted", "True", "ProtocolConflict", Some(observed));
        let read = Cluster::installed()
            .with(GATEWAY, gateway(json!([conflict])))
            .inspect("Gateway", "infra", "edge")
            .await
            .unwrap();
        let listener = &read.gateway.unwrap().listeners[0];
        assert_eq!(listener.verdict.text, expected);
    }
}

#[tokio::test]
async fn every_gap_of_a_route_list_is_kept() {
    let prefix = "/apis/gateway.networking.k8s.io/v1";
    let read = Cluster::installed()
        .with(GATEWAY, gateway(json!([])))
        .denied(&format!("{prefix}/httproutes"))
        .with(
            &format!("{prefix}/namespaces/infra/httproutes"),
            json!({"apiVersion": "v1", "kind": "List", "metadata": {"continue": "more"}, "items": [
                {"metadata": {"name": "odd", "namespace": "infra"}, "spec": {"parentRefs": "none"}},
            ]}),
        )
        .list(&format!("{prefix}/grpcroutes"), json!([]))
        .inspect("Gateway", "infra", "edge")
        .await
        .unwrap();
    assert_eq!(
        read.gateway.unwrap().route_gaps,
        [
            "HTTPRoute: listing all namespaces is denied, so only infra was checked",
            "HTTPRoute: only the first 1 read",
            "HTTPRoute: some routes could not be read",
        ]
    );
}

#[tokio::test]
async fn attached_routes_fall_back_to_the_gateway_namespace_when_denied() {
    let prefix = "/apis/gateway.networking.k8s.io/v1";
    let named = |name: &str, parent: Value| json!({"metadata": {"name": name, "namespace": "infra", "generation": 1}, "spec": {"parentRefs": [parent]}});
    let read = Cluster::installed()
        .with(
            GATEWAY,
            gateway(json!([condition(
                "Programmed",
                "True",
                "Programmed",
                Some(2)
            )])),
        )
        .with(CLASS, class())
        .denied(&format!("{prefix}/httproutes"))
        .list(
            &format!("{prefix}/namespaces/infra/httproutes"),
            json!([
                named("mine", json!({"name": "edge"})),
                named("elsewhere", json!({"name": "edge", "namespace": "other"})),
                named(
                    "mesh",
                    json!({"group": "", "kind": "Service", "name": "edge"})
                ),
            ]),
        )
        .list(&format!("{prefix}/grpcroutes"), json!([]))
        .inspect("Gateway", "infra", "edge")
        .await
        .unwrap();
    let detail = read.gateway.unwrap();
    let listed: Vec<_> = detail
        .routes
        .iter()
        .map(|route| route.target.name.as_str())
        .collect();
    assert_eq!(listed, ["mine"]);
    assert_eq!(
        detail.route_gaps,
        ["HTTPRoute: listing all namespaces is denied, so only infra was checked"]
    );
    assert_eq!(detail.listeners[0].verdict.tone, GatewayTone::Success);
}
