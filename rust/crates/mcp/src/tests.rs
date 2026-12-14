//! Boundary tests for the MCP endpoint (ADR 0028 verification list).
//!
//! Failure modes:
//! - A request without the token, with a wrong token, with another scheme, or with two
//!   Authorization headers reaches the tools.
//! - A web page reaches the desktop endpoint by DNS rebinding (a foreign Host) or a
//!   cross-origin request (any Origin).
//! - The tool list holds a tool beyond `TOOL_NAMES` or one not annotated read-only.
//! - `describe_resource` or `get_resource_yaml` returns Secret values, including through
//!   kubectl's last-applied annotation.
//! - A tool asks for a client other than a Read client.
//! - `list_resource_kinds` misses a kind by its short name, or fails outright when the
//!   user may not list custom resource definitions.
//! - A stopped endpoint still serves requests on a connection that stayed open.
//! - Paging skips or repeats rows, or reports a next page after the last one.
//! - The token file is readable by other users, changes across restarts, survives
//!   rotation, cannot be created before the config directory exists, or leaves a
//!   staging file behind.

mod helm;

use crate::{
    EndpointPolicy, McpContext, McpEndpoint, TOOL_NAMES, compact::page, load_or_create_token,
    rotate_token,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use bytes::Bytes;
use http::{Request, Response, StatusCode, header};
use http_body_util::{BodyExt as _, Full};
use kube::{Client, client::Body};
use kubecove_kube::commands::{ClientIntent, ClusterLiveStore, FixedClusterAccess};
use serde_json::{Value, json};
use std::{
    convert::Infallible,
    num::NonZeroUsize,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use tokio_util::sync::CancellationToken;

const TOKEN: &str = "test-token";
const SECRET_VALUE: &str = "hunter2-database-password";

fn endpoint(cluster: &Arc<FixedClusterAccess>) -> McpEndpoint {
    endpoint_until(cluster, CancellationToken::new())
}

fn endpoint_until(cluster: &Arc<FixedClusterAccess>, shutdown: CancellationToken) -> McpEndpoint {
    let context = McpContext::new(ClusterLiveStore::default(), Some(cluster.scope()));
    McpEndpoint::new(
        Arc::new(context),
        TOKEN.to_owned(),
        EndpointPolicy::loopback(),
        shutdown,
    )
}

/// A cluster that serves one Secret, carrying its value in `data` and in kubectl's
/// last-applied annotation, and no events.
fn cluster() -> Arc<FixedClusterAccess> {
    let encoded = STANDARD.encode(SECRET_VALUE);
    let last_applied =
        json!({"apiVersion": "v1", "kind": "Secret", "stringData": {"password": SECRET_VALUE}})
            .to_string();
    let secret = json!({
        "apiVersion": "v1",
        "kind": "Secret",
        "metadata": {
            "name": "db",
            "namespace": "apps",
            "uid": "secret-uid",
            "annotations": {"kubectl.kubernetes.io/last-applied-configuration": last_applied},
        },
        "type": "Opaque",
        "data": {"password": encoded},
    });
    let service = tower::service_fn(move |request: Request<Body>| {
        let (status, body) = match request.uri().path() {
            "/api/v1/namespaces/apps/secrets/db" => (StatusCode::OK, secret.clone()),
            "/api/v1/namespaces/apps/events" => (
                StatusCode::OK,
                json!({"apiVersion": "v1", "kind": "EventList", "metadata": {}, "items": []}),
            ),
            "/apis/apiextensions.k8s.io/v1/customresourcedefinitions" => (
                StatusCode::FORBIDDEN,
                json!({"apiVersion": "v1", "kind": "Status", "status": "Failure", "reason": "Forbidden", "code": 403}),
            ),
            _ => (
                StatusCode::NOT_FOUND,
                json!({"apiVersion": "v1", "kind": "Status", "status": "Failure", "reason": "NotFound", "code": 404}),
            ),
        };
        let mut response = Response::new(Body::from(body.to_string().into_bytes()));
        *response.status_mut() = status;
        async move { Ok::<_, Infallible>(response) }
    });
    FixedClusterAccess::new(Client::new(service, "default"))
}

fn request(headers: &[(&str, &str)], body: &Value) -> Request<Full<Bytes>> {
    let mut builder = Request::post("/mcp")
        .header(header::HOST, "127.0.0.1:47615")
        .header(header::ACCEPT, "application/json, text/event-stream")
        .header(header::CONTENT_TYPE, "application/json");
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    builder
        .body(Full::new(Bytes::from(body.to_string())))
        .unwrap()
}

const AUTHORIZED: (&str, &str) = ("authorization", "Bearer test-token");

async fn send(endpoint: &McpEndpoint, request: Request<Full<Bytes>>) -> (StatusCode, Bytes) {
    let response = endpoint.handle(request).await;
    let status = response.status();
    (
        status,
        response.into_body().collect().await.unwrap().to_bytes(),
    )
}

fn list_tools() -> Value {
    json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}})
}

