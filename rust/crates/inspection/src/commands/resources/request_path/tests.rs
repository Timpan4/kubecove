use super::*;
use crate::commands::FixedClusterAccess;
use http::{Method, Request, Response, StatusCode};
use kube::client::Body;
use serde_json::{Value, json};
use std::collections::HashMap;

/// API answers by resource plural, or `plural/name` for one object. An absent list is
/// empty and an absent object is not found.
#[derive(Default, Clone)]
struct Cluster {
    answers: HashMap<String, (StatusCode, Value)>,
}

impl Cluster {
    fn list(mut self, plural: &str, items: Vec<Value>) -> Self {
        self.answers.insert(
            plural.into(),
            (StatusCode::OK, json!({"metadata": {}, "items": items})),
        );
        self
    }

    fn truncated_list(mut self, plural: &str, items: Vec<Value>) -> Self {
        let page = json!({"metadata": {"continue": "next"}, "items": items});
        self.answers.insert(plural.into(), (StatusCode::OK, page));
        self
    }

    fn object(mut self, key: &str, body: Value) -> Self {
        self.answers.insert(key.into(), (StatusCode::OK, body));
        self
    }

    fn denied(mut self, key: &str) -> Self {
        self.answers.insert(
            key.into(),
            (StatusCode::FORBIDDEN, status(403, "Forbidden")),
        );
        self
    }

    fn answer(&self, request: &Request<Body>) -> (StatusCode, Value) {
        assert_eq!(request.method(), Method::GET);
        let (_, key) = request
            .uri()
            .path()
            .split_once("/namespaces/shop/")
            .expect("every read stays in the namespace");
        let query = request.uri().query().unwrap_or_default();
        if !key.contains('/') {
            assert!(query.contains("limit="), "unbounded list: {key}?{query}");
        }
        // The API applies the Service selector. The unfiltered Pod list has its own key.
        let key = if key == "pods" && !query.contains("labelSelector=") {
            "all-pods"
        } else {
            key
        };
        if let Some(answer) = self.answers.get(key) {
            return answer.clone();
        }
        if key.contains('/') {
            (StatusCode::NOT_FOUND, status(404, "NotFound"))
        } else {
            (StatusCode::OK, json!({"metadata": {}, "items": []}))
        }
    }

    async fn follow(self, kind: &str, uid: Option<&str>) -> Result<RequestPath, AppError> {
        let service = tower::service_fn(move |request: Request<Body>| {
            let (status, body) = self.answer(&request);
            async move {
                let mut response = Response::new(Body::from(body.to_string().into_bytes()));
                *response.status_mut() = status;
                Ok::<_, std::convert::Infallible>(response)
            }
        });
        let cancellations = BackendCancellationRegistry::default();
        FixedClusterAccess::new(Client::new(service, "default"))
            .scope()
            .run(get_request_path(
                "test".into(),
                kind.into(),
                "web".into(),
                "shop".into(),
                uid.map(Into::into),
                None,
                None,
                None,
                State::new(&cancellations),
            ))
            .await
    }

    async fn service(self) -> ServicePath {
        let mut path = self.follow("Service", Some("svc")).await.unwrap();
        assert_eq!(path.services.len(), 1);
        path.services.remove(0)
    }
}

fn status(code: u16, reason: &str) -> Value {
    json!({"kind": "Status", "apiVersion": "v1", "metadata": {}, "status": "Failure", "message": reason, "reason": reason, "code": code})
}

fn service(spec: Value) -> Value {
    named_service("web", spec)
}

fn named_service(name: &str, spec: Value) -> Value {
    json!({"apiVersion": "v1", "kind": "Service", "metadata": {"name": name, "namespace": "shop", "uid": "svc"}, "spec": spec})
}

fn http_service(target: Value) -> Value {
    service(
        json!({"type": "ClusterIP", "clusterIP": "10.0.0.1", "selector": {"app": "web", "tier": "front"},
        "ports": [{"name": "http", "port": 80, "targetPort": target}]}),
    )
}

