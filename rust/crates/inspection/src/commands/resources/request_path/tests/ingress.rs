//! Which backends an Ingress reaches, and on which of their ports.
use super::*;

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
