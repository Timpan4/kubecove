//! Two users of one server with forwarded credentials (ADR 0022) and the same
//! context name, against one fake Kubernetes API that knows them only by
//! their tokens.
//!
//! Failure modes: a request without the caller's own token, or with the
//! kubeconfig's; a list, a running download, a watch, a denial or a stream
//! channel of one user that reaches the other; and a session or review ID that
//! works for a user it does not belong to.
use super::oidc_native_router_tests::{desktop_sign_in, state_with};
use super::*;
use axum::{
    body::{Body, Bytes},
    http::{Method, Uri},
};
use futures_util::stream;
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, jwk::Jwk};
use serde_json::json;
use std::{
    collections::HashMap,
    convert::Infallible,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::AsyncReadExt,
    net::TcpListener,
    sync::{Barrier, mpsc},
    time::timeout,
};

const CONTEXT: &str = "shared-context";
const NAMESPACE: &str = "team";
/// Watches start here, and every watch event is newer.
const LIST_VERSION: u64 = 10;
/// Ends a test that would otherwise hang. No passing run waits for it.
const HANG: Duration = Duration::from_secs(20);

/// One user's watch of one resource. The body is taken by the only request
/// that may open it.
struct Watch {
    events: mpsc::UnboundedSender<Bytes>,
    body: Option<mpsc::UnboundedReceiver<Bytes>>,
}

/// Authenticates as an API server with OIDC flags does, and answers by user:
/// each sees only objects named after them, and only alice may read Secrets.
struct FakeKubernetes {
    issuer: String,
    /// Every request in arrival order, as `<user> <verb> <resource>`.
    requests: Mutex<Vec<String>>,
    watches: Mutex<HashMap<String, Watch>>,
    version: AtomicU64,
    /// Lists over all namespaces answer only once two of them are running.
    both_listing: Barrier,
}

impl FakeKubernetes {
    async fn start(issuer: String) -> (Arc<Self>, String) {
        let api = Arc::new(Self {
            issuer,
            requests: Mutex::default(),
            watches: Mutex::default(),
            version: AtomicU64::new(LIST_VERSION),
            both_listing: Barrier::new(2),
        });
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new()
            .fallback(Self::answer)
            .with_state(Arc::clone(&api));
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (api, url)
    }

    fn user(&self, headers: &HeaderMap) -> Option<String> {
        let mut authorization = headers.get_all(header::AUTHORIZATION).iter();
        let token = authorization.next()?.to_str().ok()?;
        if authorization.next().is_some() {
            return None;
        }
        let key: Value = serde_json::from_str(include_str!("access_test_key.json")).unwrap();
        let key: Jwk = serde_json::from_value(key["jwk"].clone()).unwrap();
        let mut validation = Validation::new(Algorithm::RS256);
        validation.set_audience(&["kubernetes"]);
        validation.set_issuer(&[&self.issuer]);
        let claims = decode::<Value>(
            token.strip_prefix("Bearer ")?,
            &DecodingKey::from_jwk(&key).unwrap(),
            &validation,
        )
        .ok()?
        .claims;
        claims["sub"].as_str().map(str::to_owned)
    }

