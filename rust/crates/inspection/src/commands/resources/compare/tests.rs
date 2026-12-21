use super::*;
use crate::commands::FixedClusterAccess;
use http::{Request, Response, StatusCode};
use kube::{Client, client::Body};
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

fn access_answering(status: StatusCode, body: Value, requests: Arc<AtomicUsize>) -> ClusterAccess {
    let service = tower::service_fn(move |_request: Request<Body>| {
        requests.fetch_add(1, Ordering::SeqCst);
        let bytes = body.to_string().into_bytes();
        async move {
            Ok::<_, std::convert::Infallible>(
                Response::builder()
                    .status(status)
                    .body(Body::from(bytes))
                    .expect("test response"),
            )
        }
    });
    FixedClusterAccess::new(Client::new(service, "default")).access()
}

fn replica_set(name: &str, namespace: &str, uid: &str) -> Value {
    json!({
        "apiVersion": "apps/v1",
        "kind": "ReplicaSet",
        "metadata": {
            "name": name,
            "namespace": namespace,
            "uid": uid,
            "resourceVersion": "42",
            "managedFields": [{"manager": "kube-controller-manager"}]
        },
        "spec": {"replicas": 3, "selector":{"matchLabels":{"app":"web"}}},
        "status": {"replicas": 3, "readyReplicas": 2}
    })
}

fn node(name: &str, uid: &str) -> Value {
    json!({
        "apiVersion": "v1",
        "kind": "Node",
        "metadata": {"name": name, "uid": uid},
        "spec": {},
        "status": {}
    })
}

#[tokio::test]
async fn secret_is_refused_before_any_api_request_in_any_letter_case() {
    for kind in ["Secret", "secret", "SECRET"] {
        let requests = Arc::new(AtomicUsize::new(0));
        let access = access_answering(StatusCode::OK, json!({}), requests.clone());
        let error = resource_compare_side_from(
            &access,
            "prod-eu".into(),
            kind.into(),
            "db-password".into(),
            Some("app".into()),
        )
        .await
        .expect_err("a Secret must be refused");
        assert_eq!(error.kind, AppErrorKind::UnsupportedOperation);
        assert_eq!(requests.load(Ordering::SeqCst), 0);
    }
}

#[tokio::test]
async fn empty_name_is_refused_before_any_api_request() {
    let requests = Arc::new(AtomicUsize::new(0));
    let access = access_answering(StatusCode::OK, json!({}), requests.clone());
    let error = resource_compare_side_from(
        &access,
        "prod-eu".into(),
        "ConfigMap".into(),
        String::new(),
        Some("app".into()),
    )
    .await
    .expect_err("an empty name must be refused");
    assert_eq!(error.kind, AppErrorKind::Validation);
    assert_eq!(requests.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn side_carries_identity_from_the_fetched_object() {
    let requests = Arc::new(AtomicUsize::new(0));
    let access = access_answering(
        StatusCode::OK,
        replica_set("web-7d9", "app", "uid-123"),
        requests.clone(),
    );
    let side = resource_compare_side_from(
        &access,
        "prod-eu".into(),
        "ReplicaSet".into(),
        "web-7d9".into(),
        Some("app".into()),
    )
    .await
    .expect("ReplicaSet side should read");
    assert_eq!(side.cluster, "prod-eu");
    assert_eq!(side.api_version, "apps/v1");
    assert_eq!(side.kind, "ReplicaSet");
    assert_eq!(side.namespace.as_deref(), Some("app"));
    assert_eq!(side.name, "web-7d9");
    assert_eq!(side.uid, "uid-123");
    assert!(chrono::DateTime::parse_from_rfc3339(&side.read_at).is_ok());
    let document: Value = serde_yaml::from_str(&side.document).expect("YAML document");
    assert_eq!(document["metadata"]["name"], "web-7d9");
    assert!(
        document.get("status").is_none(),
        "status is volatile and must not be compared"
    );
    assert_eq!(requests.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn cluster_scoped_side_has_no_namespace() {
    let requests = Arc::new(AtomicUsize::new(0));
    let access = access_answering(StatusCode::OK, node("worker-1", "uid-node"), requests);
    let side = resource_compare_side_from(
        &access,
        "prod-eu".into(),
        "Node".into(),
        "worker-1".into(),
        None,
    )
    .await
    .expect("Node side should read");
    assert!(side.namespace.is_none());
    assert_eq!(side.uid, "uid-node");
}

#[tokio::test]
async fn invalid_scope_or_unknown_kind_never_reaches_the_api() {
    for (kind, ns) in [
        ("Node", Some("app")),
        ("Pod", None),
        ("Pod", Some("")),
        ("Widget", Some("app")),
    ] {
        let requests = Arc::new(AtomicUsize::new(0));
        let access = access_answering(StatusCode::OK, json!({}), requests.clone());
        resource_compare_side_from(
            &access,
            "prod".into(),
            kind.into(),
            "web".into(),
            ns.map(str::to_owned),
        )
        .await
        .unwrap_err();
        assert_eq!(requests.load(Ordering::SeqCst), 0);
    }
}

#[tokio::test]
async fn unavailable_sides_propagate_errors_without_fallback() {
    for (status, reason) in [
        (StatusCode::FORBIDDEN, "Forbidden"),
        (StatusCode::NOT_FOUND, "NotFound"),
        (StatusCode::SERVICE_UNAVAILABLE, "ServiceUnavailable"),
    ] {
        let requests = Arc::new(AtomicUsize::new(0));
        let access = access_answering(
            status,
            json!({"apiVersion":"v1","kind":"Status","status":"Failure","reason":reason,"message":reason,"code":status.as_u16()}),
            requests.clone(),
        );
        let error = resource_compare_side_from(
            &access,
            "prod".into(),
            "ReplicaSet".into(),
            "web".into(),
            Some("app".into()),
        )
        .await
        .unwrap_err();
        if status == StatusCode::FORBIDDEN {
            assert_eq!(error.kind, AppErrorKind::Forbidden);
        }
        if status == StatusCode::NOT_FOUND {
            assert_eq!(error.kind, AppErrorKind::NotFound);
        }
        assert_eq!(requests.load(Ordering::SeqCst), 1);
    }
}

#[test]
fn missing_or_stale_identity_is_never_filled_from_request() {
    for pointer in [
        "/apiVersion",
        "/kind",
        "/metadata/name",
        "/metadata/namespace",
        "/metadata/uid",
    ] {
        for value in [Value::Null, json!(" "), json!("other")] {
            if pointer == "/metadata/uid" && value == "other" {
                continue;
            }
            let mut object = replica_set("web", "app", "uid");
            *object.pointer_mut(pointer).unwrap() = value;
            assert!(checked_identity(&object, "ReplicaSet", "web", Some("app")).is_err());
        }
    }
}