fn pod(name: &str, port_name: &str, port: i32, ready: bool) -> Value {
    let condition = if ready {
        json!({"type": "Ready", "status": "True"})
    } else {
        json!({"type": "Ready", "status": "False", "reason": "ContainersNotReady", "message": "containers with unready status: [web]"})
    };
    json!({
        "metadata": {"name": name, "namespace": "shop", "uid": format!("uid-{name}"), "labels": {"app": "web", "tier": "front"}},
        "spec": {"containers": [{"name": "web", "env": [{"name": "TOKEN", "value": "sensitive"}],
            "ports": [{"name": port_name, "containerPort": port}]}]},
        "status": {"phase": "Running", "conditions": [condition]}
    })
}

fn slice(name: &str, owner_uid: Option<&str>, port: i32, endpoints: &[(&str, bool)]) -> Value {
    let owners: Vec<_> = owner_uid
        .into_iter()
        .map(|uid| json!({"apiVersion": "v1", "kind": "Service", "name": "web", "uid": uid, "controller": true}))
        .collect();
    let endpoints: Vec<_> = endpoints
        .iter()
        .map(|(pod, ready)| {
            json!({"addresses": ["10.1.0.1"], "conditions": {"ready": ready},
                "targetRef": {"kind": "Pod", "namespace": "shop", "name": pod, "uid": format!("uid-{pod}")}})
        })
        .collect();
    json!({
        "metadata": {"name": name, "namespace": "shop", "uid": name,
            "labels": {"kubernetes.io/service-name": "web"}, "ownerReferences": owners},
        "addressType": "IPv4",
        "ports": [{"name": "http", "port": port, "protocol": "TCP"}],
        "endpoints": endpoints
    })
}

fn healthy() -> Cluster {
    Cluster::default()
        .object("services/web", http_service(json!("http")))
        .list("pods", vec![pod("a", "http", 8080, true)])
        .list(
            "endpointslices",
            vec![slice("web-1", Some("svc"), 8080, &[("a", true)])],
        )
}

fn step<'a>(path: &'a ServicePath, label: &str) -> &'a crate::models::PathStep {
    path.steps
        .iter()
        .find(|step| step.label == label)
        .unwrap_or_else(|| panic!("no step {label} in {:?}", path.steps))
}

fn codes(path: &ServicePath) -> Vec<(PathFindingCode, PathFindingSeverity)> {
    path.findings
        .iter()
        .map(|finding| (finding.code, finding.severity))
        .collect()
}

use PathFindingCode as Code;
use PathFindingSeverity::{Break, Unverified, Warning};

#[tokio::test]
async fn a_complete_path_has_no_finding_and_claims_no_traffic() {
    let path = healthy().service().await;
    assert_eq!(path.findings, []);
    assert_eq!(
        path.summary,
        "No break found on the path to Service shop/web."
    );
    assert_eq!(step(&path, "Pods").value, "1 matched, 1 ready");
    assert_eq!(
        step(&path, "Port http").value,
        "80/TCP to targetPort http: 8080 on 1 Pod. EndpointSlices publish 8080"
    );
    assert_eq!(
        step(&path, "Endpoints").value,
        "1 ready, 1 serving, 0 terminating"
    );
    let wire = serde_json::to_string(&path).unwrap();
    assert!(!wire.contains("sensitive"));
}

#[tokio::test]
async fn a_selector_mismatch_names_the_closest_pod_and_its_differing_label() {
    let mut other = pod("a", "http", 8080, true);
    other["metadata"]["labels"]["tier"] = json!("frontend");
    let path = healthy()
        .list("pods", vec![])
        .list("all-pods", vec![other])
        .list(
            "endpointslices",
            vec![slice("web-1", Some("svc"), 8080, &[])],
        )
        .service()
        .await;
    assert_eq!(codes(&path), [(Code::SelectorMatchesNoPod, Break)]);
    let finding = &path.findings[0];
    assert!(
        finding
            .message
            .ends_with("The closest Pod is a: tier is frontend, not front.")
    );
    assert_eq!(finding.next.as_ref().unwrap().uid.as_deref(), Some("uid-a"));
}