    async fn answer(
        State(api): State<Arc<Self>>,
        method: Method,
        uri: Uri,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        let path = uri.path().trim_start_matches('/');
        let query = uri.query().unwrap_or_default();
        let segments: Vec<&str> = path.split('/').collect();
        let (resource, name) = match segments[..] {
            ["api", "v1", "namespaces", NAMESPACE, resource, name] => (resource, Some(name)),
            ["api", "v1", "namespaces", NAMESPACE, resource]
            | ["api", "v1", resource]
            | ["apis", "authorization.k8s.io", "v1", resource] => (resource, None),
            _ => (path, None),
        };
        let verb = match (&method, name) {
            (&Method::GET, Some(_)) => "get",
            (&Method::GET, None) if query.contains("watch=true") => "watch",
            (&Method::GET, None) => "list",
            (&Method::PATCH, _) if query.contains("dryRun=All") => "dry-run",
            (&Method::PATCH, _) => "patch",
            _ => "create",
        };
        let user = api.user(&headers);
        api.requests.lock().unwrap().push(format!(
            "{} {verb} {resource}",
            user.as_deref().unwrap_or("unauthenticated")
        ));
        let Some(user) = user else {
            return failure(StatusCode::UNAUTHORIZED, "Unauthorized");
        };
        if resource == "secrets" && user != "alice" {
            return failure(StatusCode::FORBIDDEN, "Forbidden");
        }
        match verb {
            "watch" => return api.open_watch(&user, resource),
            "list" => {
                if !path.contains("namespaces") {
                    // Without a second list, the test fails on what it was sent.
                    let _ = timeout(HANG, api.both_listing.wait()).await;
                }
                return Json(json!({
                    "apiVersion": "meta.k8s.io/v1", "kind": "PartialObjectMetadataList",
                    "metadata": {"resourceVersion": LIST_VERSION.to_string()},
                    "items": [object(&format!("{user}-{resource}"), LIST_VERSION)],
                }))
                .into_response();
            }
            _ => {}
        }
        let sent: Value = serde_json::from_slice(&body).unwrap_or_default();
        if resource == "selfsubjectaccessreviews" {
            let mut review = sent;
            review["status"] = json!({"allowed": true});
            return (StatusCode::CREATED, Json(review)).into_response();
        }
        let mut found = object(name.unwrap_or_default(), LIST_VERSION);
        found["metadata"]["labels"] = sent["metadata"]["labels"].clone();
        Json(found).into_response()
    }

    fn with_watch<T>(&self, user: &str, resource: &str, f: impl FnOnce(&mut Watch) -> T) -> T {
        let mut watches = self.watches.lock().unwrap();
        f(watches
            .entry(format!("{user} {resource}"))
            .or_insert_with(|| {
                let (events, body) = mpsc::unbounded_channel();
                Watch {
                    events,
                    body: Some(body),
                }
            }))
    }

    fn open_watch(&self, user: &str, resource: &str) -> Response {
        let Some(body) = self.with_watch(user, resource, |watch| watch.body.take()) else {
            return failure(StatusCode::INTERNAL_SERVER_ERROR, "watched twice");
        };
        Body::from_stream(stream::unfold(body, |mut body| async {
            let event = body.recv().await?;
            Some((Ok::<_, Infallible>(event), body))
        }))
        .into_response()
    }

    /// Adds an object that only `user` can see.
    fn add(&self, user: &str, resource: &str, name: &str) {
        let version = self.version.fetch_add(1, Ordering::SeqCst) + 1;
        let event = json!({"type": "ADDED", "object": object(name, version)});
        self.with_watch(user, resource, |watch| {
            watch.events.send(format!("{event}\n").into()).unwrap();
        });
    }

    /// The requests since the last call, sorted.
    fn take_requests(&self) -> Vec<String> {
        let mut requests = std::mem::take(&mut *self.requests.lock().unwrap());
        requests.sort();
        requests
    }
}

fn failure(status: StatusCode, reason: &str) -> Response {
    let body = json!({
        "apiVersion": "v1", "kind": "Status", "status": "Failure",
        "code": status.as_u16(), "reason": reason, "message": reason,
    });
    (status, Json(body)).into_response()
}

fn object(name: &str, version: u64) -> Value {
    json!({
        "apiVersion": "v1", "kind": "ConfigMap",
        "metadata": {
            "name": name, "namespace": NAMESPACE, "uid": format!("uid-{name}"),
            "resourceVersion": version.to_string(),
        },
    })
}

/// A signed-in desktop client: a bearer, no cookie and no Origin.
struct User {
    http: reqwest::Client,
    origin: String,
    credential: String,
    session: String,
}

