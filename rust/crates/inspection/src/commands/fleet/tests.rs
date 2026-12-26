use super::x509::test_support::{certificate, field};
use super::*;
use crate::commands::FixedClusterAccess;
use crate::models::{
    FleetApiChange, FleetApiEvidenceBasis, FleetApiServed, FleetCertificateSource,
    FleetCertificateState, FleetFindingKind, FleetGapReason, FleetSeverity, FleetVersionSource,
};
use kube::client::Body;
use kubecove_kube::commands::discovery_fixture::{self, FixtureKind};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const DEPLOYMENTS: &str = "/apis/apps/v1/deployments";
const NODES: &str = "/api/v1/nodes";
const PODS: &str = "/api/v1/pods";
const SECRETS: &str = "/api/v1/secrets";
const CERTIFICATES: &str = "/apis/cert-manager.io/v1/certificates";
const VALIDATING: &str = "/apis/admissionregistration.k8s.io/v1/validatingwebhookconfigurations";

type Response = (u16, Value);

fn list(items: Vec<Value>) -> Response {
    let list = json!({ "kind": "List", "apiVersion": "v1", "metadata": {}, "items": items });
    (200, list)
}

fn denied() -> Response {
    let status = json!({
        "kind": "Status", "apiVersion": "v1", "metadata": {}, "status": "Failure",
        "message": "user jane cannot list", "reason": "Forbidden", "code": 403,
    });
    (403, status)
}

fn version(git_version: &str) -> Response {
    let info = json!({
        "major": "1", "minor": "0", "gitVersion": git_version, "gitCommit": "", "buildDate": "",
        "gitTreeState": "", "goVersion": "", "compiler": "", "platform": "",
    });
    (200, info)
}

fn deployment(namespace: &str, name: &str, image: &str, available: i32, desired: i32) -> Value {
    json!({
        "metadata": {
            "name": name, "namespace": namespace, "uid": format!("uid-{name}"), "generation": 1,
            "annotations": { "argocd.argoproj.io/tracking-id": "shop:apps/Deployment:x/y" },
        },
        "spec": {
            "replicas": desired,
            "template": { "spec": { "containers": [{ "name": "main", "image": image }] } },
        },
        "status": { "observedGeneration": 1, "availableReplicas": available },
    })
}

fn client(
    git_version: &str,
    kinds: &[FixtureKind],
    responses: Vec<(&str, Response)>,
) -> kube::Client {
    let all = [
        ("/version", version(git_version)),
        (DEPLOYMENTS, list(vec![])),
        ("/apis/apps/v1/statefulsets", list(vec![])),
        ("/apis/apps/v1/daemonsets", list(vec![])),
        (NODES, list(vec![])),
        (PODS, list(vec![])),
        (VALIDATING, list(vec![])),
        (
            "/apis/admissionregistration.k8s.io/v1/mutatingwebhookconfigurations",
            list(vec![]),
        ),
    ]
    .into_iter()
    .chain(responses)
    .map(|(path, response)| (path.to_owned(), response))
    .collect::<BTreeMap<_, _>>();
    discovery_fixture::client_with_responses(kinds, all)
}

async fn read(
    client: kube::Client,
    context: &str,
    namespaces: &[&str],
    include_tls_secrets: bool,
) -> Result<FleetContextReport, AppError> {
    let cancellations = BackendCancellationRegistry::default();
    FixedClusterAccess::new(client)
        .scope()
        .run(get_fleet_context(
            context.into(),
            namespaces.iter().map(|name| (*name).to_owned()).collect(),
            include_tls_secrets,
            None,
            None,
            None,
            State::new(&cancellations),
        ))
        .await
}

async fn read_apis(client: kube::Client, target: Option<&str>) -> Result<FleetApiReport, AppError> {
    let cancellations = BackendCancellationRegistry::default();
    FixedClusterAccess::new(client)
        .scope()
        .run(get_fleet_api_compatibility(
            "fixture".into(),
            vec!["payments".into()],
            target.map(str::to_owned),
            None,
            None,
            None,
            State::new(&cancellations),
        ))
        .await
}