#[tokio::test]
async fn the_closest_pod_of_a_truncated_list_is_only_the_closest_one_read() {
    let mut other = pod("a", "http", 8080, true);
    other["metadata"]["labels"]["tier"] = json!("frontend");
    let path = healthy()
        .list("pods", vec![])
        .truncated_list("all-pods", vec![other])
        .service()
        .await;
    let message = &path.findings[0].message;
    assert!(
        message.ends_with("The closest of the first 1 Pods is a: tier is frontend, not front."),
        "{message}"
    );
}

#[tokio::test]
async fn an_empty_first_page_of_pods_cannot_prove_a_selector_mismatch() {
    let mut other = pod("a", "http", 8080, true);
    other["metadata"]["labels"]["tier"] = json!("frontend");
    let path = healthy()
        .truncated_list("pods", vec![])
        .list("all-pods", vec![other])
        .service()
        .await;
    assert_eq!(codes(&path), [(Code::SelectorMatchesNoPod, Unverified)]);
    assert_eq!(path.findings[0].next, None);
    assert_eq!(
        step(&path, "Pods").value,
        "None in the first page. More exist."
    );
}

#[tokio::test]
async fn a_ready_pod_without_the_named_target_port_is_a_port_break() {
    let path = healthy()
        .list("pods", vec![pod("a", "web", 8080, true)])
        .service()
        .await;
    assert_eq!(codes(&path), [(Code::NamedPortMissing, Break)]);
    assert_eq!(step(&path, "Pods").value, "1 matched, 1 ready");
    assert_eq!(path.findings[0].next.as_ref().unwrap().name, "a");
}

#[tokio::test]
async fn an_undeclared_numeric_target_is_only_a_warning() {
    let path = healthy()
        .object("services/web", http_service(json!(9999)))
        .list(
            "endpointslices",
            vec![slice("web-1", Some("svc"), 9999, &[("a", true)])],
        )
        .service()
        .await;
    assert_eq!(codes(&path), [(Code::PortNotDeclared, Warning)]);
    assert!(path.findings[0].message.contains("optional"));
}

#[tokio::test]
async fn an_omitted_target_port_uses_the_service_port_and_the_protocol_must_match() {
    let mut udp = pod("a", "dns", 53, true);
    udp["spec"]["containers"][0]["ports"][0]["protocol"] = json!("UDP");
    let ports = |protocol: &str| {
        service(json!({"selector": {"app": "web"}, "ports": [{"port": 53, "protocol": protocol}]}))
    };
    let mut published = slice("web-1", Some("svc"), 53, &[("a", true)]);
    published["ports"] = json!([{"port": 53, "protocol": "UDP"}, {"port": 53, "protocol": "TCP"}]);
    let cluster = healthy()
        .list("pods", vec![udp])
        .list("endpointslices", vec![published]);
    let matching = cluster
        .clone()
        .object("services/web", ports("UDP"))
        .service()
        .await;
    assert!(step(&matching, "Port 53").value.contains("53 on 1 Pod"));
    let other = cluster.object("services/web", ports("TCP")).service().await;
    assert_eq!(codes(&other), [(Code::PortNotDeclared, Warning)]);
}

#[tokio::test]
async fn named_ports_resolve_on_each_pod_including_sidecars() {
    let mut sidecar = pod("c", "other", 1, true);
    sidecar["spec"]["initContainers"] = json!([
        {"name": "setup", "ports": [{"name": "http", "containerPort": 1111}]},
        {"name": "proxy", "restartPolicy": "Always", "ports": [{"name": "http", "containerPort": 7070}]}
    ]);
    let pods = vec![
        pod("a", "http", 8080, true),
        pod("b", "http", 9090, true),
        sidecar,
        pod("d", "gone", 1, true),
    ];
    let path = healthy().list("pods", pods).service().await;
    let value = &step(&path, "Port http").value;
    assert!(
        value.contains("7070 on 1 Pod, 8080 on 1 Pod, 9090 on 1 Pod, missing on 1 Pod"),
        "{value}"
    );
    assert_eq!(codes(&path), [(Code::NamedPortMissing, Warning)]);
    assert_eq!(path.findings[0].next.as_ref().unwrap().name, "d");
}

