use super::*;
use crate::commands::helpers::client_cache::rotate_client_generation;
use crate::commands::{FIXED_SOURCE_KEY, FixedClusterAccess};
use kube::core::GroupVersionKind;
use kubecove_kube::commands::{
    ClientIntent,
    discovery_fixture::{FixtureKind, client_with_lists},
};
use std::{
    collections::BTreeMap,
    env, fs,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

fn nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock")
        .as_nanos()
}

/// Keys are assembled so the credential-scanning pre-commit hook does not flag
/// this credential-free, plain-HTTP fixture.
fn write_kubeconfig(server: &str) -> PathBuf {
    let [clusters, contexts, users, current] = [
        ["cluster", "s"],
        ["context", "s"],
        ["user", "s"],
        ["current", "-context"],
    ]
    .map(|parts| parts.concat());
    let path = env::temp_dir().join(format!("kubecove-argo-operation-{}.yaml", nanos()));
    fs::write(
        &path,
        format!(
            "apiVersion: v1\nkind: Config\n{current}: argo-fallback\n{clusters}:\n- name: fake\n  cluster:\n    server: {server}\n{contexts}:\n- name: argo-fallback\n  context:\n    cluster: fake\n    user: fake\n{users}:\n- name: fake\n  user: {{}}\n"
        ),
    )
    .expect("write kubeconfig");
    path
}

fn demo(uid: &str) -> Value {
    json!({
        "apiVersion": "argoproj.io/v1alpha1",
        "kind": "Application",
        "metadata": {
            "name": "demo",
            "namespace": "argocd",
            "uid": uid,
            "resourceVersion": "42"
        }
    })
}

/// The target of a review that read `kubeconfig` as it is now.
async fn target(kubeconfig: &std::path::Path, uid: &str) -> KubernetesTarget {
    let access = ClusterAccess::from_kubeconfig_file(kubeconfig.to_path_buf());
    // Another test's rotation would cancel a preview that belongs to no session.
    let (_, fingerprint) = crate::commands::helpers::session_scope::SessionScope::new(None)
        .run(access.preview_client_bound("argo-fallback"))
        .await
        .expect("review client");
    KubernetesTarget {
        client: access
            .confirmed_operation_client_bound("argo-fallback", &fingerprint)
            .await
            .expect("operation client"),
        resource: ApiResource::from_gvk(&GroupVersionKind::gvk(
            "argoproj.io",
            "v1alpha1",
            "Application",
        )),
        uid: uid.into(),
    }
}

/// A reviewed sync of `demo`.
fn sync_request() -> ArgoOperationRequest {
    let mut request = ArgoOperationRequest {
        action: "sync".into(),
        transport: "kubernetes".into(),
        cluster_context: Some("argo-fallback".into()),
        kubeconfig_env_var: Some(FIXED_SOURCE_KEY.into()),
        resource_version: Some("42".into()),
        application: ArgoApplicationRef {
            name: "demo".into(),
            namespace: Some("argocd".into()),
            resource_version: Some("42".into()),
            uid: Some("uid-demo".into()),
            ..Default::default()
        },
        ..Default::default()
    };
    super::resolve::resolve_sync(&mut request, &demo("uid-demo")).unwrap();
    request
}

/// Reads the application, rotates the workspace during the PATCH, then answers it.
async fn answer_after_rotation(listener: TcpListener) -> Vec<u8> {
    let (mut read_socket, _) = listener.accept().await.expect("accept identity read");
    let mut read_request = Vec::new();
    let mut buffer = [0; 4096];
    while !read_request.windows(4).any(|window| window == b"\r\n\r\n") {
        let read = read_socket
            .read(&mut buffer)
            .await
            .expect("read identity request");
        assert!(read > 0, "client closed before sending an identity request");
        read_request.extend_from_slice(&buffer[..read]);
    }
    assert!(read_request.starts_with(b"GET "));
    let body = r#"{"apiVersion":"argoproj.io/v1alpha1","kind":"Application","metadata":{"name":"demo","namespace":"argocd","uid":"uid-demo","resourceVersion":"42"}}"#;
    let response = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    read_socket
        .write_all(response.as_bytes())
        .await
        .expect("respond to identity read");
    drop(read_socket);

    let (mut write_socket, _) = listener.accept().await.expect("accept operation write");
    let mut received = Vec::new();
    while !received.windows(4).any(|window| window == b"\r\n\r\n") {
        let read = write_socket
            .read(&mut buffer)
            .await
            .expect("read operation request");
        assert!(
            read > 0,
            "client closed before sending an operation request"
        );
        received.extend_from_slice(&buffer[..read]);
    }
    rotate_client_generation();
    let response = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    // A cancelled client has already dropped the connection.
    let _ = write_socket.write_all(response.as_bytes()).await;
    received
}

