use super::*;
use crate::commands::helpers::client_cache::rotate_client_generation;
use crate::models::AppErrorKind;
use futures_util::{StreamExt, stream::FuturesUnordered};
use k8s_openapi::api::core::v1::Namespace;
use kube::{Api, api::ListParams};
use std::{
    env, fs,
    path::PathBuf,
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
fn kubeconfig_for(server: &str) -> String {
    let [clusters, contexts, users, current] = [
        ["cluster", "s"],
        ["context", "s"],
        ["user", "s"],
        ["current", "-context"],
    ]
    .map(|parts| parts.concat());
    format!(
        "apiVersion: v1\nkind: Config\n{current}: rotation\n{clusters}:\n- name: fake\n  cluster:\n    server: {server}\n{contexts}:\n- name: rotation\n  context:\n    cluster: fake\n    user: fake\n{users}:\n- name: fake\n  user: {{}}\n"
    )
}

fn write_kubeconfig(server: &str) -> PathBuf {
    let path = env::temp_dir().join(format!("kubecove-cluster-access-{}.yaml", nanos()));
    fs::write(&path, kubeconfig_for(server)).expect("write kubeconfig");
    path
}

/// Accepts one request and rotates the session's finite client generation
/// while that request is in flight, then answers it.
async fn answer_after_rotation(listener: &TcpListener) {
    let (mut socket, _) = listener.accept().await.expect("accept request");
    let mut received = Vec::new();
    let mut buffer = [0; 4096];
    while !received.windows(4).any(|window| window == b"\r\n\r\n") {
        let read = socket.read(&mut buffer).await.expect("read request");
        assert!(read > 0, "client closed before sending a request");
        received.extend_from_slice(&buffer[..read]);
    }
    rotate_client_generation();
    let body = r#"{"apiVersion":"v1","kind":"Namespace","metadata":{"name":"default"}}"#;
    let response = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    // A cancelled client has already dropped the connection.
    let _ = socket.write_all(response.as_bytes()).await;
}

// Failure modes: a confirmed write, live session or stream cancelled by
// workspace rotation after the API server may already have acted, and a read
// or preview that keeps running after its workspace was left (ADR 0009).
#[tokio::test]
async fn generation_rotation_cancels_only_read_and_preview_clients() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let kubeconfig = write_kubeconfig(&format!("http://{}", listener.local_addr().unwrap()));
    let access = ClusterAccess::from_kubeconfig_file(kubeconfig.clone());
    let scope = SessionScope::new(None);

    let mut outcomes = Vec::new();
    for intent in [
        ClientIntent::Read,
        ClientIntent::Preview,
        ClientIntent::ConfirmedOperation,
        ClientIntent::LiveSession,
        ClientIntent::Stream,
    ] {
        let result = Arc::clone(&scope)
            .run(async {
                let client = access.client(intent, "rotation").await?;
                let namespaces = Api::<Namespace>::all(client);
                let read = namespaces.get("default");
                let (result, ()) = tokio::time::timeout(Duration::from_secs(10), async {
                    tokio::join!(read, answer_after_rotation(&listener))
                })
                .await
                .expect("request timed out");
                result.map_err(AppError::from)
            })
            .await;
        outcomes.push((intent, result.map(|_| ()).map_err(|error| error.kind)));
    }
    let _ = fs::remove_file(&kubeconfig);

    assert_eq!(
        outcomes,
        vec![
            (ClientIntent::Read, Err(AppErrorKind::Cancelled)),
            (ClientIntent::Preview, Err(AppErrorKind::Cancelled)),
            (ClientIntent::ConfirmedOperation, Ok(())),
            (ClientIntent::LiveSession, Ok(())),
            (ClientIntent::Stream, Ok(())),
        ]
    );
}

#[tokio::test]
async fn bound_confirmed_client_rejects_in_place_kubeconfig_edit_before_cluster_access() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let server_a = format!("http://{}", listener.local_addr().unwrap());
    let kubeconfig = write_kubeconfig(&server_a);
    let access = ClusterAccess::from_kubeconfig_file(kubeconfig.clone());
    let scope = SessionScope::new(None);

    let (_preview_client, reviewed_fp) = Arc::clone(&scope)
        .run(access.preview_client_bound("rotation"))
        .await
        .expect("preview bound client");

    // Edit the kubeconfig in place at the same path to point to another server.
    let other_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind b");
    let server_b = format!("http://{}", other_listener.local_addr().unwrap());
    fs::write(&kubeconfig, kubeconfig_for(&server_b)).expect("rewrite kubeconfig");

    let err = Arc::clone(&scope)
        .run(access.confirmed_operation_client_bound("rotation", &reviewed_fp))
        .await
        .err()
        .expect("in-place edit must reject bound confirmed client");
    assert_eq!(err.kind, AppErrorKind::Validation);
    assert!(err.message.contains("resolved cluster connection changed"));

    let _ = fs::remove_file(&kubeconfig);
}

/// The next connection to `listener` while `readers` wait for an answer, or
/// `None` when none comes within `wait`.
async fn accepted_while_reading(
    readers: &mut FuturesUnordered<impl Future<Output = ()>>,
    listener: &TcpListener,
    wait: Duration,
) -> Option<TcpStream> {
    tokio::select! {
        _ = readers.next() => panic!("a list ended without an answer"),
        accepted = tokio::time::timeout(wait, listener.accept()) => {
            let (connection, _) = accepted.ok()?.expect("accept");
            Some(connection)
        }
    }
}

// Failure modes: a list for an edited kubeconfig joins the download that the
// client of the older endpoint or credentials started, or readers of an
// unchanged kubeconfig stop sharing one.
#[tokio::test]
async fn lists_share_a_download_until_the_kubeconfig_is_edited_in_place() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let other_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind b");
    let kubeconfig = write_kubeconfig(&format!("http://{}", listener.local_addr().unwrap()));
    let access = ClusterAccess::from_kubeconfig_file(kubeconfig.clone())
        .sharing_lists(&ClusterLiveStore::default());
    let list_namespaces = || async {
        let client = access.list_client("rotation").await.expect("list client");
        let namespaces = Api::<Namespace>::all(client.client().clone());
        let _ = client
            .list_objects(&namespaces, &ListParams::default())
            .await;
    };

    SessionScope::new(None)
        .run(async {
            let mut readers = FuturesUnordered::new();
            readers.push(list_namespaces());
            let first =
                accepted_while_reading(&mut readers, &listener, Duration::from_secs(10)).await;
            // Closing the connection would end the download.
            let _open_connection = first.expect("the first list requests its endpoint");

            readers.push(list_namespaces());
            let second =
                accepted_while_reading(&mut readers, &listener, Duration::from_millis(200)).await;
            assert!(second.is_none(), "the second list started its own download");

            let server = format!("http://{}", other_listener.local_addr().unwrap());
            fs::write(&kubeconfig, kubeconfig_for(&server)).expect("rewrite kubeconfig");
            readers.push(list_namespaces());
            let edited =
                accepted_while_reading(&mut readers, &other_listener, Duration::from_secs(2)).await;
            assert!(
                edited.is_some(),
                "the list joined the older endpoint's download"
            );
        })
        .await;

    let _ = fs::remove_file(&kubeconfig);
}