#[tokio::test]
async fn unready_pods_report_their_condition_and_hide_the_empty_endpoints_it_causes() {
    let path = healthy()
        .list("pods", vec![pod("a", "http", 8080, false)])
        .list(
            "endpointslices",
            vec![slice("web-1", Some("svc"), 8080, &[("a", false)])],
        )
        .service()
        .await;
    assert_eq!(codes(&path), [(Code::NoReadyPod, Break)]);
    let message = &path.findings[0].message;
    assert!(message.contains("ContainersNotReady, containers with unready status: [web]"));
}

#[tokio::test]
async fn a_service_that_publishes_unready_addresses_is_not_broken_by_them() {
    let mut published = http_service(json!("http"));
    published["spec"]["publishNotReadyAddresses"] = json!(true);
    let path = healthy()
        .object("services/web", published)
        .list("pods", vec![pod("a", "http", 8080, false)])
        .service()
        .await;
    assert_eq!(codes(&path), [(Code::NoReadyPod, Warning)]);
}

#[tokio::test]
async fn a_ready_pod_without_endpoints_breaks_at_the_endpoints() {
    let path = healthy().list("endpointslices", vec![]).service().await;
    assert_eq!(codes(&path), [(Code::EndpointsMissing, Break)]);
}

#[tokio::test]
async fn ready_endpoints_of_another_port_do_not_serve_this_one() {
    let mut two_ports = http_service(json!("http"));
    two_ports["spec"]["ports"] = json!([
        {"name": "http", "port": 80, "targetPort": "http"},
        {"name": "admin", "port": 81, "targetPort": "admin"}
    ]);
    // The ready Pod lacks the port `http`, and the Pod that has it is not ready.
    let mut admin = slice("web-admin", Some("svc"), 9000, &[("a", true)]);
    admin["ports"][0]["name"] = json!("admin");
    let cluster = healthy().object("services/web", two_ports).list(
        "pods",
        vec![pod("a", "admin", 9000, true), pod("b", "http", 8080, false)],
    );
    let slices = vec![slice("web-1", Some("svc"), 8080, &[("b", false)]), admin];
    let path = cluster
        .clone()
        .list("endpointslices", slices.clone())
        .service()
        .await;
    assert_eq!(
        step(&path, "Endpoints").value,
        "1 ready, 1 serving, 0 terminating"
    );
    let first = &path.findings[0];
    assert_eq!(
        (first.code, first.severity),
        (Code::EndpointsMissing, Break)
    );
    assert!(
        first
            .message
            .starts_with("Port http has no ready endpoint.")
    );

    let partial = cluster
        .truncated_list("endpointslices", slices)
        .service()
        .await;
    assert!(
        partial
            .findings
            .iter()
            .all(|finding| finding.severity != Break)
    );
}

#[tokio::test]
async fn terminating_endpoints_that_still_serve_are_no_break() {
    let mut leaving = pod("a", "http", 8080, true);
    leaving["metadata"]["deletionTimestamp"] = json!("2026-12-23T08:00:00Z");
    let mut draining = slice("web-1", Some("svc"), 8080, &[("a", false)]);
    draining["endpoints"][0]["conditions"] =
        json!({"ready": false, "serving": true, "terminating": true});
    let cluster = |service: Value, slice: &Value| {
        healthy()
            .object("services/web", service)
            .list("pods", vec![leaving.clone()])
            .list("endpointslices", vec![slice.clone()])
    };
    let served = cluster(http_service(json!("http")), &draining)
        .service()
        .await;
    assert_eq!(
        codes(&served),
        [
            (Code::NoReadyPod, Warning),
            (Code::EndpointsMissing, Warning)
        ]
    );
    for finding in &served.findings {
        assert!(finding.message.ends_with(evaluate::DRAINING), "{finding:?}");
    }

    // One that no longer serves gets no traffic, and a headless Service resolves ready ones only.
    let mut stopped = draining.clone();
    stopped["endpoints"][0]["conditions"]["serving"] = json!(false);
    let mut headless = http_service(json!("http"));
    headless["spec"]["clusterIP"] = json!("None");
    for broken in [
        cluster(http_service(json!("http")), &stopped),
        cluster(headless, &draining),
    ] {
        assert!(codes(&broken.service().await).contains(&(Code::NoReadyPod, Break)));
    }

    // The endpoint that serves does not publish this port.
    let mut other = draining.clone();
    other["ports"][0]["name"] = json!("admin");
    let path = cluster(http_service(json!("http")), &other).service().await;
    assert_eq!(
        path.findings[0].message,
        "Port http has no endpoint that serves. The terminating endpoints that still serve do not publish it."
    );
    assert_eq!(path.findings[0].severity, Break);
}

