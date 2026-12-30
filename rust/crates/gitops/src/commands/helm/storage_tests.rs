use super::super::manifest::manifest_summary;
use super::super::values::values_summary;
use super::list_projection::{configmap_list_summary, secret_list_summary};
use super::*;
use crate::{commands::FixedClusterAccess, models::HelmReleaseList};
use std::collections::BTreeMap;

#[test]
fn list_record_matches_full_decode_including_decoded_label_precedence_and_failures() {
    for release in [
        serde_json::json!({"name":"decoded", "namespace":"other", "version":7,
            "info":{"status":"failed", "last_deployed":"2026-10-01T00:00:00Z"},
            "chart":{"metadata":{"name":"chart", "version":"1.0", "appVersion":"v2"}},
            "config":{"token":"not returned"}, "manifest":"apiVersion: v1\nkind: Secret\nmetadata:\n  name: hidden\n"}),
        serde_json::json!({"name":null, "namespace":null, "version":null, "manifest":null}),
        serde_json::json!({"name":"bad-manifest", "manifest":42}),
        serde_json::json!({"name":"bad-version", "version":"invalid"}),
    ] {
        let encoded = STANDARD.encode(serde_json::to_vec(&release).unwrap());
        let secret = Secret {
            metadata: ObjectMeta {
                name: Some("sh.helm.release.v1.label.v1".into()),
                namespace: Some("tenant".into()),
                labels: Some(BTreeMap::from([
                    ("owner".into(), "helm".into()),
                    ("name".into(), "label".into()),
                    ("version".into(), "1".into()),
                ])),
                ..ObjectMeta::default()
            },
            data: Some(BTreeMap::from([(
                "release".into(),
                k8s_openapi::ByteString(encoded.as_bytes().to_vec()),
            )])),
            ..Secret::default()
        };
        let full = secret_record("context", &secret).unwrap();
        let projected = secret_list_summary("context", &secret).unwrap();
        assert_eq!(
            serde_json::to_vec(&full.summary).unwrap(),
            serde_json::to_vec(&projected).unwrap()
        );
        let configmap = ConfigMap {
            metadata: secret.metadata,
            data: Some(BTreeMap::from([("release".into(), encoded)])),
            ..ConfigMap::default()
        };
        let full = configmap_record("context", &configmap).unwrap();
        let projected = configmap_list_summary("context", &configmap).unwrap();
        assert_eq!(
            serde_json::to_vec(&full.summary).unwrap(),
            serde_json::to_vec(&projected).unwrap()
        );
    }
}

#[test]
fn every_reader_refuses_a_release_that_contradicts_its_storage_object() {
    let same = serde_json::json!({ "name": "web", "namespace": "apps", "version": 2 });
    for (field, value) in [
        ("name", serde_json::json!("web")),
        ("name", serde_json::json!("api")),
        ("namespace", serde_json::json!("elsewhere")),
        ("version", serde_json::json!(3)),
        ("version", serde_json::json!("2")),
    ] {
        let mut release = same.clone();
        release[field] = value;
        let readable = release == same;
        let data = STANDARD.encode(serde_json::to_vec(&release).unwrap());
        let configmap = ConfigMap {
            metadata: ObjectMeta {
                name: Some("sh.helm.release.v1.web.v2".into()),
                namespace: Some("apps".into()),
                labels: Some(BTreeMap::from([("owner".into(), "helm".into())])),
                ..ObjectMeta::default()
            },
            data: Some(BTreeMap::from([("release".into(), data.clone())])),
            ..ConfigMap::default()
        };
        let record = configmap_record("context", &configmap).unwrap();
        assert_eq!(record.decode_error.is_none(), readable, "{release}");
        let operation = read_release(&configmap.metadata, data.as_bytes());
        assert_eq!(operation.is_ok(), readable, "{release}");
        let listed = configmap_list_summary("context", &configmap).unwrap();
        for summary in [&record.summary, &listed] {
            assert_eq!(
                (
                    summary.name.as_str(),
                    summary.namespace.as_str(),
                    summary.revision
                ),
                ("web", "apps", Some(2))
            );
        }
    }
}

#[test]
fn missing_helm_owner_label_rejects_storage() {
    let labels = BTreeMap::from([("app".to_string(), "not-helm".to_string())]);

    assert!(!is_helm_owned(Some(&labels)));
    assert!(!is_helm_owned(None));
}

#[test]
fn values_summary_exposes_only_value_keys() {
    let config = serde_json::json!({
        "image": { "tag": "2026.5.22" },
        "replicaCount": 2,
    });

    let summary = values_summary(Some(&config));

    assert!(summary.has_values);
    assert_eq!(summary.value_count, 2);
    assert_eq!(summary.top_level_keys, vec!["image", "replicaCount"]);
}

