//! When a refusal still explains missing Pods, and what its text may show.
use super::*;

/// A `StatefulSet` that wants three Pods and has one, refused at 10:00.
fn short_stateful_set(refusal: &str) -> Cluster {
    cluster([
        (
            "/apis/apps/v1/namespaces/shop/statefulsets/web",
            json!({"metadata": {"name": "web", "uid": "web"}, "spec": {"replicas": 3, "selector": {"matchLabels": {"app": "web"}}, "template": {}}, "status": {"replicas": 1}}),
        ),
        (
            "/api/v1/namespaces/shop/events",
            list(json!([event(
                "refused",
                "web",
                "FailedCreate",
                refusal,
                Value::Null
            )])),
        ),
        ("/api/v1/namespaces/shop/pods", list(json!([]))),
        (
            "/apis/autoscaling/v2/namespaces/shop/horizontalpodautoscalers",
            list(json!([])),
        ),
    ])
}

#[tokio::test]
async fn a_refusal_ends_when_the_controller_creates_a_later_pod() {
    let read = |responses| async { run(responses, "StatefulSet", "web", None).await.0.unwrap() };
    let owned = |uid: &str, created: &str| {
        list(
            json!([{"metadata": {"name": "web-1", "creationTimestamp": created, "ownerReferences": owner("StatefulSet", "apps/v1", "web", uid)}}]),
        )
    };
    let pods = "/api/v1/namespaces/shop/pods";

    // An earlier Pod, or a later one of another controller, does not end it.
    for (uid, created) in [
        ("web", "2026-12-01T09:59:59Z"),
        ("web", "2026-12-01T10:00:00Z"),
        ("previous", "2026-12-01T11:00:00Z"),
    ] {
        let mut current = short_stateful_set("refused");
        current.insert(pods, owned(uid, created));
        let creation = read(current).await.creation.unwrap();
        assert_eq!((creation.desired, creation.observed), (3, 1));
    }

    let mut by_pod = short_stateful_set("refused");
    by_pod.insert(pods, owned("web", "2026-12-01T10:00:01Z"));
    assert!(read(by_pod).await.creation.is_none());

    // The created Pod is gone already, but its Event remains.
    let mut by_event = short_stateful_set("refused");
    let events = by_event.get_mut("/api/v1/namespaces/shop/events").unwrap();
    let mut created = event("created", "web", "SuccessfulCreate", "", Value::Null);
    created["eventTime"] = json!("2026-12-01T10:05:00.000000Z");
    events["items"].as_array_mut().unwrap().push(created);
    assert!(read(by_event).await.creation.is_none());

    // Without the Pods nothing shows that the refusal ended, and the gap says so.
    let mut denied = short_stateful_set("refused");
    denied.remove(pods);
    let diagnosis = read(denied).await;
    assert!(diagnosis.creation.is_some());
    assert_eq!(diagnosis.gaps[0].reason, DeliveryGapReason::Denied);
}

#[tokio::test]
async fn credentials_in_event_and_condition_messages_are_redacted() {
    const LEAK: &str = "admission webhook failed: Post \"https://user:fake-pass@hook.example/check?token=fake-token\": refused, token=fake-token";
    let by_event = run(short_stateful_set(LEAK), "StatefulSet", "web", None).await;
    let by_event = by_event.0.unwrap();
    assert!(
        by_event.creation.as_ref().unwrap().events[0]
            .message
            .contains("[REDACTED]")
    );

    let mut set = short_replica_set(0);
    set["status"]["conditions"][0]["message"] = json!(LEAK);
    let autoscaler = json!({"metadata": {"name": "api"}, "spec": {"maxReplicas": 5, "scaleTargetRef": {"apiVersion": "apps/v1", "kind": "ReplicaSet", "name": "api-rs"}},
        "status": {"desiredReplicas": 0, "conditions": [{"type": "ScalingActive", "status": "False", "message": LEAK}]}});
    set["metadata"]["ownerReferences"] = json!([]);
    let responses = cluster([
        ("/apis/apps/v1/namespaces/shop/replicasets/api-rs", set),
        ("/api/v1/namespaces/shop/events", list(json!([]))),
        (
            "/apis/autoscaling/v2/namespaces/shop/horizontalpodautoscalers",
            list(json!([autoscaler])),
        ),
    ]);
    let by_condition = run(responses, "ReplicaSet", "api-rs", None)
        .await
        .0
        .unwrap();
    assert!(by_condition.creation.as_ref().unwrap().condition.is_some());
    assert_eq!(by_condition.autoscalers.as_ref().unwrap().len(), 1);

    let mut pod = pending_pod();
    pod["status"]["conditions"][0]["message"] =
        json!(format!("0/1 nodes are available: 1 plugin said {LEAK}"));
    let mut pending = pending_cluster();
    pending.insert("/api/v1/namespaces/shop/pods/api-1", pod);
    let scheduling = run(pending, "Pod", "api-1", None).await.0.unwrap();

    for diagnosis in [by_event, by_condition, scheduling] {
        let shown = serde_json::to_string(&diagnosis).unwrap();
        assert!(!shown.contains("fake-"), "{shown}");
    }
}