#[tokio::test]
async fn slices_that_were_not_all_read_only_describe_the_ones_that_were() {
    let mut admin = slice("web-admin", Some("svc"), 9000, &[("a", true)]);
    admin["ports"][0]["name"] = json!("admin");
    let path = healthy()
        .truncated_list("endpointslices", vec![admin])
        .service()
        .await;
    assert!(
        step(&path, "Port http")
            .value
            .ends_with("The EndpointSlices read publish no port for it. More exist"),
    );
    assert_eq!(codes(&path), [(Code::EndpointsMissing, Unverified)]);
    assert_eq!(
        path.findings[0].message,
        "Port http has no ready endpoint in the EndpointSlices read. More exist, so it is unverified."
    );
}

#[tokio::test]
async fn a_pod_that_appeared_after_the_selector_read_is_not_the_closest_mismatch() {
    let path = healthy()
        .list("pods", vec![])
        .list("all-pods", vec![pod("a", "http", 8080, true)])
        .service()
        .await;
    assert!(
        path.findings[0]
            .message
            .ends_with("matches no Pod in namespace shop.")
    );
}

#[tokio::test]
async fn parallel_ports_each_keep_their_own_break() {
    let mut ports = http_service(json!("http"));
    ports["spec"]["ports"] = json!([
        {"name": "admin", "port": 81, "targetPort": "gone"},
        {"name": "metrics", "port": 82, "targetPort": 9000},
        {"name": "http", "port": 80, "targetPort": "http"}
    ]);
    let mut unready = slice("web-2", Some("svc"), 9000, &[("b", false)]);
    unready["ports"][0]["name"] = json!("metrics");
    let path = healthy()
        .object("services/web", ports)
        .list(
            "endpointslices",
            vec![slice("web-1", Some("svc"), 8080, &[("a", true)]), unready],
        )
        .service()
        .await;
    let breaks: Vec<_> = path
        .findings
        .iter()
        .filter(|finding| finding.severity == Break)
        .map(|finding| (finding.code, finding.message.split(' ').nth(1).unwrap()))
        .collect();
    assert_eq!(
        breaks,
        [
            (Code::NamedPortMissing, "admin"),
            (Code::EndpointsMissing, "metrics")
        ]
    );
}

#[tokio::test]
async fn a_slice_on_the_old_target_port_is_outdated_only_where_the_target_is_known() {
    let stale = slice("web-1", Some("svc"), 9090, &[("a", true)]);
    for target in [json!(8080), json!("http")] {
        let path = healthy()
            .object("services/web", http_service(target))
            .list("endpointslices", vec![stale.clone()])
            .service()
            .await;
        assert_eq!(codes(&path), [(Code::EndpointsOutdated, Warning)]);
        let message = &path.findings[0].message;
        assert!(
            message.contains("9090 instead of 8080 for 1 ready Pod"),
            "{message}"
        );
    }

    // The Pod behind a named target could not be read, so its number is unknown.
    let unread = healthy()
        .denied("pods")
        .list("endpointslices", vec![stale.clone()])
        .service()
        .await;
    assert_eq!(codes(&unread), [(Code::ReadIncomplete, Unverified)]);

    // Another writer chooses its own ports, with or without a selector.
    let unowned = slice("web-1", None, 9090, &[("a", true)]);
    let mut other = stale.clone();
    other["metadata"]["labels"]["endpointslice.kubernetes.io/managed-by"] = json!("example.com");
    for slice in [unowned, other] {
        let path = healthy()
            .list("endpointslices", vec![slice])
            .service()
            .await;
        assert_eq!(path.findings, []);
    }
    let mut selectorless = http_service(json!(8080));
    selectorless["spec"]["selector"] = Value::Null;
    let path = healthy()
        .object("services/web", selectorless)
        .list("endpointslices", vec![stale])
        .service()
        .await;
    assert_eq!(path.findings, []);
}