impl User {
    async fn sign_in(
        app: &Router,
        provider: &oidc::mock::MockProvider,
        host: &str,
        subject: &str,
    ) -> Self {
        provider.set_subject(subject);
        let mut user = Self {
            http: reqwest::Client::new(),
            origin: format!("http://{host}"),
            credential: desktop_sign_in(app, host).await,
            session: String::new(),
        };
        let (status, session) = user.post("/session", "", &json!({})).await;
        assert_eq!(status, StatusCode::OK, "{session}");
        session["resumeToken"]
            .as_str()
            .unwrap()
            .clone_into(&mut user.session);
        user
    }

    async fn post(&self, path: &str, session: &str, body: &Value) -> (StatusCode, Value) {
        let response = self
            .http
            .post(format!("{}/api/v1{path}", self.origin))
            .bearer_auth(&self.credential)
            .header("x-kubecove-session", session)
            .json(body)
            .send()
            .await
            .unwrap();
        (response.status(), response.json().await.unwrap())
    }

    async fn invoke(&self, command: &str, args: &Value) -> (StatusCode, Value) {
        self.post(&format!("/invoke/{command}"), &self.session, args)
            .await
    }

    /// The names of the listed rows, or the kind of the error.
    async fn list(&self, kind: &str, namespace: Option<&str>) -> Result<Vec<String>, String> {
        let args = json!({"clusterContext": CONTEXT, "kind": kind, "namespace": namespace});
        let (status, answer) = self.invoke("list_resources", &args).await;
        if status != StatusCode::OK {
            return Err(answer["kind"].as_str().unwrap().to_owned());
        }
        let rows = answer.as_array().unwrap();
        Ok(rows
            .iter()
            .map(|row| row["name"].as_str().unwrap().to_owned())
            .collect())
    }

    async fn watch(&self, kind: &str, channel: u64) {
        let args = json!({
            "clusterContext": CONTEXT,
            "keys": [{
                "resourceKind": {"kind": kind}, "namespace": NAMESPACE,
                "resourceVersion": LIST_VERSION.to_string(),
            }],
            "channel": format!("__KUBECOVE_CHANNEL__:{channel}"),
        });
        let (status, answer) = self.invoke("start_resource_watch", &args).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
    }

    async fn upgrade(&self, session: &str) -> reqwest::Response {
        self.http
            .get(format!(
                "{}/api/v1/channels?resumeToken={session}",
                self.origin
            ))
            .bearer_auth(&self.credential)
            .header(header::CONNECTION, "upgrade")
            .header(header::UPGRADE, "websocket")
            .header("sec-websocket-version", "13")
            .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")
            .send()
            .await
            .unwrap()
    }

    async fn connect(&self) -> Socket {
        let response = self.upgrade(&self.session).await;
        assert_eq!(response.status(), StatusCode::SWITCHING_PROTOCOLS);
        Socket(response.upgrade().await.unwrap())
    }
}

struct Socket(reqwest::Upgraded);

impl Socket {
    /// The server sends whole, unmasked text frames (RFC 6455, section 5.2).
    async fn frame(&mut self) -> Value {
        let head = self.0.read_u16().await.unwrap();
        assert_eq!(head >> 8, 0x81, "a text frame");
        let length = match head & 0xff {
            126 => u64::from(self.0.read_u16().await.unwrap()),
            127 => self.0.read_u64().await.unwrap(),
            length => u64::from(length),
        };
        let mut payload = vec![0; usize::try_from(length).unwrap()];
        self.0.read_exact(&mut payload).await.unwrap();
        serde_json::from_slice(&payload).unwrap()
    }

    /// The next thing the socket delivers after the start of a watch, as
    /// `<channel> <kind> <name>` for a row or `<channel> <status>`.
    async fn next(&mut self) -> String {
        loop {
            let frame = timeout(HANG, self.frame()).await.expect("a delivery");
            let (channel, message) = (&frame["channelId"], &frame["message"]);
            let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
            match (
                text(&message["type"]).as_str(),
                text(&message["status"]).as_str(),
            ) {
                ("started", _) | ("status", "connected") => {}
                ("status", status) => return format!("{channel} {status}"),
                ("resourceChanged", _) => {
                    let target = &message["target"];
                    let (kind, name) = (text(&target["kind"]), text(&target["name"]));
                    return format!("{channel} {kind} {name}");
                }
                _ => return frame.to_string(),
            }
        }
    }
}