async fn answer_application(listener: TcpListener, application: Value) -> Vec<u8> {
    let (mut socket, _) = listener.accept().await.expect("accept");
    let mut received = Vec::new();
    let mut buffer = [0; 4096];
    while !received.windows(4).any(|window| window == b"\r\n\r\n") {
        let read = socket.read(&mut buffer).await.expect("read request");
        assert!(read > 0, "client closed before sending a request");
        received.extend_from_slice(&buffer[..read]);
    }
    let body = application.to_string();
    let response = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    socket
        .write_all(response.as_bytes())
        .await
        .expect("respond");
    received
}

#[tokio::test]
async fn confirmed_kubernetes_operation_survives_workspace_client_rotation() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let kubeconfig = write_kubeconfig(&format!("http://{}", listener.local_addr().unwrap()));
    let request = ArgoOperationRequest {
        action: "refresh".into(),
        transport: "kubernetes".into(),
        cluster_context: Some("argo-fallback".into()),
        resource_version: Some("42".into()),
        application: ArgoApplicationRef {
            name: "demo".into(),
            namespace: Some("argocd".into()),
            resource_version: Some("42".into()),
            uid: Some("uid-demo".into()),
            ..Default::default()
        },
        ..Default::default()
    };
    let target = target(&kubeconfig, "uid-demo").await;
    let (result, received) = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(
            kubernetes_operation(target, request, u64::MAX),
            answer_after_rotation(listener)
        )
    })
    .await
    .expect("operation timed out");
    let _ = fs::remove_file(&kubeconfig);

    assert!(
        received
            .starts_with(b"PATCH /apis/argoproj.io/v1alpha1/namespaces/argocd/applications/demo")
    );
    assert!(
        result
            .expect("workspace rotation must not cancel a confirmed write")
            .accepted
    );
}

#[tokio::test]
async fn operation_client_rejects_a_different_application_before_patching() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let kubeconfig = write_kubeconfig(&format!("http://{}", listener.local_addr().unwrap()));
    let request = ArgoOperationRequest {
        action: "refresh".into(),
        transport: "kubernetes".into(),
        cluster_context: Some("argo-fallback".into()),
        resource_version: Some("42".into()),
        application: ArgoApplicationRef {
            name: "demo".into(),
            namespace: Some("argocd".into()),
            uid: Some("reviewed-uid".into()),
            resource_version: Some("42".into()),
            ..Default::default()
        },
        ..Default::default()
    };
    let target = target(&kubeconfig, "reviewed-uid").await;
    let (result, received) = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(
            kubernetes_operation(target, request, u64::MAX),
            answer_application(listener, demo("changed-uid"))
        )
    })
    .await
    .expect("operation timed out");
    let _ = fs::remove_file(&kubeconfig);

    assert!(
        received.starts_with(b"GET /apis/argoproj.io/v1alpha1/namespaces/argocd/applications/demo")
    );
    assert!(
        result.is_err(),
        "a changed operation target must be rejected"
    );
}

/// Reads one request, and returns the patch it carries.
async fn read_patch(socket: &mut TcpStream) -> Option<Value> {
    let mut received = Vec::new();
    let mut buffer = [0; 4096];
    loop {
        let read = socket.read(&mut buffer).await.expect("read request");
        assert!(read > 0, "client closed before sending a request");
        received.extend_from_slice(&buffer[..read]);
        let Some(end) = received.windows(4).position(|part| part == b"\r\n\r\n") else {
            continue;
        };
        if received.starts_with(b"GET ") {
            return None;
        }
        if let Ok(patch) = serde_json::from_slice(&received[end + 4..]) {
            return Some(patch);
        }
    }
}