#[test]
fn values_summary_treats_explicit_null_as_empty() {
    let summary = values_summary(Some(&serde_json::Value::Null));

    assert!(!summary.has_values);
    assert_eq!(summary.value_count, 0);
    assert_eq!(summary.top_level_keys.len(), 0);
}

#[test]
fn manifest_summary_preserves_missing_namespace_without_kind_guessing() {
    let manifest = r"
apiVersion: rbac.authorization.k8s.io/v1
kind: ClusterRole
metadata:
  name: payments-reader
---
apiVersion: networking.k8s.io/v1
kind: IngressClass
metadata:
  name: internal
";

    let summary = manifest_summary(Some(manifest), Some("payments"));

    assert_eq!(summary.resource_count, 2);
    assert_eq!(summary.resources[0].kind.as_deref(), Some("ClusterRole"));
    assert_eq!(summary.resources[0].namespace, None);
    assert_eq!(summary.resources[1].kind.as_deref(), Some("IngressClass"));
    assert_eq!(summary.resources[1].namespace, None);
}

#[test]
fn malformed_manifest_stops_parsing_and_preserves_valid_prefix() {
    // A syntax error leaves the YAML document iterator at the failed document.
    // Retrying it would hang; resources parsed before it must remain available.
    let valid = "apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: before-error\n";
    let malformed = "apiVersion: apps/v1\nkind: [";
    let summary = manifest_summary(Some(&format!("{valid}---\n{malformed}")), None);
    assert_eq!(summary.resource_count, 1);
    assert_eq!(summary.resources[0].name.as_deref(), Some("before-error"));
    assert_eq!(manifest_summary(Some(malformed), None).resource_count, 0);
}

#[test]
fn manifest_retry_keeps_order_without_replaying_or_skipping_documents() {
    let resources = manifest_resources(Some(
        "kind: Pod\n---\nkind: Service\n--- # comment\nmetadata: {name: 0123}\n---\nkind: Job\n---\nkind: [\n---\nkind: Secret\n",
    ));
    assert_eq!(resources.len(), 4);
    assert_eq!(resources[0].kind.as_deref(), Some("Pod"));
    assert_eq!(resources[1].kind.as_deref(), Some("Service"));
    assert_eq!(resources[2].name.as_deref(), Some("0123"));
    assert_eq!(resources[3].kind.as_deref(), Some("Job"));
}

#[test]
fn manifest_identity_preserves_leading_zeroes_without_coercing_numbers() {
    let resources = manifest_resources(Some(
        "kind: Pod\nmetadata: {name: 0123, namespace: 0042}\n---\nkind: Pod\nmetadata: {name: 123}\n",
    ));
    assert_eq!(resources.len(), 2);
    assert_eq!(resources[0].name.as_deref(), Some("0123"));
    assert_eq!(resources[0].namespace.as_deref(), Some("0042"));
    assert_eq!(resources[1].name, None);
}