/// The path the child process reads its kubeconfig from.
const CHILD_KUBECONFIG: &str = "KUBECOVE_SERVER_ISOLATION_KUBECONFIG";

// Forwarding is process-wide and cannot be turned off, and the kubeconfig comes
// from the environment. A child copy of this test binary gets both, so neither
// reaches the tests that run beside this one.
#[test]
fn two_users_of_one_context_never_share_an_answer() {
    if std::env::var_os(CHILD_KUBECONFIG).is_some() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(users_are_isolated());
        return;
    }
    let path = std::env::temp_dir().join(format!(
        "kubecove-server-isolation-{}.json",
        security::random_token().unwrap()
    ));
    let module = module_path!().split_once("::").unwrap().1;
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            &format!("{module}::two_users_of_one_context_never_share_an_answer"),
            "--exact",
            "--test-threads=1",
        ])
        .env(CHILD_KUBECONFIG, &path)
        .env("KUBECONFIG", &path)
        .output()
        .unwrap();
    let _ = std::fs::remove_file(path);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "child test failed:\n{stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The kubeconfig carries a credential of its own, which must never be sent.
fn write_kubeconfig(server: &str) {
    let kubeconfig = json!({
        "apiVersion": "v1", "kind": "Config",
        "clusters": [{"name": "fake", "cluster": {"server": server}}],
        "users": [{"name": "operator", "user": {"token": "operator"}}],
        "contexts": [{"name": CONTEXT, "context": {"cluster": "fake", "user": "operator"}}],
    });
    std::fs::write(
        std::env::var_os(CHILD_KUBECONFIG).unwrap(),
        kubeconfig.to_string(),
    )
    .unwrap();
}

async fn users_are_isolated() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = listener.local_addr().unwrap().to_string();
    let origin = format!("http://{host}");
    let (oidc, provider) = oidc::mock::fixture_with(&origin, Some("kubernetes"))
        .await
        .unwrap();
    kubecove_lib::commands::enable_forwarded_bearer();
    let (api, url) = FakeKubernetes::start(provider.base_url.clone()).await;
    write_kubeconfig(&url);
    let state = state_with(oidc, &host, &origin);
    let app = router(Arc::clone(&state));
    let routes = app.clone();
    let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });

    let alice = User::sign_in(&app, &provider, &host, "alice").await;
    let bob = User::sign_in(&app, &provider, &host, "bob").await;
    reads_are_separate(&api, &alice, &bob).await;
    watches_are_separate(&api, &alice, &bob).await;
    session_ids_are_separate(&api, &alice, &bob).await;
    review_ids_are_separate(&api, &alice, &bob).await;

    state.sessions.shutdown().await;
    server.abort();
}

async fn reads_are_separate(api: &FakeKubernetes, alice: &User, bob: &User) {
    let rows = |name: &str| Ok(vec![name.to_owned()]);
    assert_eq!(
        alice.list("ConfigMap", Some(NAMESPACE)).await,
        rows("alice-configmaps")
    );
    assert_eq!(
        bob.list("ConfigMap", Some(NAMESPACE)).await,
        rows("bob-configmaps")
    );
    assert_eq!(
        api.take_requests(),
        ["alice list configmaps", "bob list configmaps"],
        "each user's first read is their own request"
    );

    // Neither the rows nor the denial of one user answers the other.
    assert_eq!(
        alice.list("Secret", Some(NAMESPACE)).await,
        rows("alice-secrets")
    );
    assert_eq!(
        bob.list("Secret", Some(NAMESPACE)).await,
        Err("forbidden".into())
    );
    assert_eq!(
        alice.list("Secret", Some(NAMESPACE)).await,
        rows("alice-secrets")
    );
    let mut requests = api.take_requests();
    // Alice's second read may come from her own cache.
    requests.dedup();
    assert_eq!(requests, ["alice list secrets", "bob list secrets"]);

    // The API holds each answer until both requests run, so a shared download
    // would send one request.
    let (alices, bobs) = tokio::join!(alice.list("ConfigMap", None), bob.list("ConfigMap", None));
    assert_eq!(alices, rows("alice-configmaps"));
    assert_eq!(bobs, rows("bob-configmaps"));
    assert_eq!(
        api.take_requests(),
        ["alice list configmaps", "bob list configmaps"]
    );
}