fn covered(coverage: &[FleetCoverage], area: FleetArea) -> (FleetCoverageState, Option<usize>) {
    let own = coverage.iter().find(|own| own.area == area);
    let own = own.expect("the area is reported");
    (own.state, own.known)
}

// Failure mode: a namespace and workload with the same name in two contexts are taken for one,
// and a finding opens the wrong cluster.
#[tokio::test]
async fn equal_names_in_two_contexts_stay_two_objects() {
    let context = |available| {
        let api = deployment("payments", "api", "example.test/api:v1", available, 2);
        client("v1.34.2", &[], vec![(DEPLOYMENTS, list(vec![api]))])
    };
    let (staging, production) = futures_util::try_join!(
        read(context(1), "staging", &["payments"], false),
        read(context(0), "production", &["payments"], false),
    )
    .expect("two reports");
    for (report, severity, message) in [
        (
            &staging,
            FleetSeverity::Warning,
            "1 of 2 replicas are available.",
        ),
        (
            &production,
            FleetSeverity::Critical,
            "0 of 2 replicas are available.",
        ),
    ] {
        let [finding] = report.findings.as_slice() else {
            panic!("one finding: {:?}", report.findings);
        };
        assert_eq!(finding.object.cluster, report.cluster);
        assert_eq!(finding.object.namespace.as_deref(), Some("payments"));
        assert_eq!(
            finding.owner.as_ref().map(|own| own.name.as_str()),
            Some("shop")
        );
        assert_eq!(
            (finding.severity, finding.message.as_str()),
            (severity, message)
        );
    }
    assert_eq!(staging.cluster, "staging");
    assert_eq!(production.cluster, "production");
}

// Failure mode: a context that is down reads as an empty, healthy one.
#[tokio::test]
async fn an_offline_context_is_an_error() {
    let service = tower::service_fn(|_: http::Request<Body>| async {
        Err::<http::Response<Body>, _>(std::io::Error::from(std::io::ErrorKind::ConnectionRefused))
    });
    let offline = kube::Client::new(service, "default");
    let error = read(offline.clone(), "edge", &[], false)
        .await
        .expect_err("nothing answered");
    assert_eq!(error.kind, AppErrorKind::Network);
    assert_eq!(error.message, "The API server of edge did not answer.");
    let error = read_apis(offline, None)
        .await
        .expect_err("nothing answered");
    assert_eq!(error.kind, AppErrorKind::Network);
}

// Failure modes: a denied namespace is counted as empty, a denied total reads as zero, or the
// server's text reaches the client.
#[tokio::test]
async fn an_unreadable_namespace_is_a_gap_beside_the_known_count() {
    let in_namespace = |namespace| format!("/apis/apps/v1/namespaces/{namespace}/deployments");
    let (shop, payments) = (in_namespace("shop"), in_namespace("payments"));
    let denies = client(
        "v1.34.2",
        &[],
        vec![
            (DEPLOYMENTS, denied()),
            (payments.as_str(), denied()),
            (
                shop.as_str(),
                list(vec![deployment("shop", "web", "example.test/web:v1", 1, 1)]),
            ),
            (NODES, denied()),
            (PODS, denied()),
        ],
    );
    let report = read(denies, "fixture", &["payments", "shop"], false)
        .await
        .expect("a partial report");
    assert_eq!(
        covered(&report.coverage, FleetArea::Workloads),
        (FleetCoverageState::Partial, Some(1))
    );
    assert_eq!(
        covered(&report.coverage, FleetArea::Nodes),
        (FleetCoverageState::Unavailable, None)
    );
    assert_eq!(report.nodes, None);
    let workload_gaps: Vec<_> = report
        .gaps
        .iter()
        .filter(|gap| gap.area == FleetArea::Workloads)
        .map(|gap| (gap.namespace.as_deref(), gap.reason, gap.message.as_str()))
        .collect();
    assert_eq!(
        workload_gaps,
        [
            (
                None,
                FleetGapReason::Denied,
                "Kubernetes denied list deployments.apps in all namespaces."
            ),
            (
                Some("payments"),
                FleetGapReason::Denied,
                "Kubernetes denied list deployments.apps in payments."
            ),
        ]
    );
    let messages: Vec<_> = report.gaps.iter().map(|gap| gap.message.as_str()).collect();
    assert!(
        messages.contains(&"Kubernetes denied list nodes."),
        "{messages:?}"
    );
    assert!(!messages.iter().any(|message| message.contains("jane")));
}

