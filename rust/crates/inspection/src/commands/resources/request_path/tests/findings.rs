//! One row per finding: its code, its severity and the object to open next.
use super::*;

type Expected = (
    Code,
    PathFindingSeverity,
    Option<(&'static str, &'static str)>,
);

fn headless(target: Value) -> Value {
    let mut service = http_service(target);
    service["spec"]["clusterIP"] = json!("None");
    service
}

#[tokio::test]
async fn each_finding_has_its_own_evidence_and_next_object() {
    let mut mismatch = pod("a", "http", 8080, true);
    mismatch["metadata"]["labels"]["tier"] = json!("frontend");
    let published = |port, pods: &[(&str, bool)]| vec![slice("web-1", Some("svc"), port, pods)];
    let selectorless = service(json!({"clusterIP": "10.0.0.1", "ports": [{"port": 80}]}));
    let pod_a = Some(("Pod", "a"));
    let slice_1 = Some(("EndpointSlice", "web-1"));

    let rows: Vec<(&str, Cluster, Vec<Expected>)> = vec![
        (
            "selector mismatch",
            healthy()
                .list("pods", vec![])
                .list("all-pods", vec![mismatch])
                .list("endpointslices", published(8080, &[])),
            vec![(Code::SelectorMatchesNoPod, Break, pod_a)],
        ),
        (
            "named target port that no container declares",
            healthy().list("pods", vec![pod("a", "web", 8080, true)]),
            vec![(Code::NamedPortMissing, Break, pod_a)],
        ),
        (
            "numeric target port that no container declares",
            healthy()
                .object("services/web", http_service(json!(9999)))
                .list("endpointslices", published(9999, &[("a", true)])),
            vec![(Code::PortNotDeclared, Warning, pod_a)],
        ),
        (
            "numeric target port that differs from the EndpointSlice",
            healthy()
                .object("services/web", http_service(json!(8080)))
                .list("endpointslices", published(9090, &[("a", true)])),
            vec![(Code::EndpointPortDiffers, Warning, slice_1)],
        ),
        (
            "named target port that differs from the EndpointSlice",
            healthy().list("endpointslices", published(9090, &[("a", true)])),
            vec![(Code::EndpointPortDiffers, Warning, slice_1)],
        ),
        (
            "failed readiness",
            healthy()
                .list("pods", vec![pod("a", "http", 8080, false)])
                .list("endpointslices", published(8080, &[("a", false)])),
            vec![(Code::NoReadyPod, Break, pod_a)],
        ),
        (
            "replaced Pod in an EndpointSlice",
            healthy().list(
                "endpointslices",
                published(8080, &[("a", true), ("gone", true)]),
            ),
            vec![(Code::EndpointsOutdated, Warning, slice_1)],
        ),
        (
            "headless Service with a missing named port",
            healthy().object("services/web", headless(json!("gone"))),
            vec![(Code::NamedPortMissing, Warning, pod_a)],
        ),
        (
            "headless Service without a finding",
            healthy().object("services/web", headless(json!("http"))),
            vec![],
        ),
        (
            "no selector and no endpoints",
            Cluster::default().object("services/web", selectorless),
            vec![(Code::EndpointsMissing, Break, None)],
        ),
        (
            "denied Pods",
            healthy().denied("pods"),
            vec![(Code::ReadIncomplete, Unverified, None)],
        ),
        (
            "denied EndpointSlices",
            healthy().denied("endpointslices"),
            vec![(Code::ReadIncomplete, Unverified, None)],
        ),
        (
            "denied NetworkPolicies",
            healthy().denied("networkpolicies"),
            vec![(Code::ReadIncomplete, Unverified, None)],
        ),
    ];
    for (name, cluster, expected) in rows {
        let path = cluster.service().await;
        let found: Vec<_> = path
            .findings
            .iter()
            .map(|finding| {
                let next = finding.next.as_ref();
                let next = next.map(|next| (next.kind.as_str(), next.name.as_str()));
                (finding.code, finding.severity, next)
            })
            .collect();
        assert_eq!(found, expected, "{name}");
        // A part that was not read must not read as a complete path.
        let complete = path.summary == "No break found on the path to Service shop/web.";
        let unread = codes(&path)
            .iter()
            .any(|(code, _)| *code == Code::ReadIncomplete);
        assert!(!(complete && unread), "{name}: {}", path.summary);
    }
}

#[tokio::test]
async fn a_port_declaration_is_configuration_and_the_listener_was_not_checked() {
    let undeclared = healthy()
        .object("services/web", http_service(json!(9999)))
        .list(
            "endpointslices",
            vec![slice("web-1", Some("svc"), 9999, &[("a", true)])],
        );
    let named = healthy().list("pods", vec![pod("a", "web", 8080, true)]);
    for (cluster, configured) in [
        (
            undeclared,
            "Port http targets 9999, which no container declares on 1 of 1 Pod.",
        ),
        (
            named,
            "Port http targets container port \"http\", which 1 of 1 Pod does not declare.",
        ),
    ] {
        let path = cluster.service().await;
        let message = &path.findings[0].message;
        assert!(message.starts_with(configured), "{message}");
        assert!(
            message.ends_with("KubeCove did not check what the containers listen on."),
            "{message}"
        );
        // The Pod stays ready, which is what sets this apart from a selector mismatch.
        assert_eq!(step(&path, "Pods").value, "1 matched, 1 ready");
    }
}