#[test]
fn manifest_projection_preserves_partial_identities_and_document_order() {
    let manifest = r"
# empty document
---
apiVersion: true
kind: Deployment
metadata: [not, a, mapping]
---
metadata: {name: 42, namespace: default}
---
apiVersion: v1
kind: List
items: [{apiVersion: v1, kind: Secret, metadata: {name: child}}]
---
metadata: !identity {name: !literal '42', namespace: ''}
---
kind: [
";
    let resources = manifest_resources(Some(manifest));
    let identities: Vec<_> = resources
        .iter()
        .map(|row| {
            (
                row.api_version.as_deref(),
                row.kind.as_deref(),
                row.name.as_deref(),
                row.namespace.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        identities,
        [
            (None, Some("Deployment"), None, None),
            (Some("v1"), Some("List"), None, None),
            (None, None, Some("42"), None),
        ]
    );
}

#[test]
fn duplicate_keys_in_discarded_manifest_fields_preserve_the_valid_prefix() {
    let manifest = "kind: ConfigMap\n---\nkind: Deployment\nspec: {replicas: 1, replicas: 2}\n---\nkind: Service\n";
    let resources = manifest_resources(Some(manifest));
    assert_eq!(resources.len(), 1);
    assert_eq!(resources[0].kind.as_deref(), Some("ConfigMap"));
}

#[test]
fn rejects_decoded_release_over_approved_budget() {
    use std::io::Write;
    const LIMIT: usize = 32 * 1024 * 1024;
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(b"{\"manifest\":\"").unwrap();
    let block = [b'x'; 1024];
    for _ in 0..LIMIT / block.len() {
        encoder.write_all(&block).unwrap();
    }
    encoder.write_all(b"\"}").unwrap();
    let payload = STANDARD.encode(encoder.finish().unwrap());
    let error = decode_helm_release(payload.as_bytes()).unwrap_err();
    assert_eq!(error.kind, AppErrorKind::Validation);
    assert!(error.message.contains("32 MiB"));
}

type MockHandle =
    tower_test::mock::Handle<http::Request<kube::client::Body>, http::Response<kube::client::Body>>;

/// Serves list requests by path until the client under test is dropped.
async fn serve(mut handle: MockHandle, route: fn(&str) -> (u16, serde_json::Value)) {
    while let Some((request, send)) = handle.next_request().await {
        let (status, body) = route(request.uri().path());
        send.send_response(
            http::Response::builder()
                .status(status)
                .header(http::header::CONTENT_TYPE, "application/json")
                .body(kube::client::Body::from(serde_json::to_vec(&body).unwrap()))
                .unwrap(),
        );
    }
}

async fn list_with_routes(
    route: fn(&str) -> (u16, serde_json::Value),
) -> Result<HelmReleaseList, AppError> {
    list_with_default_namespace(route, "default").await
}

async fn list_with_default_namespace(
    route: fn(&str) -> (u16, serde_json::Value),
    default_namespace: &str,
) -> Result<HelmReleaseList, AppError> {
    let (service, handle) = tower_test::mock::pair();
    let listing = FixedClusterAccess::new(Client::new(service, default_namespace))
        .scope()
        .run(list_helm_releases("kind-dev".into(), None));
    let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::join!(listing, serve(handle, route))
    })
    .await
    .expect("mock API responses timed out");
    result
}

fn list(items: serde_json::Value) -> (u16, serde_json::Value) {
    (
        200,
        serde_json::json!({ "apiVersion": "v1", "kind": "List", "metadata": {}, "items": items }),
    )
}

fn forbidden(resource: &str) -> (u16, serde_json::Value) {
    (
        403,
        serde_json::json!({
            "apiVersion": "v1", "kind": "Status", "metadata": {}, "status": "Failure",
            "message": format!("{resource} is forbidden"), "reason": "Forbidden", "code": 403
        }),
    )
}

fn namespaces() -> (u16, serde_json::Value) {
    list(
        serde_json::json!([{ "metadata": { "name": "apps" } }, { "metadata": { "name": "locked" } }]),
    )
}

fn configmap_release() -> (u16, serde_json::Value) {
    let release = STANDARD.encode(br#"{"name":"web","namespace":"apps","version":1}"#);
    list(serde_json::json!([{
        "metadata": {
            "name": "sh.helm.release.v1.web.v1",
            "namespace": "apps",
            "labels": { "owner": "helm", "name": "web", "status": "deployed", "version": "1" }
        },
        "data": { "release": release }
    }]))
}

#[tokio::test]
async fn forbidden_secret_storage_is_reported_beside_configmap_releases() {
    let listed = list_with_routes(|path| match path {
        "/api/v1/namespaces" => namespaces(),
        "/api/v1/configmaps" => configmap_release(),
        _ => forbidden("secrets"),
    })
    .await
    .expect("ConfigMap releases remain visible");

    assert_eq!(listed.releases.len(), 1);
    assert_eq!(listed.releases[0].name, "web");
    assert_eq!(
        listed.warnings,
        vec!["Helm Secret storage unavailable: forbidden by RBAC.".to_string()]
    );
}

#[tokio::test]
async fn namespaces_skipped_by_the_fallback_are_reported() {
    let listed = list_with_routes(|path| match path {
        "/api/v1/namespaces" => namespaces(),
        "/api/v1/namespaces/apps/secrets" | "/api/v1/configmaps" => configmap_release(),
        _ => forbidden("secrets"),
    })
    .await
    .expect("partial Secret fallback succeeds");

    assert_eq!(
        listed.warnings,
        vec!["Helm Secret storage unavailable in namespaces: locked.".to_string()]
    );
}

#[tokio::test]
async fn fallback_without_namespace_discovery_is_reported() {
    let listed = list_with_routes(|path| match path {
        "/api/v1/namespaces/default/configmaps" => configmap_release(),
        "/api/v1/namespaces/default/secrets" => list(serde_json::json!([])),
        _ => forbidden("resources"),
    })
    .await
    .expect("default namespace releases remain visible");

    assert_eq!(listed.releases.len(), 1);
    assert_eq!(
        listed.warnings,
        vec![
            "Namespaces could not be listed; Helm storage was checked only in: default."
                .to_string()
        ]
    );
}

#[tokio::test]
async fn readable_empty_storage_beside_unreadable_storage_returns_warning() {
    let listed = list_with_routes(|path| match path {
        "/api/v1/namespaces" => namespaces(),
        "/api/v1/configmaps" => list(serde_json::json!([])),
        _ => forbidden("secrets"),
    })
    .await
    .expect("a readable empty source still returns partial results");

    assert!(listed.releases.is_empty());
    assert_eq!(
        listed.warnings,
        vec!["Helm Secret storage unavailable: forbidden by RBAC.".to_string()]
    );
}

#[tokio::test]
async fn unreadable_storage_without_releases_stays_an_error() {
    let error = list_with_routes(|path| match path {
        "/api/v1/namespaces" => namespaces(),
        _ => forbidden("storage"),
    })
    .await
    .expect_err("when both storage kinds fail, the listing must stay an error");

    assert!(error.message.contains("forbidden"));
}

#[tokio::test]
async fn unreadable_storage_without_a_fallback_namespace_stays_an_error() {
    let error = list_with_default_namespace(
        |path| match path {
            "/api/v1/namespaces" => forbidden("namespaces"),
            _ => forbidden("storage"),
        },
        "",
    )
    .await
    .expect_err("no storage can be read when namespace fallback has no target");

    assert!(error.message.contains("forbidden"));
}

#[test]
fn supports_uncompressed_legacy_helm_release() {
    let encoded = STANDARD.encode(br#"{"name":"legacy","namespace":"default"}"#);
    let decoded = decode_helm_release(encoded.as_bytes()).expect("legacy release");
    assert_eq!(decoded.name.as_deref(), Some("legacy"));
}

/// Someone who may not list Secrets across the cluster waits for one list per namespace.
/// Failure modes: the namespaces are read one after another, or reading them together changes
/// the order of the releases or of the namespaces a warning names.
#[tokio::test(start_paused = true)]
async fn a_namespace_fallback_reads_several_namespaces_at_a_time() {
    const ROUND_TRIP: std::time::Duration = std::time::Duration::from_millis(25);
    const NAMESPACES: usize = 40;
    let route = |path: &str| {
        if path == "/api/v1/namespaces" {
            let names = (0..NAMESPACES).map(
                |index| serde_json::json!({ "metadata": { "name": format!("team-{index:02}") } }),
            );
            return list(names.collect());
        }
        match path.strip_prefix("/api/v1/namespaces/team-") {
            Some(rest) if rest.ends_with("/secrets") && !rest.starts_with("07") => {
                let name = format!("web-{}", &rest[..2]);
                let release = format!(
                    r#"{{"name":"{name}","namespace":"team-{}","version":1}}"#,
                    &rest[..2]
                );
                list(serde_json::json!([{
                    "metadata": {
                        "name": format!("sh.helm.release.v1.{name}.v1"),
                        "namespace": format!("team-{}", &rest[..2]),
                        "labels": { "owner": "helm", "name": name, "status": "deployed", "version": "1" }
                    },
                    "data": { "release": STANDARD.encode(STANDARD.encode(release)) }
                }]))
            }
            Some(rest) if rest.ends_with("/configmaps") => list(serde_json::json!([])),
            _ => forbidden("resources"),
        }
    };
    let (service, mut handle) = tower_test::mock::pair::<
        http::Request<kube::client::Body>,
        http::Response<kube::client::Body>,
    >();
    let server = tokio::spawn(async move {
        while let Some((request, send)) = handle.next_request().await {
            let (status, body) = route(request.uri().path());
            tokio::spawn(async move {
                tokio::time::sleep(ROUND_TRIP).await;
                send.send_response(
                    http::Response::builder()
                        .status(status)
                        .body(kube::client::Body::from(serde_json::to_vec(&body).unwrap()))
                        .unwrap(),
                );
            });
        }
    });
    let started = tokio::time::Instant::now();
    let listed = FixedClusterAccess::new(Client::new(service, "default"))
        .scope()
        .run(list_helm_releases("kind-dev".into(), None))
        .await
        .expect("namespace releases");
    let elapsed = started.elapsed();
    server.abort();

    println!("{NAMESPACES} namespaces at {ROUND_TRIP:?} per request: {elapsed:?}");
    let names: Vec<_> = listed
        .releases
        .iter()
        .map(|row| row.name.as_str())
        .collect();
    assert_eq!(names.len(), NAMESPACES - 1);
    assert!(names.is_sorted(), "{names:?}");
    assert_eq!(
        listed.warnings,
        ["Helm Secret storage unavailable in namespaces: team-07."]
    );
    assert!(elapsed <= ROUND_TRIP * 7, "{elapsed:?}");
}