// Failure mode: requests are shown against Nodes although some Pods or Nodes were not read.
#[tokio::test]
async fn nodes_compare_requests_only_when_every_pod_was_read() {
    let node = |name: &str, ready: &str, pressure: &str| {
        json!({
            "metadata": { "name": name },
            "spec": { "unschedulable": ready == "False" },
            "status": {
                "allocatable": { "cpu": "4", "memory": "8Gi" },
                "nodeInfo": { "kubeletVersion": "v1.34.2" },
                "conditions": [
                    { "type": "Ready", "status": ready },
                    { "type": "MemoryPressure", "status": pressure },
                ],
            },
        })
    };
    let nodes = list(vec![
        node("a", "True", "True"),
        node("b", "Unknown", "False"),
    ]);
    let pod = json!({ "metadata": { "name": "p" }, "spec": { "nodeName": "a", "containers": [
        { "name": "main", "resources": { "requests": { "cpu": "2", "memory": "4Gi" } } },
    ] } });
    let report = |pods| {
        read(
            client("v1.34.2", &[], vec![(NODES, nodes.clone()), (PODS, pods)]),
            "fixture",
            &[],
            false,
        )
    };

    let whole = report(list(vec![pod])).await.expect("report");
    let summary = whole.nodes.expect("nodes");
    assert_eq!(
        (summary.total, summary.ready, summary.under_pressure),
        (2, 1, 1)
    );
    let cpu = &summary.resources[0];
    assert_eq!(
        (
            cpu.allocatable.as_str(),
            cpu.requested.as_deref(),
            cpu.requested_percent
        ),
        ("8", Some("2"), Some(25))
    );
    let found: Vec<_> = whole
        .findings
        .iter()
        .map(|finding| (finding.kind, finding.message.as_str()))
        .collect();
    assert_eq!(
        found,
        [
            (FleetFindingKind::NodeNotReady, "The Node is not ready."),
            (
                FleetFindingKind::NodePressure,
                "The Node reports memory pressure."
            ),
        ]
    );

    let partial = report(denied())
        .await
        .expect("report")
        .nodes
        .expect("nodes");
    let cpu = &partial.resources[0];
    assert_eq!(
        (cpu.allocatable.as_str(), cpu.requested.as_deref()),
        ("8", None)
    );
    assert_eq!(cpu.requested_percent, None);
}

fn date(days: i64) -> String {
    let end = Utc::now() + chrono::Duration::days(days) + chrono::Duration::hours(1);
    end.format("%Y%m%d%H%M%SZ").to_string()
}

fn certificates() -> kube::Client {
    let bundle = certificate(&date(-3), "old-ca") + &certificate(&date(90), "new-ca");
    let secret = json!({
        "metadata": { "name": "edge-tls", "namespace": "edge" }, "type": "kubernetes.io/tls",
        "data": {
            "tls.crt": field(&(certificate(&date(9), "subject-marker") + &certificate(&date(900), "issuer"))),
            "tls.key": field("private-key-marker"),
        },
    });
    let issued = |name: &str, end: i64, renewal: i64| {
        let at = |days| (Utc::now() + chrono::Duration::days(days)).to_rfc3339();
        json!({
            "metadata": { "name": name, "namespace": "edge" },
            "status": { "notAfter": at(end), "renewalTime": at(renewal) },
        })
    };
    let webhook =
        |name: &str| json!({ "name": name, "clientConfig": { "caBundle": field(&bundle) } });
    client(
        "v1.34.2",
        &[],
        vec![
            (SECRETS, list(vec![secret])),
            (
                CERTIFICATES,
                list(vec![
                    issued("short-lived", 2, 1),
                    issued("overdue", 5, -1),
                    json!({ "metadata": { "name": "pending", "namespace": "edge" } }),
                ]),
            ),
            (
                VALIDATING,
                list(vec![json!({
                    "metadata": { "name": "policies" },
                    "webhooks": [webhook("a.example.test"), webhook("b.example.test"), {
                        "name": "public.example.test", "clientConfig": {},
                    }],
                })]),
            ),
        ],
    )
}

