use super::*;
use crate::models::DebugContainerPhase;

#[tokio::test]
async fn the_state_lists_choices_and_the_default_container() {
    let cluster = Cluster::new();
    cluster.edit(|pod| {
        pod["metadata"]["annotations"] =
            json!({ "kubectl.kubernetes.io/default-container": "proxy" });
        pod["spec"]["initContainers"] = json!([
            { "name": "setup", "image": "setup:1" },
            { "name": "sidecar", "image": "sidecar:1", "restartPolicy": "Always" },
        ]);
    });
    let state = cluster.state().await.expect("state");
    assert!(state.available);
    let targets: Vec<_> = state
        .target_containers
        .iter()
        .map(|container| (container.name.as_str(), container.running))
        .collect();
    assert_eq!(
        targets,
        [("app", true), ("proxy", false), ("sidecar", false)]
    );
    assert_eq!(state.default_target_container.as_deref(), Some("proxy"));
    cluster.server(|server| server.denied.push("patch ephemeralcontainers"));
    assert!(!cluster.state().await.expect("state").available);
}

#[tokio::test]
async fn a_status_follows_the_kubelet_and_never_claims_a_start() {
    let cluster = Cluster::new();
    let missing = cluster.status("debug").await.expect("status");
    assert_eq!(missing.pod, DebugPodPresence::Current);
    assert_eq!(missing.container, None);

    cluster.edit(|pod| {
        pod["spec"]["ephemeralContainers"] =
            json!([{ "name": "debug", "image": "tools:1", "stdin": true, "tty": true }]);
    });
    let cases = [
        (Value::Null, DebugContainerPhase::Pending, false, false),
        (
            json!({ "waiting": { "reason": "ContainerCreating" } }),
            DebugContainerPhase::Waiting,
            false,
            false,
        ),
        (
            json!({ "waiting": { "reason": "ImagePullBackOff", "message": "Back-off" } }),
            DebugContainerPhase::Waiting,
            true,
            false,
        ),
        (
            json!({ "running": { "startedAt": "2026-12-24T10:00:00Z" } }),
            DebugContainerPhase::Running,
            false,
            true,
        ),
        (
            json!({ "terminated": { "exitCode": 137, "reason": "Error", "message": "output" } }),
            DebugContainerPhase::Terminated,
            false,
            false,
        ),
    ];
    for (reported, phase, failing, attachable) in cases {
        cluster.edit(|pod| {
            pod["status"]["ephemeralContainerStatuses"] = if reported.is_null() {
                json!([])
            } else {
                json!([{ "name": "debug", "image": "tools:1", "imageID": "", "ready": false, "restartCount": 0, "state": reported }])
            };
        });
        let seen = cluster.status("debug").await.expect("status");
        let container = seen.container.expect("container");
        assert_eq!(container.phase, phase);
        assert_eq!(
            (container.failing, container.attachable),
            (failing, attachable)
        );
        assert_ne!(container.message.as_deref(), Some("output"));
    }

    // Without a terminal there is nothing to attach to.
    cluster.edit(|pod| {
        pod["spec"]["ephemeralContainers"][0]["tty"] = json!(false);
        pod["status"]["ephemeralContainerStatuses"][0]["state"] = json!({ "running": {} });
    });
    let seen = cluster.status("debug").await.expect("status");
    assert!(!seen.container.expect("container").attachable);
}

#[tokio::test]
async fn a_status_never_reads_the_container_of_another_pod() {
    let cluster = Cluster::new();
    cluster.edit(|pod| {
        pod["metadata"]["uid"] = json!("uid-2");
        pod["spec"]["ephemeralContainers"] = json!([{ "name": "debug", "image": "tools:1" }]);
    });
    let seen = cluster.status("debug").await.expect("status");
    assert_eq!(seen.pod, DebugPodPresence::Replaced);
    assert_eq!(seen.container, None);
    cluster.server(|server| server.pod = None);
    let seen = cluster.status("debug").await.expect("status");
    assert_eq!(seen.pod, DebugPodPresence::Gone);
}
