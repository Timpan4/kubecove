//! When a dropped watch reconnects. Failure modes, written before the code:
//! 1. A watch that worked for a while waits before it resumes, hiding changes.
//! 2. A server that closes or refuses every watch is called in a tight loop.
//! 3. An expired version waits before the watch starts over from "0".
//! 4. A server that expires every version is called in a tight loop.
use super::*;
use crate::{
    commands::{FixedClusterAccess, streams::StreamRegistry},
    test_support::stream_channel,
};
use http::{Request, Response};
use kube::client::Body;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

/// One watch reply: how long the connection lasts, its status and its last line.
type Reply = (Duration, u16, Value);

fn bookmark(lasts: u64) -> Reply {
    let object =
        json!({ "apiVersion": "v1", "kind": "Pod", "metadata": { "resourceVersion": "55" } });
    (
        Duration::from_secs(lasts),
        200,
        json!({ "type": "BOOKMARK", "object": object }),
    )
}

fn failure(code: u16) -> Reply {
    let status = json!({
        "kind": "Status", "apiVersion": "v1", "status": "Failure", "message": "failed", "code": code
    });
    (Duration::ZERO, code, status)
}

/// Answers each watch with the next reply and stops after the last one.
/// Returns the second at which each request arrived.
async fn request_seconds(events: bool, replies: Vec<Reply>) -> Vec<u64> {
    let begun = Instant::now();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&requests);
    let expected = replies.len();
    let replies = Arc::new(replies);
    let service = tower::service_fn(move |_: Request<Body>| {
        let mut requests = recorded.lock().unwrap();
        requests.push(begun.elapsed().as_secs());
        let reply = replies.get(requests.len() - 1).cloned();
        async move {
            let Some((lasts, code, line)) = reply else {
                return std::future::pending().await;
            };
            tokio::time::sleep(lasts).await;
            Ok::<_, std::convert::Infallible>(
                Response::builder()
                    .status(code)
                    .body(Body::from(format!("{line}\n").into_bytes()))
                    .unwrap(),
            )
        }
    });
    let access = FixedClusterAccess::new(Client::new(service, "default")).access();
    let registry = StreamRegistry::default();
    let channel = stream_channel(|_| Ok(()));
    let run = if events {
        let broadcaster = registry
            .subscribe_event("test", "source", "dev", "Pod", "app", None, channel)
            .expect("first subscriber starts the watch")
            .broadcaster();
        tokio::spawn(run_event_watch(
            access,
            "dev".into(),
            "Pod".into(),
            "app".into(),
            None,
            broadcaster,
        ))
    } else {
        let start: ResourceWatchStart = serde_json::from_value(
            json!({ "resourceKind": { "kind": "Pod" }, "resourceVersion": "50" }),
        )
        .unwrap();
        let broadcaster = registry
            .subscribe_resource("test", "source", "dev", &start, channel)
            .expect("first subscriber starts the watch")
            .broadcaster();
        tokio::spawn(run_resource_watch(
            access,
            "dev".into(),
            start,
            broadcaster,
            ClusterLiveStore::default(),
        ))
    };
    tokio::time::sleep(Duration::from_secs(100)).await;
    run.abort();
    let seconds = requests.lock().unwrap().clone();
    assert_eq!(seconds.len(), expected + 1);
    seconds
}

#[tokio::test(start_paused = true)]
async fn a_watch_that_worked_resumes_at_once() {
    for events in [false, true] {
        let seconds = request_seconds(events, vec![bookmark(5), bookmark(30)]).await;
        assert_eq!(seconds, [0, 5, 35], "events: {events}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_failing_server_is_tried_every_two_seconds() {
    for events in [false, true] {
        for reply in [bookmark(0), failure(503)] {
            let seconds = request_seconds(events, vec![reply.clone(); 3]).await;
            assert_eq!(seconds, [0, 2, 4, 6], "events: {events}, {reply:?}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn an_expired_version_starts_over_at_once_and_only_once() {
    let seconds = request_seconds(false, vec![failure(410); 3]).await;
    assert_eq!(seconds, [0, 0, 2, 4]);
}
