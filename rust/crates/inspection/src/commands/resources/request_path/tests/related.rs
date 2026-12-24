//! Where a finding leads: the exact Pods, the rollout that created them and its time.
use super::*;
use crate::models::PathRelated;

fn owner(kind: &str, name: &str) -> Value {
    json!([{"apiVersion": "apps/v1", "kind": kind, "name": name, "uid": format!("uid-{name}"), "controller": true}])
}

/// A ready Pod that does not declare the named target port.
fn owned_pod(name: &str, created: &str, owners: Value) -> Value {
    let mut pod = pod(name, "web", 8080, true);
    pod["metadata"]["creationTimestamp"] = json!(created);
    pod["metadata"]["ownerReferences"] = owners;
    pod
}

fn replica_set(uid: &str, owners: Value) -> Value {
    json!({"metadata": {"name": "web-7d9", "namespace": "shop", "uid": uid,
        "creationTimestamp": "2026-06-29T09:30:00Z", "ownerReferences": owners,
        "annotations": {"deployment.kubernetes.io/revision": "4"}}})
}

/// A Deployment's Pod, created an hour after its `ReplicaSet`.
fn rolled_out() -> Cluster {
    let pod = owned_pod("a", "2026-06-29T10:30:00Z", owner("ReplicaSet", "web-7d9"));
    healthy().list("pods", vec![pod]).object(
        "replicasets/web-7d9",
        replica_set("uid-web-7d9", owner("Deployment", "web")),
    )
}

async fn related(cluster: Cluster) -> PathRelated {
    let path = cluster.service().await;
    path.related.expect("a finding names a Pod")
}

fn start(related: &PathRelated) -> &str {
    let window = related.window.as_ref().expect("a window");
    assert!(window.start < window.end);
    &window.start
}

#[tokio::test]
async fn a_finding_leads_to_the_change_and_the_time_since_it() {
    let related = related(rolled_out()).await;
    let uids: Vec<_> = related.pods.iter().map(|pod| pod.uid.as_deref()).collect();
    assert_eq!(uids, [Some("uid-a")]);
    let change = related.change.as_ref().unwrap();
    assert_eq!(change.workload.kind, "Deployment");
    assert_eq!(change.workload.uid.as_deref(), Some("uid-web"));
    assert_eq!(change.revision.as_deref(), Some("4"));
    assert_eq!(
        change.created_at.as_deref(),
        Some("2026-06-29T09:30:00.000Z")
    );
    assert_eq!(start(&related), "2026-06-29T09:25:00.000Z");
    assert_eq!(related.gaps, [""; 0]);
}

#[tokio::test]
async fn pods_of_a_truncated_list_are_not_called_all_of_them() {
    let pod = owned_pod("a", "2026-06-29T10:30:00Z", owner("ReplicaSet", "web-7d9"));
    let related = related(rolled_out().truncated_list("pods", vec![pod])).await;
    assert_eq!(
        related.gaps,
        ["Only the first page of matching Pods was read. More exist."]
    );
}

#[tokio::test]
async fn a_selector_mismatch_follows_the_closest_pod() {
    let mut closest = owned_pod("a", "2026-06-29T10:30:00Z", owner("ReplicaSet", "web-7d9"));
    closest["metadata"]["labels"]["tier"] = json!("frontend");
    let cluster = rolled_out()
        .list("pods", vec![])
        .list("all-pods", vec![closest]);
    let related = related(cluster).await;
    assert_eq!(related.pods[0].uid.as_deref(), Some("uid-a"));
    assert_eq!(related.change.unwrap().workload.name, "web");
}

#[tokio::test]
async fn an_unread_or_replaced_replica_set_leaves_the_pods_and_says_so() {
    let replaced = replica_set("uid-later", owner("Deployment", "web"));
    for (cluster, gap) in [
        (
            rolled_out().denied("replicasets/web-7d9"),
            "ReplicaSet web-7d9 could not be read: permission denied. The rollout change is unknown.",
        ),
        (
            rolled_out().object("replicasets/web-7d9", replaced),
            "ReplicaSet web-7d9, which created Pod a, no longer exists. The rollout change is unknown.",
        ),
    ] {
        let related = related(cluster).await;
        assert_eq!(related.change, None);
        assert_eq!(related.pods.len(), 1);
        assert_eq!(start(&related), "2026-06-29T10:30:00.000Z");
        assert_eq!(
            related.gaps,
            [
                gap,
                "The time starts when the oldest of 1 listed Pod was created."
            ]
        );
    }
}

#[tokio::test]
async fn other_owners_lead_to_what_kubecove_can_show() {
    let with = |owners: Value| {
        let pod = owned_pod("a", "2026-06-29T10:30:00Z", owners);
        related(healthy().list("pods", vec![pod]))
    };
    let stateful = with(owner("StatefulSet", "web")).await;
    let change = stateful.change.as_ref().unwrap();
    assert_eq!(change.workload.kind, "StatefulSet");
    assert_eq!((&change.revision, &change.created_at), (&None, &None));
    assert_eq!(start(&stateful), "2026-06-29T10:30:00.000Z");

    let daemon = with(owner("DaemonSet", "web")).await;
    assert_eq!(daemon.change, None);
    assert_eq!(
        daemon.gaps[0],
        "Pod a belongs to DaemonSet web. KubeCove lists no rollout changes for it."
    );
    let bare = with(json!([])).await;
    assert!(bare.gaps[0].starts_with("Pod a has no controller"));
}

#[tokio::test]
async fn the_named_pod_comes_first_and_the_list_is_bounded() {
    let mut pods: Vec<_> = (0..6)
        .map(|index| {
            let mut pod = pod(&format!("p{index}"), "http", 8080, true);
            pod["metadata"]["creationTimestamp"] = json!("2026-06-29T08:00:00Z");
            pod
        })
        .collect();
    pods.push(owned_pod(
        "a",
        "2026-06-29T10:30:00Z",
        owner("ReplicaSet", "web-7d9"),
    ));
    let related = related(rolled_out().list("pods", pods)).await;
    assert_eq!((related.pods.len(), related.omitted), (5, 2));
    assert_eq!(related.pods[0].name, "a");
    assert_eq!(start(&related), "2026-06-29T09:25:00.000Z");
    assert_eq!(
        related.gaps,
        ["The rollout change is the one behind Pod a. Other listed Pods come from another one."]
    );
}

#[tokio::test]
async fn nothing_leads_on_without_a_finding_or_a_pod() {
    assert_eq!(healthy().service().await.related, None);
    assert_eq!(healthy().denied("pods").service().await.related, None);
    let undated = related(healthy().list("pods", vec![pod("a", "web", 8080, true)])).await;
    assert_eq!(undated.window, None);
    assert_eq!(
        undated.gaps.last().unwrap(),
        "No start time is known, so Events and logs open without a range."
    );
}