/// Calls a tool and returns its decoded JSON result, failing on a tool error.
async fn call(endpoint: &McpEndpoint, name: &str, arguments: Value) -> (String, Value) {
    let body = json!({
        "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {"name": name, "arguments": arguments},
    });
    let (status, bytes) = send(endpoint, request(&[AUTHORIZED], &body)).await;
    assert_eq!(status, StatusCode::OK);
    let message: Value = serde_json::from_slice(&bytes).unwrap();
    let result = &message["result"];
    let text = result["content"][0]["text"].as_str().unwrap().to_owned();
    assert_ne!(result["isError"], true, "{name} failed: {text}");
    (text.clone(), serde_json::from_str(&text).unwrap())
}

/// Calls a tool that must fail and returns its error text.
async fn call_error(endpoint: &McpEndpoint, name: &str, arguments: Value) -> String {
    let body = json!({
        "jsonrpc": "2.0", "id": 3, "method": "tools/call",
        "params": {"name": name, "arguments": arguments},
    });
    let (_, bytes) = send(endpoint, request(&[AUTHORIZED], &body)).await;
    let message: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(message["result"]["isError"], true, "{message}");
    message["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[tokio::test]
async fn requests_without_the_bearer_token_never_reach_the_tools() {
    let endpoint = endpoint(&cluster());
    let refused: [&[(&str, &str)]; 5] = [
        &[],
        &[("authorization", "Bearer wrong-token")],
        &[("authorization", "Basic dGVzdC10b2tlbg==")],
        &[("authorization", "Bearertest-token")],
        &[AUTHORIZED, AUTHORIZED],
    ];
    for headers in refused {
        let (status, _) = send(&endpoint, request(headers, &list_tools())).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{headers:?}");
    }
    // The scheme name is case-insensitive; the token is not.
    for value in ["Bearer test-token", "bearer test-token"] {
        let headers = [("authorization", value)];
        let (status, _) = send(&endpoint, request(&headers, &list_tools())).await;
        assert_eq!(status, StatusCode::OK, "{value}");
    }
}

#[tokio::test]
async fn desktop_endpoint_refuses_foreign_hosts_and_every_browser_origin() {
    let endpoint = endpoint(&cluster());
    for headers in [
        [AUTHORIZED, ("host", "attacker.example:47615")],
        [AUTHORIZED, ("origin", "http://127.0.0.1:47615")],
        [AUTHORIZED, ("origin", "https://attacker.example")],
    ] {
        let mut request = request(&headers[..1], &list_tools());
        let (name, value) = headers[1];
        request.headers_mut().insert(name, value.parse().unwrap());
        let (status, _) = send(&endpoint, request).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{name}: {value}");
    }
}

#[tokio::test]
async fn tool_list_is_exactly_the_read_only_tools() {
    let (status, bytes) = send(&endpoint(&cluster()), request(&[AUTHORIZED], &list_tools())).await;
    assert_eq!(status, StatusCode::OK);
    let message: Value = serde_json::from_slice(&bytes).unwrap();
    let tools = message["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, TOOL_NAMES);
    for tool in tools {
        assert_eq!(
            tool["annotations"]["readOnlyHint"], true,
            "{}",
            tool["name"]
        );
        assert_eq!(
            tool["annotations"]["destructiveHint"], false,
            "{}",
            tool["name"]
        );
        assert_eq!(tool["inputSchema"]["type"], "object", "{}", tool["name"]);
        let limit = &tool["inputSchema"]["properties"]["limit"];
        if !limit.is_null() {
            assert_eq!(limit["minimum"], 1, "{}: {limit}", tool["name"]);
        }
    }
}

#[tokio::test]
async fn secret_values_never_leave_through_describe_or_yaml() {
    let cluster = cluster();
    let endpoint = endpoint(&cluster);
    let arguments =
        json!({"context": "fixed", "kind": "Secret", "namespace": "apps", "name": "db"});
    let (described, body) = call(&endpoint, "describe_resource", arguments.clone()).await;
    assert_eq!(body["summary"]["name"], "db");
    assert!(
        body["fields"]["data"]["password"].is_string(),
        "the key stays visible"
    );
    let (yaml_response, yaml) = call(&endpoint, "get_resource_yaml", arguments).await;
    let document: Value = serde_yaml::from_str(yaml["yaml"].as_str().unwrap()).unwrap();
    assert_eq!(body["fields"]["data"], document["data"]);
    assert_eq!(body["fields"]["type"], document["type"]);
    for text in [&described, &yaml_response] {
        assert!(!text.contains(SECRET_VALUE));
        assert!(!text.contains(&STANDARD.encode(SECRET_VALUE)));
    }
    let intents = cluster.intents();
    assert_ne!(intents, Vec::new());
    assert!(
        intents.iter().all(|intent| *intent == ClientIntent::Read),
        "{intents:?}"
    );
}

#[tokio::test]
async fn stopped_endpoint_refuses_requests_on_connections_still_open() {
    let shutdown = CancellationToken::new();
    let endpoint = endpoint_until(&cluster(), shutdown.clone());
    let (status, _) = send(&endpoint, request(&[AUTHORIZED], &list_tools())).await;
    assert_eq!(status, StatusCode::OK);
    shutdown.cancel();
    let (status, _) = send(&endpoint, request(&[AUTHORIZED], &list_tools())).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn kind_catalog_matches_short_names_and_survives_forbidden_crd_listing() {
    let endpoint = endpoint(&cluster());
    let (_, body) = call(
        &endpoint,
        "list_resource_kinds",
        json!({"context": "fixed", "query": "svc"}),
    )
    .await;
    assert_eq!(body["kinds"][0]["kind"], "Service", "{body}");
    assert_eq!(body["kinds"][0]["shortNames"], json!(["svc"]));
    assert_eq!(body["warnings"].as_array().map(Vec::len), Some(1), "{body}");

    let (_, topology) = call(
        &endpoint,
        "get_resource_topology",
        json!({"context": "fixed", "namespace": "apps", "mode": "ownership"}),
    )
    .await;
    let warnings = topology["warnings"].as_array().unwrap();
    assert!(
        warnings.iter().any(|warning| warning
            .as_str()
            .unwrap()
            .starts_with("custom resources are not shown")),
        "{topology}"
    );
}

/// Two Services, of which the API server selects `web` for `app=web`; a
/// `SubjectAccessReview` that denies; and a Pod log longer than the 256 KiB budget, oldest
/// line first.
fn troubleshooting_cluster() -> Arc<FixedClusterAccess> {
    use std::fmt::Write as _;
    let service = |name: &str| {
        json!({"metadata": {"name": name, "namespace": "apps", "uid": name,
                             "creationTimestamp": "2026-11-01T00:00:00Z"},
               "spec": {"type": "ClusterIP"}})
    };
    let line = "x".repeat(1024);
    let mut log = String::new();
    for index in 0..300 {
        writeln!(log, "{index:04} {line}").unwrap();
    }
    let service = tower::service_fn(move |request: Request<Body>| {
        let query = request.uri().query().unwrap_or("").to_owned();
        let (status, body) = match request.uri().path() {
            "/api/v1/namespaces/apps/services" => {
                let items = if query.contains("labelSelector=app%3Dweb") {
                    vec![service("web")]
                } else {
                    vec![service("web"), service("db")]
                };
                let list = json!({"apiVersion": "v1", "kind": "ServiceList",
                                  "metadata": {"resourceVersion": "1"}, "items": items});
                (StatusCode::OK, list.to_string())
            }
            "/apis/authorization.k8s.io/v1/subjectaccessreviews" => {
                let review = json!({"apiVersion": "authorization.k8s.io/v1",
                    "kind": "SubjectAccessReview", "spec": {},
                    "status": {"allowed": false, "denied": true, "reason": "no RoleBinding"}});
                (StatusCode::CREATED, review.to_string())
            }
            "/api/v1/namespaces/apps/pods/web/log" => (StatusCode::OK, log.clone()),
            _ => (
                StatusCode::NOT_FOUND,
                json!({"apiVersion": "v1", "kind": "Status", "status": "Failure", "reason": "NotFound", "code": 404}).to_string(),
            ),
        };
        let mut response = Response::new(Body::from(body.into_bytes()));
        *response.status_mut() = status;
        async move { Ok::<_, Infallible>(response) }
    });
    FixedClusterAccess::new(Client::new(service, "default"))
}

// Failure modes: the selector never reaches the API server, so every row returns; selected
// rows lose the enrichment unfiltered rows carry; an RBAC denial reads as allowed or as a
// tool error; a long log returns more than 256 KiB, keeps the oldest lines instead of the
// newest, or does not say it dropped lines.
#[tokio::test]
async fn troubleshooting_tools_filter_explain_and_bound_their_results() {
    let cluster = troubleshooting_cluster();
    let endpoint = endpoint(&cluster);
    let list = |selector: Option<&str>| {
        let mut arguments = json!({"context": "fixed", "kind": "svc", "namespace": "apps"});
        if let Some(selector) = selector {
            arguments["labelSelector"] = selector.into();
        }
        call(&endpoint, "list_resources", arguments)
    };
    let (_, all) = list(None).await;
    assert_eq!(all["total"], 2, "{all}");
    let (_, selected) = list(Some("app=web")).await;
    assert_eq!(selected["total"], 1, "{selected}");
    assert_eq!(selected["resources"][0], all["resources"][1]);

    let review_arguments = |identity: Value| {
        json!({"context": "fixed", "identity": identity,
               "target": {"kind": "resource", "verb": "list", "resource": "pods"}})
    };
    let (_, review) = call(
        &endpoint,
        "review_rbac_access",
        review_arguments(json!({"kind": "user", "username": "alice", "groups": ["dev"]})),
    )
    .await;
    assert_eq!(review["outcome"], "denied", "{review}");
    assert_eq!(review["reason"], "no RoleBinding");
    // `group` for `groups` would review the user without the group.
    let text = call_error(
        &endpoint,
        "review_rbac_access",
        review_arguments(json!({"kind": "user", "username": "alice", "group": "dev"})),
    )
    .await;
    assert!(
        text.contains("invalid arguments") && text.contains("unknown field `group`"),
        "{text}"
    );
    let text = call_error(
        &endpoint,
        "list_resources",
        json!({"context": "fixed", "kind": "svc", "namespace": "apps", "limit": 0}),
    )
    .await;
    assert!(text.contains("invalid arguments"), "{text}");

    let (_, logs) = call(
        &endpoint,
        "get_pod_logs",
        json!({"context": "fixed", "namespace": "apps", "pod": "web", "container": "app",
               "tailLines": 1000}),
    )
    .await;
    let lines: Vec<&str> = logs["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|line| line.as_str().unwrap())
        .collect();
    assert_eq!(logs["truncated"], true);
    assert!(lines.iter().map(|line| line.len()).sum::<usize>() <= 256 * 1024);
    assert!(
        lines.last().unwrap().starts_with("0299 "),
        "the newest line is kept"
    );
    assert!(
        !lines.first().unwrap().starts_with("0000 "),
        "the oldest line is dropped"
    );
    assert_eq!(logs["lineCount"], lines.len());
}

#[test]
fn pages_cover_every_row_once_and_end_without_a_next_offset() {
    let rows: Vec<usize> = (0..7).collect();
    let mut seen = Vec::new();
    let mut offset = Some(0);
    while let Some(start) = offset {
        let page = page(rows.clone(), NonZeroUsize::new(3), Some(start));
        assert_eq!(page.total, 7);
        assert_eq!(page.offset, start);
        seen.extend(page.items);
        offset = page.next_offset;
    }
    assert_eq!(seen, rows);
    let past_end = page(rows, NonZeroUsize::new(3), Some(50));
    assert_eq!(past_end.items, Vec::<usize>::new());
    assert_eq!(past_end.next_offset, None);
}

#[test]
fn token_file_is_private_stable_and_replaced_on_rotation() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    // A fresh install has no config directory yet.
    let root = std::env::temp_dir().join(format!("kubecove-mcp-token-{nanos}"));
    let dir = root.join("config");
    let first = load_or_create_token(&dir).unwrap();
    assert_eq!(
        first.len(),
        43,
        "32 random bytes, base64url without padding"
    );
    assert_eq!(load_or_create_token(&dir).unwrap(), first);
    let rotated = rotate_token(&dir).unwrap();
    assert_ne!(rotated, first);
    assert_eq!(load_or_create_token(&dir).unwrap(), rotated);
    assert_eq!(
        std::fs::read_dir(&dir).unwrap().count(),
        1,
        "no staging file is left"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let path = dir.join(crate::TOKEN_FILE_NAME);
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // A file loosened by hand is restricted again on load.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(load_or_create_token(&dir).unwrap(), rotated);
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    std::fs::remove_dir_all(root).unwrap();
}