#[tokio::test]
async fn slices_match_by_service_uid_and_endpoints_by_pod_uid() {
    let path = healthy()
        .list(
            "endpointslices",
            vec![
                slice(
                    "web-v4",
                    Some("svc"),
                    8080,
                    &[("a", true), ("replaced", true)],
                ),
                slice("web-v6", Some("svc"), 8080, &[("a", true)]),
                slice("web-old", Some("old-svc"), 8080, &[("older", true)]),
            ],
        )
        .service()
        .await;
    assert_eq!(
        step(&path, "Endpoints").value,
        "2 ready, 2 serving, 0 terminating",
        "a dual-stack Pod counts once and the old Service's slice is left out"
    );
    assert!(step(&path, "EndpointSlices").value.contains("1 left out"));
    assert_eq!(codes(&path), [(Code::EndpointsOutdated, Warning)]);
}

#[tokio::test]
async fn denied_reads_leave_the_rest_visible_and_unverified() {
    let path = healthy().denied("pods").service().await;
    assert_eq!(codes(&path), [(Code::ReadIncomplete, Unverified)]);
    assert!(path.findings[0].message.contains("permission denied"));
    assert!(step(&path, "Endpoints").value.starts_with("1 ready"));
    assert_eq!(
        path.summary,
        "No break found in the parts of the path to Service shop/web that could be read."
    );

    let path = healthy()
        .denied("endpointslices")
        .denied("networkpolicies")
        .service()
        .await;
    assert_eq!(codes(&path), [(Code::ReadIncomplete, Unverified)]);
    assert_eq!(step(&path, "Pods").value, "1 matched, 1 ready");
    assert_eq!(
        step(&path, "NetworkPolicies").value,
        "Unverified: permission denied"
    );
}

#[tokio::test]
async fn truncated_pods_are_marked_and_cannot_prove_a_break() {
    let pods = (0..12)
        .map(|index| pod(&format!("p{index}"), "web", 8080, false))
        .collect();
    let path = healthy().truncated_list("pods", pods).service().await;
    let pods = step(&path, "Pods");
    assert_eq!(pods.value, "First 12 matched, 0 ready. More exist.");
    assert_eq!((pods.objects.len(), pods.omitted), (10, 2));
    assert!(
        path.findings
            .iter()
            .all(|finding| finding.severity != Break)
    );
}