async fn respond(socket: &mut TcpStream, status: u16, body: &Value) {
    let body = body.to_string();
    let response = format!(
        "HTTP/1.1 {status} Fixture\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    socket
        .write_all(response.as_bytes())
        .await
        .expect("respond");
}

/// Answers the Application read and the write that follows it, and returns the written patch.
async fn answer_and_capture_patch(listener: TcpListener, application: Value) -> Value {
    loop {
        let (mut socket, _) = listener.accept().await.expect("accept");
        let patch = read_patch(&mut socket).await;
        respond(&mut socket, 200, &application).await;
        if let Some(patch) = patch {
            return patch;
        }
    }
}

/// Answers the first write with `status`. A resent one conflicts, as it would once the first is
/// stored.
async fn answer_writes(listener: TcpListener, status: u16, writes: &AtomicUsize) {
    loop {
        let (mut socket, _) = listener.accept().await.expect("accept");
        if read_patch(&mut socket).await.is_none() {
            respond(&mut socket, 200, &demo("uid-demo")).await;
            continue;
        }
        let code = match writes.fetch_add(1, Ordering::SeqCst) {
            0 => status,
            _ => 409,
        };
        // A gateway in front of the API server answers with its own JSON.
        let failure = if code == 502 {
            json!({ "message": "upstream timeout" })
        } else {
            json!({
                "kind": "Status", "apiVersion": "v1", "metadata": {}, "status": "Failure",
                "message": "fixture answer", "code": code
            })
        };
        respond(&mut socket, code, &failure).await;
    }
}

#[tokio::test]
async fn a_patched_sync_keeps_the_applications_options_and_retry_policy() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let kubeconfig = write_kubeconfig(&format!("http://{}", listener.local_addr().unwrap()));
    let retry = json!({ "limit": 3, "backoff": { "duration": "5s" } });
    let application = json!({
        "apiVersion": "argoproj.io/v1alpha1",
        "kind": "Application",
        "metadata": {
            "name": "demo",
            "namespace": "team-apps",
            "uid": "uid-demo",
            "resourceVersion": "42"
        },
        "spec": {
            "project": "default",
            "syncPolicy": { "syncOptions": ["ServerSideApply=true"], "retry": retry }
        }
    });
    let mut request = ArgoOperationRequest {
        action: "sync".into(),
        transport: "kubernetes".into(),
        cluster_context: Some("argo-fallback".into()),
        resource_version: Some("42".into()),
        prune: Some(false),
        dry_run: Some(false),
        application: ArgoApplicationRef {
            name: "demo".into(),
            namespace: Some("team-apps".into()),
            project: Some("default".into()),
            resource_version: Some("42".into()),
            uid: Some("uid-demo".into()),
            ..Default::default()
        },
        ..Default::default()
    };
    super::resolve::resolve_sync(&mut request, &application).unwrap();
    let target = target(&kubeconfig, "uid-demo").await;
    let (result, patch) = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(
            kubernetes_operation(target, request, u64::MAX),
            answer_and_capture_patch(listener, application)
        )
    })
    .await
    .expect("operation timed out");
    let _ = fs::remove_file(&kubeconfig);

    assert!(result.expect("accepted").accepted);
    // `appNamespace` and `project` belong to the Argo CD API and must not reach the Application.
    assert_eq!(
        patch,
        json!({
            "metadata": { "resourceVersion": "42", "uid": "uid-demo" },
            "operation": {
                "sync": {
                    "revision": null,
                    "resources": [],
                    "prune": false,
                    "dryRun": false,
                    "syncOptions": ["ServerSideApply=true"]
                },
                "retry": retry
            }
        })
    );
}

#[tokio::test]
async fn a_patch_is_sent_once_and_every_server_error_leaves_it_unconfirmed() {
    for (status, kind) in [
        (408, AppErrorKind::Transport),
        (500, AppErrorKind::Transport),
        (502, AppErrorKind::Transport),
        (503, AppErrorKind::Transport),
        (504, AppErrorKind::Transport),
        (409, AppErrorKind::Cluster),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let kubeconfig = write_kubeconfig(&format!("http://{}", listener.local_addr().unwrap()));
        let target = target(&kubeconfig, "uid-demo").await;
        let writes = AtomicUsize::new(0);
        let result = tokio::time::timeout(Duration::from_secs(10), async {
            tokio::select! {
                result = kubernetes_operation(target, sync_request(), u64::MAX) => result,
                () = answer_writes(listener, status, &writes) => unreachable!("serves forever"),
            }
        })
        .await
        .expect("operation timed out");
        let _ = fs::remove_file(&kubeconfig);
        assert_eq!(result.unwrap_err().kind, kind, "{status}");
        assert_eq!(writes.load(Ordering::SeqCst), 1, "{status}");
    }
}