/// Both users use the same channel numbers. Every step first reaches one user,
/// so a leaked copy would precede what the other user's socket gets next.
async fn watches_are_separate(api: &FakeKubernetes, alice: &User, bob: &User) {
    let mut alices = alice.connect().await;
    let mut bobs = bob.connect().await;
    for user in [alice, bob] {
        user.watch("ConfigMap", 1).await;
    }
    api.add("bob", "configmaps", "bob-first");
    assert_eq!(bobs.next().await, "1 ConfigMap bob-first");
    api.add("alice", "configmaps", "alice-first");
    assert_eq!(alices.next().await, "1 ConfigMap alice-first");

    for user in [alice, bob] {
        user.watch("Secret", 2).await;
    }
    assert_eq!(bobs.next().await, "2 forbidden");
    api.add("alice", "secrets", "alice-secret");
    assert_eq!(alices.next().await, "2 Secret alice-secret");
    api.add("bob", "configmaps", "bob-second");
    assert_eq!(bobs.next().await, "1 ConfigMap bob-second");

    assert_eq!(
        api.take_requests(),
        [
            "alice watch configmaps",
            "alice watch secrets",
            "bob watch configmaps",
            "bob watch secrets",
        ]
    );
}

async fn session_ids_are_separate(api: &FakeKubernetes, alice: &User, bob: &User) {
    let list = json!({"clusterContext": CONTEXT, "kind": "Secret", "namespace": NAMESPACE});
    let resume = json!({"resumeToken": alice.session});
    for (path, body) in [
        ("/invoke/list_resources", &list),
        ("/session", &resume),
        ("/channels/1/close", &json!({})),
        ("/session/close", &json!({})),
    ] {
        let (status, error) = bob.post(path, &alice.session, body).await;
        assert_eq!(status, StatusCode::CONFLICT, "{path}: {error}");
        assert_eq!(
            error["message"], "session belongs to another identity",
            "{path}"
        );
    }
    let upgrade = bob.upgrade(&alice.session).await;
    assert_eq!(upgrade.status(), StatusCode::CONFLICT);
    assert_eq!(api.take_requests(), [""; 0], "nothing reached Kubernetes");
    let (status, session) = alice.post("/session", "", &resume).await;
    assert_eq!(status, StatusCode::OK, "alice's session is still open");
    assert_eq!(session["resumeToken"], alice.session.as_str());
}

async fn review_ids_are_separate(api: &FakeKubernetes, alice: &User, bob: &User) {
    let edit = json!({"request": {
        "clusterContext": CONTEXT, "kind": "ConfigMap", "name": "settings",
        "namespace": NAMESPACE, "action": "edit",
        "edits": {"labels": {"team": "platform"}},
    }});
    let (status, review) = alice.invoke("preview_resource_action", &edit).await;
    assert_eq!(status, StatusCode::OK, "{review}");
    assert_eq!(
        api.take_requests(),
        ["alice dry-run configmaps", "alice get configmaps"]
    );

    let confirmation = json!({"confirmation": {"reviewId": review["reviewId"]}});
    let (status, error) = bob.invoke("execute_resource_action", &confirmation).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{error}");
    assert_eq!(error["kind"], "confirmationRequired");
    assert_eq!(api.take_requests(), [""; 0], "nothing reached Kubernetes");

    // The ID was valid all along, and bob's attempt did not use it up.
    let (status, result) = alice.invoke("execute_resource_action", &confirmation).await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert_eq!(
        api.take_requests(),
        [
            "alice create selfsubjectaccessreviews",
            "alice dry-run configmaps",
            "alice get configmaps",
            "alice patch configmaps",
        ]
    );
}
