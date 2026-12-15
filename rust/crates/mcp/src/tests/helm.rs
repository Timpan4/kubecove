//! Helm tools must report partial coverage and unavailable rows without passing
//! Kubernetes error bodies or free-form status strings to the agent transcript.
use super::*;

fn helm_cluster() -> Arc<FixedClusterAccess> {
    let release = json!({
        "name": "cart", "namespace": "apps", "version": 1,
        "manifest": "apiVersion: v1\nkind: Pod\nmetadata: {name: unavailable}\n---\napiVersion: v1\nkind: Pod\nmetadata: {name: live}\n"
    });
    let config = json!({
        "apiVersion": "v1", "kind": "ConfigMap",
        "metadata": {"namespace": "apps", "name": "cart-release", "labels": {"owner": "helm", "name": "cart"}},
        "data": {"release": STANDARD.encode(release.to_string())}
    });
    let service = tower::service_fn(move |request: Request<Body>| {
        let path = request.uri().path().trim_end_matches('/');
        let mut status = StatusCode::OK;
        let body = match path {
            "/api/v1/namespaces/apps/configmaps" => json!({
                "kind": "ConfigMapList", "apiVersion": "v1", "metadata": {}, "items": [config]
            }),
            "/api/v1/namespaces/apps/configmaps/cart-release" => config.clone(),
            "/api" => {
                json!({"kind":"APIVersions","versions":["v1"],"serverAddressByClientCIDRs":[]})
            }
            "/apis" => json!({"kind":"APIGroupList","groups":[]}),
            "/api/v1" => json!({"kind":"APIResourceList","groupVersion":"v1","resources":[
                {"kind":"Pod","name":"pods","singularName":"pod","namespaced":true,"verbs":["get","list"]}
            ]}),
            "/api/v1/namespaces/apps/pods/live" => json!({
                "kind":"Pod","apiVersion":"v1","metadata":{"name":"live","namespace":"apps"},
                "status":{"phase":"private-phase"}
            }),
            "/api/v1/namespaces/apps/secrets"
            | "/api/v1/namespaces/apps/pods"
            | "/api/v1/namespaces/apps/pods/unavailable"
            | "/api/v1/namespaces/blocked/secrets"
            | "/api/v1/namespaces/blocked/configmaps" => {
                status = StatusCode::BAD_REQUEST;
                json!({"kind":"Status","apiVersion":"v1","status":"Failure","reason":"BadRequest",
                    "code":400,"message":format!("private-diagnostic for {path}")})
            }
            _ => panic!("unexpected Helm fixture read {path}"),
        };
        let mut response = Response::new(Body::from(body.to_string().into_bytes()));
        *response.status_mut() = status;
        async move { Ok::<_, Infallible>(response) }
    });
    FixedClusterAccess::new(Client::new(service, "default"))
}

#[tokio::test]
async fn helm_partial_results_keep_drift_and_coverage_without_backend_text() {
    let endpoint = endpoint(&helm_cluster());
    let args = json!({"context":"fixed","namespace":"apps","name":"cart"});
    let (text, body) = call(&endpoint, "get_helm_release", args).await;
    assert_eq!(body["totals"]["unavailable"], 1);
    assert_eq!(body["totals"]["unlabeledLive"], 1);
    assert_eq!(body["resources"].as_array().unwrap().len(), 2);
    assert!(body["warnings"].as_array().unwrap().len() >= 3);
    assert!(!text.contains("private-"), "{text}");
}

#[tokio::test]
async fn helm_storage_failures_do_not_quote_the_api_response() {
    let endpoint = endpoint(&helm_cluster());
    let args = json!({"context":"fixed","namespace":"apps"});
    let (text, body) = call(&endpoint, "list_helm_releases", args).await;
    assert_eq!(body["releases"][0]["name"], "cart");
    assert_eq!(body["warnings"].as_array().unwrap().len(), 1);
    assert!(!text.contains("private-"), "{text}");

    let args = json!({"context":"fixed","namespace":"blocked"});
    let error = call_error(&endpoint, "list_helm_releases", args).await;
    assert!(!error.contains("private-"), "{error}");
    assert!(serde_json::from_str::<Value>(&error).unwrap()["kind"].is_string());
}