// Failure modes: key or certificate bytes leave the backend, TLS Secrets are read without being
// asked for, a CA rotation reads as expired, or a certificate that renews on time as expiring.
#[tokio::test]
async fn certificates_report_dates_and_nothing_else() {
    let default = read(certificates(), "fixture", &[], false)
        .await
        .expect("report");
    assert_eq!(
        covered(&default.coverage, FleetArea::TlsSecrets),
        (FleetCoverageState::NotRequested, None)
    );
    let secret = |report: &FleetContextReport| {
        let mut rows = report.certificates.iter();
        rows.find(|row| row.source == FleetCertificateSource::TlsSecret)
            .cloned()
    };
    assert_eq!(secret(&default), None);

    let report = read(certificates(), "fixture", &[], true)
        .await
        .expect("report");
    let row = secret(&report).expect("the TLS Secret");
    assert_eq!(
        (row.days_left, row.state),
        (Some(9), FleetCertificateState::Expiring)
    );
    let states: Vec<_> = report
        .certificates
        .iter()
        .map(|row| (row.object.name.as_str(), row.state))
        .collect();
    assert_eq!(
        states,
        [
            ("short-lived", FleetCertificateState::Valid),
            ("overdue", FleetCertificateState::Expiring),
            ("edge-tls", FleetCertificateState::Expiring),
            ("policies", FleetCertificateState::Valid),
            ("pending", FleetCertificateState::Unreadable),
        ]
    );
    assert!(
        report
            .findings
            .iter()
            .any(|finding| finding.message == "The certificate ends in 9 days.")
    );

    let text = serde_json::to_string(&report).expect("JSON");
    let key = field("private-key-marker");
    for secret in [
        "private-key-marker",
        &key,
        "subject-marker",
        "BEGIN",
        "LS0t",
    ] {
        assert!(!text.contains(secret), "{secret}");
    }
}

const fn flow_schema(version: &'static str) -> FixtureKind {
    FixtureKind {
        group: "flowcontrol.apiserver.k8s.io",
        version,
        kind: "FlowSchema",
        plural: "flowschemas",
        namespaced: false,
    }
}

const BUDGET: FixtureKind = FixtureKind {
    group: "policy",
    version: "v1",
    kind: "PodDisruptionBudget",
    plural: "poddisruptionbudgets",
    namespaced: true,
};

fn flow_schemas() -> Response {
    let written = |name: &str, version: &str| {
        json!({ "metadata": { "name": name, "managedFields": [{
            "manager": "operator", "operation": "Update", "time": "2026-03-02T08:00:00Z",
            "apiVersion": format!("flowcontrol.apiserver.k8s.io/{version}"),
            "fieldsV1": { "f:spec": {} },
        }] } })
    };
    list(vec![written("old", "v1beta3"), written("new", "v1")])
}