#[tokio::test]
async fn services_without_a_selector_or_cluster_ip_have_their_own_wording() {
    let external = service(json!({"type": "ExternalName", "externalName": "db.example.com"}));
    // Every related list is refused, so any read would leave a finding.
    let path = Cluster::default()
        .object("services/web", external)
        .denied("pods")
        .denied("endpointslices")
        .service()
        .await;
    assert_eq!((path.findings.len(), path.steps.len()), (0, 0));
    assert_eq!(
        path.summary,
        "Service shop/web is an ExternalName: there is nothing to follow inside the cluster."
    );
    assert!(path.note.unwrap().contains("db.example.com"));

    let selectorless = service(json!({"clusterIP": "10.0.0.1", "ports": [{"port": 80}]}));
    let cluster = Cluster::default().object("services/web", selectorless);
    let mut managed = slice("web-1", None, 8080, &[("a", true)]);
    managed["ports"] = json!([{"port": 8080}]);
    let path = cluster
        .clone()
        .list("endpointslices", vec![managed])
        .service()
        .await;
    assert_eq!(path.findings, []);
    assert!(path.note.unwrap().starts_with("No selector"));

    // kube-proxy skips a slice port without a number, so nothing answers on this one.
    let mut unnumbered = slice("web-1", None, 8080, &[("a", true)]);
    unnumbered["ports"] = json!([{"name": ""}]);
    let path = cluster
        .clone()
        .list("endpointslices", vec![unnumbered])
        .service()
        .await;
    assert_eq!(codes(&path), [(Code::EndpointsMissing, Break)]);

    // Nothing answers without endpoints, whoever manages them. A partial list proves nothing.
    let empty = cluster.clone().service().await;
    assert_eq!(codes(&empty), [(Code::EndpointsMissing, Break)]);
    let partial = cluster
        .truncated_list("endpointslices", vec![])
        .service()
        .await;
    assert_eq!(codes(&partial), [(Code::EndpointsMissing, Unverified)]);

    let mut headless = http_service(json!("missing"));
    headless["spec"]["clusterIP"] = json!("None");
    let path = healthy().object("services/web", headless).service().await;
    assert!(path.note.as_ref().unwrap().starts_with("Headless"));
    assert_eq!(codes(&path), [(Code::NamedPortMissing, Warning)]);
}

#[tokio::test]
async fn policies_that_select_the_pods_are_listed_without_a_verdict() {
    let policy = |name: &str, selector: Value| json!({"metadata": {"name": name, "namespace": "shop", "uid": name}, "spec": {"podSelector": selector}});
    let path = healthy()
        .list(
            "networkpolicies",
            vec![
                policy("everything", json!({})),
                policy("expression", json!({"matchExpressions": [{"key": "tier", "operator": "In", "values": ["front"]}]})),
                policy("other", json!({"matchLabels": {"app": "db"}})),
            ],
        )
        .service()
        .await;
    let step = step(&path, "NetworkPolicies");
    let names: Vec<_> = step.objects.iter().map(|item| item.name.as_str()).collect();
    assert_eq!(names, ["everything", "expression"]);
    assert!(step.value.contains("may restrict traffic. Not evaluated."));
    assert_eq!(path.findings, []);

    // A policy on a later page can still select them.
    let other = policy("other", json!({"matchLabels": {"app": "db"}}));
    let partial = healthy()
        .truncated_list("networkpolicies", vec![other])
        .service()
        .await;
    assert_eq!(
        self::step(&partial, "NetworkPolicies").value,
        "None of the policies read selects these Pods. More policies exist."
    );
}