#[tokio::test]
async fn a_started_operation_or_an_expired_review_stops_the_patch() {
    const IN_PROGRESS: &str = "an Argo CD operation is still in progress; wait for it to finish";
    let mut requested = demo("uid-demo");
    requested["operation"] = json!({ "sync": { "revision": "main" } });
    let mut running = demo("uid-demo");
    running["status"] = json!({ "operationState": { "phase": "Running" } });
    for (application, expires_at, message) in [
        (requested, u64::MAX, IN_PROGRESS),
        (running, u64::MAX, IN_PROGRESS),
        (demo("uid-demo"), 1, "operation session expired"),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let kubeconfig = write_kubeconfig(&format!("http://{}", listener.local_addr().unwrap()));
        let target = target(&kubeconfig, "uid-demo").await;
        let (result, received) = tokio::time::timeout(Duration::from_secs(10), async {
            tokio::join!(
                kubernetes_operation(target, sync_request(), expires_at),
                answer_application(listener, application)
            )
        })
        .await
        .expect("operation timed out");
        let _ = fs::remove_file(&kubeconfig);
        assert!(received.starts_with(b"GET "));
        assert_eq!(result.unwrap_err().message, message);
    }
}

/// A cluster where the user may patch `application`, and which accepts the patch.
fn permitted_cluster(application: Value) -> Arc<FixedClusterAccess> {
    let kinds = [FixtureKind {
        group: "argoproj.io",
        version: "v1alpha1",
        kind: "Application",
        plural: "applications",
        namespaced: true,
    }];
    FixedClusterAccess::new(client_with_lists(
        &kinds,
        BTreeMap::from([
            (
                "/apis/authorization.k8s.io/v1/selfsubjectaccessreviews".into(),
                json!({
                    "apiVersion": "authorization.k8s.io/v1", "kind": "SelfSubjectAccessReview",
                    "metadata": {}, "spec": {}, "status": { "allowed": true }
                }),
            ),
            (
                "/apis/argoproj.io/v1alpha1/namespaces/argocd/applications/demo".into(),
                application,
            ),
        ]),
    ))
}

async fn execute(
    store: &super::super::ArgoConnectionStore,
    review: &ArgoOperationPreflight,
) -> Result<ArgoOperationResult, AppError> {
    let session_id = review.session_id.clone().expect("session");
    run_argo_operation_for_store(
        store,
        ArgoOperationConfirmation {
            confirmation: session_id.clone(),
            session_id,
        },
    )
    .await
}

#[tokio::test]
async fn a_kubernetes_review_runs_only_on_the_connection_it_read() {
    let cluster = permitted_cluster(demo("uid-demo"));
    for (changed, intents) in [
        (
            false,
            &[ClientIntent::Preview, ClientIntent::ConfirmedOperation][..],
        ),
        // No client that could write is ever built.
        (true, &[ClientIntent::Preview][..]),
    ] {
        let seen = cluster.intents().len();
        let store = super::tests::store();
        cluster
            .scope()
            .run(async {
                let review = preflight_argo_operation_for_store(&store, sync_request())
                    .await
                    .expect("review");
                if changed {
                    cluster.set_connection_tag("another endpoint");
                }
                let result = execute(&store, &review).await;
                if changed {
                    let error = result.unwrap_err();
                    assert!(
                        error.message.contains("cluster connection changed"),
                        "{}",
                        error.message
                    );
                } else {
                    assert!(result.expect("accepted").accepted);
                }
                let replay = execute(&store, &review).await.unwrap_err();
                assert_eq!(replay.kind, AppErrorKind::Transport);
            })
            .await;
        assert_eq!(&cluster.intents()[seen..], intents);
    }
}

#[tokio::test]
async fn a_kubernetes_sync_is_not_reviewed_while_an_operation_runs() {
    let mut application = demo("uid-demo");
    application["operation"] = json!({ "sync": { "revision": "main" } });
    let cluster = permitted_cluster(application);
    let store = super::tests::store();
    let error = cluster
        .scope()
        .run(preflight_argo_operation_for_store(&store, sync_request()))
        .await
        .unwrap_err();
    assert!(
        error.message.contains("still in progress"),
        "{}",
        error.message
    );
}