// Failure modes: a served version or a stored object is claimed as use, and a context that
// serves other versions than the baseline gets the baseline's answer.
#[tokio::test]
async fn served_installed_stored_and_used_are_separate_facts() {
    let flow_path = "/apis/flowcontrol.apiserver.k8s.io/v1/flowschemas";
    let old = client(
        "v1.31.4",
        &[flow_schema("v1"), flow_schema("v1beta3")],
        vec![(flow_path, flow_schemas())],
    );
    let report = read_apis(old, None).await.expect("report");
    assert_eq!(report.target_version, "1.32");
    let [api] = report.apis.as_slice() else {
        panic!("one API: {:?}", report.apis);
    };
    assert_eq!(api.api_version, "flowcontrol.apiserver.k8s.io/v1beta3");
    assert_eq!(
        (api.change, api.served),
        (FleetApiChange::Removed, FleetApiServed::Served)
    );
    assert_eq!(
        (api.kind_installed, api.stored_objects),
        (Some(true), Some(2))
    );
    let [evidence] = api.evidence.as_slice() else {
        panic!("one trace: {:?}", api.evidence);
    };
    assert_eq!(evidence.object.name, "old");
    assert_eq!(evidence.basis, FleetApiEvidenceBasis::ManagedFields);
    assert_eq!(evidence.manager.as_deref(), Some("operator"));

    // The newer context stores the same kind and only an old manifest names an old version.
    let manifest = r#"{"apiVersion":"policy/v1beta1","spec":{"note":"manifest-marker"}}"#;
    let budget = json!({ "metadata": {
        "name": "api", "namespace": "payments",
        "annotations": { "kubectl.kubernetes.io/last-applied-configuration": manifest },
    } });
    let new = client(
        "v1.34.2",
        &[flow_schema("v1"), BUDGET],
        vec![
            (
                flow_path,
                list(vec![json!({ "metadata": { "name": "plain" } })]),
            ),
            ("/apis/policy/v1/poddisruptionbudgets", list(vec![budget])),
        ],
    );
    let report = read_apis(new, None).await.expect("report");
    let [api] = report.apis.as_slice() else {
        panic!("one API: {:?}", report.apis);
    };
    assert_eq!(
        (api.api_version.as_str(), api.served),
        ("policy/v1beta1", FleetApiServed::NotServed)
    );
    assert_eq!(api.evidence[0].basis, FleetApiEvidenceBasis::LastApplied);
    assert_eq!(api.evidence_objects, 1);
    assert!(
        !serde_json::to_string(&report)
            .expect("JSON")
            .contains("manifest-marker")
    );
}

#[tokio::test]
async fn a_target_is_a_minor_version_and_a_denied_list_is_no_zero() {
    let context = || {
        client(
            "v1.31.4",
            &[flow_schema("v1beta3")],
            vec![(
                "/apis/flowcontrol.apiserver.k8s.io/v1beta3/flowschemas",
                denied(),
            )],
        )
    };
    for target in ["1", "1.x", "2.1", "1.35.2", "latest"] {
        let error = read_apis(context(), Some(target)).await.expect_err(target);
        assert_eq!(error.kind, AppErrorKind::Validation, "{target}");
    }
    let report = read_apis(context(), Some("v1.30")).await.expect("report");
    let [api] = report.apis.as_slice() else {
        panic!("one API: {:?}", report.apis);
    };
    assert_eq!(api.change, FleetApiChange::Deprecated);
    assert_eq!((api.stored_objects, api.objects_complete), (None, false));
    assert_eq!(
        covered(&report.coverage, FleetArea::ApiObjects),
        (FleetCoverageState::Unavailable, None)
    );
}

// Failure mode: an image pinned by digest is shown with a made-up version.
#[tokio::test]
async fn add_ons_keep_where_their_version_came_from() {
    let dns = |name: &str, image: &str| deployment("kube-system", name, image, 1, 1);
    let report = read(
        client(
            "v1.34.2",
            &[],
            vec![(
                DEPLOYMENTS,
                list(vec![
                    dns("coredns", "registry.k8s.io/coredns/coredns:v1.12.1"),
                    dns("traefik", "docker.io/library/traefik@sha256:00"),
                ]),
            )],
        ),
        "fixture",
        &[],
        false,
    )
    .await
    .expect("report");
    let add_ons: Vec<_> = report
        .add_ons
        .iter()
        .map(|add_on| {
            (
                add_on.id.as_str(),
                add_on.version.as_deref(),
                add_on.version_source,
            )
        })
        .collect();
    assert_eq!(
        add_ons,
        [
            ("coredns", Some("v1.12.1"), FleetVersionSource::ImageTag),
            ("traefik", None, FleetVersionSource::DigestOnly),
        ]
    );
    assert_eq!(report.findings.len(), 0);
}