#[tokio::test]
async fn ingress_routes_see_missing_backends_and_only_their_own_port() {
    let backend = |service: &str, port: Value| json!({"service": {"name": service, "port": port}});
    let ingress = json!({
        "metadata": {"name": "web", "namespace": "shop", "uid": "ing"},
        "spec": {
            "defaultBackend": {"resource": {"apiGroup": "example.com", "kind": "Bucket", "name": "static"}},
            "rules": [{"host": "shop.example.com", "http": {"paths": [
                {"path": "/", "pathType": "Prefix", "backend": backend("web", json!({"name": "http"}))},
                {"path": "/admin", "pathType": "Exact", "backend": backend("web", json!({"number": 81}))},
                {"path": "/port", "pathType": "Exact", "backend": backend("web", json!({"number": 82}))},
                {"path": "/gone", "pathType": "Exact", "backend": backend("gone", json!({"number": 80}))},
                {"path": "/hidden", "pathType": "Exact", "backend": backend("hidden", json!({"number": 80}))},
                {"path": "/manual", "pathType": "Exact", "backend": backend("manual", json!({"number": 80}))}
            ]}}]
        }
    });
    let mut two_ports = http_service(json!("http"));
    two_ports["spec"]["ports"] = json!([
        {"name": "http", "port": 80, "targetPort": "http"},
        {"name": "admin", "port": 81, "targetPort": "admin"},
        {"name": "unused", "port": 83, "targetPort": "unused"}
    ]);
    let path = healthy()
        .object("ingresses/web", ingress)
        .object("services/web", two_ports)
        .object(
            "services/manual",
            named_service(
                "manual",
                json!({"clusterIP": "10.0.0.2", "ports": [{"port": 80}]}),
            ),
        )
        .denied("services/hidden")
        .follow("Ingress", Some("ing"))
        .await
        .unwrap();
    let routes: Vec<_> = path
        .routes
        .iter()
        .map(|route| {
            (
                route.label.as_str(),
                route
                    .finding
                    .as_ref()
                    .map(|item| (item.code, item.severity)),
            )
        })
        .collect();
    assert_eq!(
        routes,
        [
            ("shop.example.com/ (Prefix)", None),
            (
                "shop.example.com/admin (Exact)",
                Some((Code::NamedPortMissing, Break))
            ),
            (
                "shop.example.com/port (Exact)",
                Some((Code::BackendPortMissing, Break))
            ),
            (
                "shop.example.com/gone (Exact)",
                Some((Code::BackendServiceMissing, Break))
            ),
            (
                "shop.example.com/hidden (Exact)",
                Some((Code::ReadIncomplete, Unverified))
            ),
            (
                "shop.example.com/manual (Exact)",
                Some((Code::EndpointsMissing, Break))
            ),
            (
                "Default backend",
                Some((Code::BackendUnsupported, Unverified))
            ),
        ]
    );
    // Another route breaks, so the clear outcome must name the backend it is about.
    let clear: Vec<_> = path
        .routes
        .iter()
        .map(|route| route.clear.as_deref())
        .collect();
    assert_eq!(
        clear[0],
        Some("No break found on the path to Service shop/web.")
    );
    assert!(clear[1..].iter().all(Option::is_none));
    assert_eq!(path.services.len(), 2);
    assert_eq!(
        path.services[0].summary,
        "The path to Service shop/web breaks."
    );
    let labels = path.services[0]
        .steps
        .iter()
        .map(|step| step.label.as_str());
    assert!(!labels.into_iter().any(|label| label == "Port unused"));
}

#[tokio::test]
async fn an_ingress_follows_the_tcp_port_when_udp_shares_its_number() {
    let path = |path: &str, port: i32| {
        json!({"path": path, "pathType": "Exact",
            "backend": {"service": {"name": "web", "port": {"number": port}}}})
    };
    let ingress = json!({
        "metadata": {"name": "web", "namespace": "shop", "uid": "ing"},
        "spec": {"rules": [{"http": {"paths": [path("/", 80), path("/udp", 53)]}}]}
    });
    let mut service = http_service(json!(8080));
    service["spec"]["ports"] = json!([
        {"name": "quic", "port": 80, "targetPort": 8080, "protocol": "UDP"},
        {"name": "http", "port": 80, "targetPort": 8080},
        {"name": "dns", "port": 53, "protocol": "UDP"}
    ]);
    // Only the UDP port has ready endpoints.
    let mut udp = slice("web-1", Some("svc"), 8080, &[("a", true)]);
    udp["ports"] = json!([{"name": "quic", "port": 8080, "protocol": "UDP"}]);
    let path = healthy()
        .object("ingresses/web", ingress)
        .object("services/web", service)
        .list("endpointslices", vec![udp])
        .follow("Ingress", Some("ing"))
        .await
        .unwrap();
    let finding = |index: usize| path.routes[index].finding.as_ref().unwrap();
    assert_eq!(
        (finding(0).code, finding(0).severity),
        (Code::EndpointsMissing, Break)
    );
    assert_eq!(finding(1).code, Code::BackendPortMissing);
    assert_eq!(
        finding(1).message,
        "Service web declares port 53 for UDP, not for TCP. This route needs TCP."
    );
    assert_eq!(path.routes[0].service.as_deref(), Some("web"));
}

#[tokio::test]
async fn a_replaced_or_unsupported_object_is_refused() {
    let error = healthy()
        .follow("Service", Some("before"))
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::NotFound);
    let error = healthy().follow("Pod", None).await.unwrap_err();
    assert_eq!(error.kind, AppErrorKind::Validation);
}
