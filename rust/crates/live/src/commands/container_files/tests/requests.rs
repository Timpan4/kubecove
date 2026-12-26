//! The scripted container sits above the HTTP client, so it cannot show a request that the client
//! library repeats.
use super::super::{ReviewedContainerTransfer, connect_through, transfer::Stop, upload};
use super::{directory, review};
use crate::commands::{ClusterAccess, SessionScope};
use serde_json::json;
use std::{
    fs,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

/// Answers reads of the Pod, and every exec as a gateway does that gave up on a command that ran.
async fn serve(listener: TcpListener, execs: Arc<AtomicUsize>) {
    let pods = json!({"kind": "PodList", "apiVersion": "v1", "metadata": {}, "items": [{
        "metadata": {"name": "api", "uid": "one"},
        "status": {"containerStatuses": [{
            "name": "app", "containerID": "run-1", "image": "", "imageID": "", "ready": true,
            "restartCount": 0, "state": {"running": {}}
        }]}
    }]})
    .to_string();
    loop {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut head = Vec::new();
        let mut buffer = [0; 4096];
        while !head.windows(4).any(|end| end == b"\r\n\r\n") {
            let size = socket.read(&mut buffer).await.unwrap();
            if size == 0 {
                break;
            }
            head.extend_from_slice(&buffer[..size]);
        }
        let (status, body) = if String::from_utf8_lossy(&head).contains("/pods/api/exec?") {
            execs.fetch_add(1, Ordering::SeqCst);
            ("504 Gateway Timeout", "")
        } else {
            ("200 OK", pods.as_str())
        };
        let answer = format!(
            "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        // A client that stopped waiting is no failure of this server.
        let _ = socket.write_all(answer.as_bytes()).await;
    }
}

#[tokio::test]
async fn the_last_step_is_sent_once_and_a_gateway_timeout_leaves_it_unconfirmed() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = format!("http://{}", listener.local_addr().unwrap());
    let execs = Arc::new(AtomicUsize::new(0));
    let serving = tokio::spawn(serve(listener, Arc::clone(&execs)));

    let local = directory();
    let kubeconfig = local.join("config");
    let config = json!({
        "apiVersion": "v1", "kind": "Config", "current-context": "dev",
        "clusters": [{"name": "dev", "cluster": {"server": server}}],
        "contexts": [{"name": "dev", "context": {"cluster": "dev", "user": "dev"}}],
        "users": [{"name": "dev", "user": {}}]
    });
    fs::write(&kubeconfig, config.to_string()).unwrap();
    let access = ClusterAccess::from_kubeconfig_file(kubeconfig);
    // Another test's rotation would cancel a preview that belongs to no session.
    let (_, fingerprint) = SessionScope::new(None)
        .run(access.preview_client_bound("dev"))
        .await
        .unwrap();
    let reviewed = ReviewedContainerTransfer {
        review: review("/data/a", Some(b"new")),
        kubeconfig_env_var: None,
        source_key: access.source_key().to_owned(),
        fingerprint,
        run: "run-1".into(),
        upload: None,
    };

    let container = connect_through(&access, &reviewed).await.unwrap();
    let target = super::super::review::UploadTarget {
        directory: "/data".into(),
        directory_id: (1, 2),
        mount: None,
        existing: None,
    };
    let ended =
        upload::put_in_place(&container, "/data/a", "/data/.kubecove-1.part", &target).await;
    assert!(matches!(ended, Err(Stop::Unconfirmed(_))), "{ended:?}");
    assert_eq!(execs.load(Ordering::SeqCst), 1);

    serving.abort();
    fs::remove_dir_all(local).unwrap();
}
