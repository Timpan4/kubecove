use super::*;
use crate::commands::FixedClusterAccess;
use http::{Request, Response};
use kube::client::Body;
use serde_json::{Value, json};

fn certificates(version: &str) -> DiscoveredResourceKind {
    DiscoveredResourceKind {
        group: "cert.example.com".into(),
        version: version.into(),
        api_version: format!("cert.example.com/{version}"),
        kind: "Certificate".into(),
        plural: "certificates".into(),
        short_names: Vec::new(),
        namespaced: true,
    }
}

fn answer(status: u16, body: &Value) -> Response<Body> {
    Response::builder()
        .status(status)
        .header(http::header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(body).unwrap()))
        .unwrap()
}

/// Lists certificates of `version` twice against a server that answers the
/// definition with `status` and `definition`. Returns the cells of each list's
/// row and how often the definition was read.
async fn lists(version: &str, status: u16, definition: Value) -> (Vec<Option<Value>>, usize) {
    let spec = "{\"secretName\":\"web-tls\"}";
    let (rows, reads) = printers(version, status, definition, spec).await;
    let cells = rows.into_iter().map(|row| Some(row?["cells"].clone()));
    (cells.collect(), reads)
}

/// As `lists`, with the columns beside the cells, for a certificate with `spec`.
async fn printers(
    version: &str,
    status: u16,
    definition: Value,
    spec: &str,
) -> (Vec<Option<Value>>, usize) {
    let (service, mut handle) = tower_test::mock::pair::<Request<Body>, Response<Body>>();
    let access = FixedClusterAccess::new(kube::Client::new(service, "default")).access();
    let served = async {
        let mut reads = 0;
        while let Some((request, send)) = handle.next_request().await {
            let path = request.uri().path().to_owned();
            if path.ends_with("/customresourcedefinitions/certificates.cert.example.com") {
                reads += 1;
                send.send_response(answer(status, &definition));
            } else {
                assert!(path.ends_with("/namespaces/apps/certificates"), "{path}");
                let list = format!(
                    r#"{{"kind": "CertificateList", "metadata": {{"resourceVersion": "7"}},
                    "items": [{{"metadata": {{"name": "web", "namespace": "apps"}},
                    "spec": {spec}, "status": {{"phase": "Issued"}}}}]}}"#
                );
                send.send_response(
                    Response::builder()
                        .header(http::header::CONTENT_TYPE, "application/json")
                        .body(Body::from(list.into_bytes()))
                        .unwrap(),
                );
            }
        }
        reads
    };
    let read = async {
        let store = ClusterLiveStore::default();
        let mut cells = Vec::new();
        for _ in 0..2 {
            let listed = dynamic_rows_with_columns(
                &access,
                &store,
                "dev".into(),
                certificates(version),
                Some("apps".into()),
            )
            .await
            .unwrap();
            let [row] = listed.rows.as_slice() else {
                panic!("expected one row");
            };
            assert_eq!(row.status.as_deref(), Some("Issued"));
            assert_eq!(listed.resource_version.as_deref(), Some("7"));
            cells.push(row.printer.as_ref().map(|p| json!(p)));
        }
        drop((access, store));
        cells
    };
    tokio::join!(read, served)
}

fn definition() -> Value {
    json!({"spec": {"versions": [
        {"name": "v1", "additionalPrinterColumns": [
            {"name": "Secret", "type": "string", "jsonPath": ".spec.secretName"}
        ]},
        {"name": "v2", "additionalPrinterColumns": [
            {"name": "Phase", "type": "string", "jsonPath": ".status.phase"}
        ]},
        {"name": "v3"}
    ]}})
}

// Failure modes: the columns of another served version show; every list reads
// the definition again.
#[tokio::test]
async fn rows_carry_the_columns_of_the_version_they_were_listed_with() {
    for (version, expected) in [
        ("v1", Some(json!([{"text": "web-tls"}]))),
        ("v2", Some(json!([{"text": "Issued"}]))),
        ("v3", None),
    ] {
        let (cells, reads) = lists(version, 200, definition()).await;
        assert_eq!(cells, [expected.clone(), expected], "{version}");
        assert_eq!(reads, 1, "{version}");
    }
}

// Failure modes: a field that no generic row reads fails the whole list because
// the kind declares columns, or the rows do not say that the columns are missing.
#[tokio::test]
async fn an_object_too_deep_for_its_columns_leaves_the_generic_rows() {
    let deep = format!("{}1{}", "{\"a\":".repeat(130), "}".repeat(130));
    let (rows, _) = printers("v2", 200, definition(), &deep).await;
    let expected = Some(json!({"columns": {"items": [], "unavailable": "failed"}, "cells": []}));
    assert_eq!(rows, [expected.clone(), expected]);
}

// Failure modes: a definition that cannot be read fails or empties the list, or
// the rows do not say why they lack columns; a kind without a CRD claims a gap.
#[tokio::test]
async fn an_unreadable_definition_leaves_the_generic_rows() {
    let failure = |code: u16, reason: &str| {
        json!({
            "kind": "Status", "apiVersion": "v1", "status": "Failure",
            "message": "refused", "reason": reason, "code": code
        })
    };
    for (status, body, reason) in [
        (403, failure(403, "Forbidden"), Some("denied")),
        (404, failure(404, "NotFound"), None),
        (500, failure(500, "InternalError"), Some("failed")),
        (200, json!({"spec": "malformed"}), Some("failed")),
    ] {
        let (rows, _) = printers("v1", status, body, "{}").await;
        let expected = reason
            .map(|reason| json!({"columns": {"items": [], "unavailable": reason}, "cells": []}));
        assert_eq!(rows, [expected.clone(), expected], "{status}");
    }
}
