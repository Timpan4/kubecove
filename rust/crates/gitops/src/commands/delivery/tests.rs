//! Live reads and the combined verdict, against a fixture API server.
mod partial;
mod paused;
mod stateful_set;

use super::*;
use crate::models::{
    DeliveryBlockerKind, DeliveryDestination, DeliveryPodRevision, DeliveryRevision,
    DeliveryRevisionRole, DeliveryRollout, DeliveryState,
};
use kubecove_kube::commands::discovery_fixture;
use serde_json::{Value, json};
use std::collections::BTreeMap;

const POD: &str = "/api/v1/namespaces/prod/pods/api-1";
const PODS: &str = "/api/v1/namespaces/prod/pods";
const SET: &str = "/apis/apps/v1/namespaces/prod/replicasets/api-a";
const SETS: &str = "/apis/apps/v1/namespaces/prod/replicasets";
const DEPLOYMENT: &str = "/apis/apps/v1/namespaces/prod/deployments/api";

fn owner(api_version: &str, kind: &str, name: &str, uid: &str) -> Value {
    json!([{ "apiVersion": api_version, "kind": kind, "name": name, "uid": uid, "controller": true }])
}

fn pod(name: &str, set_uid: &str, image: &str, waiting: Option<&str>) -> Value {
    let ready = waiting.is_none();
    let state = waiting.map_or(
        json!({ "running": {} }),
        |reason| json!({ "waiting": { "reason": reason } }),
    );
    json!({
        "apiVersion": "v1", "kind": "Pod",
        "metadata": {
            "name": name, "namespace": "prod", "uid": format!("{name}-uid"),
            "ownerReferences": owner("apps/v1", "ReplicaSet", "api-a", set_uid),
        },
        "spec": { "containers": [{ "name": "app", "image": image }] },
        "status": {
            "phase": "Running",
            "conditions": [{ "type": "Ready", "status": if ready { "True" } else { "False" } }],
            "containerStatuses": [
                { "name": "app", "image": image, "ready": ready, "state": state },
            ],
        },
    })
}

/// A `ReplicaSet` of Deployment `api`, with the revision number its controller gave it.
fn replica_set(name: &str, uid: &str, revision: &str) -> Value {
    json!({
        "apiVersion": "apps/v1", "kind": "ReplicaSet",
        "metadata": {
            "name": name, "namespace": "prod", "uid": uid,
            "annotations": { "deployment.kubernetes.io/revision": revision },
            "ownerReferences": owner("apps/v1", "Deployment", "api", "deploy-uid"),
        },
    })
}

/// A Deployment `api` that runs `shop/api:a` in one healthy Pod.
fn cluster() -> BTreeMap<String, Value> {
    let set = json!({
        "apiVersion": "apps/v1", "kind": "ReplicaSet",
        "metadata": {
            "name": "api-a", "namespace": "prod", "uid": "set-uid",
            "ownerReferences": owner("apps/v1", "Deployment", "api", "deploy-uid"),
        },
        "spec": { "replicas": 1, "selector": { "matchLabels": { "app": "api" } } },
        "status": { "readyReplicas": 1 },
    });
    let healthy = pod("api-1", "set-uid", "shop/api:a", None);
    // Same labels, other owner: it must not count as this Deployment's Pod.
    let foreign = pod("other-1", "other-uid", "shop/other:z", None);
    BTreeMap::from([
        (POD.into(), healthy.clone()),
        (
            PODS.into(),
            json!({ "apiVersion": "v1", "kind": "PodList", "metadata": {}, "items": [healthy, foreign] }),
        ),
        (SET.into(), set.clone()),
        (
            SETS.into(),
            json!({ "apiVersion": "apps/v1", "kind": "ReplicaSetList", "metadata": {}, "items": [set] }),
        ),
        (
            DEPLOYMENT.into(),
            json!({
                "apiVersion": "apps/v1", "kind": "Deployment",
                "metadata": { "name": "api", "namespace": "prod", "uid": "deploy-uid", "generation": 2 },
                "spec": {
                    "replicas": 1,
                    "selector": { "matchLabels": { "app": "api" } },
                    "template": { "spec": { "containers": [{ "name": "app", "image": "shop/api:a" }] } },
                },
                "status": {
                    "observedGeneration": 2, "replicas": 1, "updatedReplicas": 1,
                    "readyReplicas": 1, "availableReplicas": 1,
                },
            }),
        ),
    ])
}

fn denied() -> Value {
    json!({
        "kind": "Status", "apiVersion": "v1", "metadata": {}, "status": "Failure",
        "message": "forbidden", "reason": "Forbidden", "code": 403,
    })
}

async fn trace_pod(cluster: BTreeMap<String, Value>, uid: Option<&str>) -> DeliveryTrace {
    let client = discovery_fixture::client_with_lists(&[], cluster);
    trace(
        &client,
        "prod-cluster",
        &DeliveryTraceTarget {
            role: DeliveryTargetRole::Workload,
            api_version: None,
            kind: "Pod".into(),
            namespace: Some("prod".into()),
            name: "api-1".into(),
            uid: uid.map(str::to_string),
        },
    )
    .await
    .expect("trace")
}

#[tokio::test]
async fn follows_a_pod_to_its_deployment_and_counts_only_its_own_pods() {
    let trace = trace_pod(cluster(), Some("api-1-uid")).await;

    assert_eq!(trace.identity, DeliveryIdentity::Verified);
    let chain: Vec<_> = trace
        .owner_chain
        .iter()
        .map(|owner| (owner.kind.as_str(), owner.uid.as_deref()))
        .collect();
    assert_eq!(
        chain,
        [
            ("ReplicaSet", Some("set-uid")),
            ("Deployment", Some("deploy-uid"))
        ]
    );
    let [workload] = trace.workloads.as_slice() else {
        panic!("one workload, got {:?}", trace.workloads);
    };
    assert_eq!(workload.rollout, DeliveryRollout::Complete);
    let pods: Vec<_> = workload
        .pods
        .iter()
        .map(|pod| pod.object.name.as_str())
        .collect();
    assert_eq!(pods, ["api-1"]);
    // Healthy and unclaimed: nothing shows that any revision was delivered.
    assert_eq!(trace.state, DeliveryState::Unverified);
    assert_eq!(
        trace.summary,
        "Deployment api runs shop/api:a. No Argo CD or Flux claim was found on it."
    );
}

#[tokio::test]
async fn a_replaced_pod_is_not_traced_as_the_one_that_was_opened() {
    let trace = trace_pod(cluster(), Some("old-uid")).await;
    assert_eq!(trace.identity, DeliveryIdentity::Replaced);
    assert_eq!(trace.state, DeliveryState::Unverified);
    assert!(trace.workloads.is_empty() && trace.claims.is_empty());
    assert_eq!(trace.gaps.len(), 1);
}

#[tokio::test]
async fn a_recreated_owner_is_a_gap_and_carries_no_claims() {
    let mut cluster = cluster();
    let deployment = cluster.get_mut(DEPLOYMENT).expect("deployment");
    deployment["metadata"]["uid"] = json!("recreated-uid");
    deployment["metadata"]["labels"] = json!({ "argocd.argoproj.io/application": "shop" });
    let trace = trace_pod(cluster, None).await;
    assert_eq!(trace.claims, []);
    assert_eq!(trace.gaps[0].reason, DeliveryGapReason::Missing);
    assert_eq!(trace.workloads[0].object.kind, "ReplicaSet");
}

#[tokio::test]
async fn denied_pods_leave_the_running_image_unverified() {
    let mut cluster = cluster();
    cluster.insert(PODS.into(), denied());
    let trace = trace_pod(cluster, None).await;
    assert_eq!(trace.gaps[0].reason, DeliveryGapReason::Denied);
    assert!(trace.workloads[0].pods_truncated);
    assert!(
        trace
            .summary
            .starts_with("What Deployment api runs is unverified."),
        "{}",
        trace.summary
    );
}

#[tokio::test]
async fn competing_claims_stay_visible_and_undecided() {
    let mut cluster = cluster();
    cluster.get_mut(DEPLOYMENT).expect("deployment")["metadata"]["labels"] = json!({
        "argocd.argoproj.io/application": "shop",
        "kustomize.toolkit.fluxcd.io/name": "apps",
        "kustomize.toolkit.fluxcd.io/namespace": "flux-system",
    });
    let trace = trace_pod(cluster, None).await;
    assert!(trace.claims_conflict);
    let names: Vec<_> = trace
        .claims
        .iter()
        .map(|claim| claim.name.as_str())
        .collect();
    assert_eq!(names, ["shop", "apps"]);
    assert_eq!(trace.state, DeliveryState::Unverified);
    let conflict = "Application shop and Kustomization apps claim this workload, so its delivery is unverified.";
    assert!(trace.summary.ends_with(conflict), "{}", trace.summary);
}

fn reference(kind: &str, name: &str) -> DeliveryObjectRef {
    DeliveryObjectRef {
        cluster: "prod-cluster".into(),
        api_version: None,
        kind: kind.into(),
        namespace: Some("prod".into()),
        name: name.into(),
        uid: Some(format!("{name}-uid")),
    }
}

fn controller(state: DeliveryState, applied: &str, available: &str) -> DeliveryController {
    let object = reference("Kustomization", "apps");
    let fact = evidence(DeliveryBasis::ControllerReport, &object, "status");
    let revision = |role, value: &str| DeliveryRevision {
        role,
        value: value.into(),
        source_index: None,
        evidence: fact.clone(),
    };
    DeliveryController {
        provider: DeliveryProvider::Flux,
        state,
        statuses: Vec::new(),
        destination: DeliveryDestination {
            state: DeliveryDestinationState::SameCluster,
            label: "in-cluster".into(),
            namespace: None,
            evidence: fact.clone(),
        },
        sources: Vec::new(),
        revisions: vec![
            revision(DeliveryRevisionRole::Applied, applied),
            revision(DeliveryRevisionRole::Available, available),
        ],
        blockers: Vec::new(),
        managed_by: Vec::new(),
        managed_workloads: Vec::new(),
        gaps: Vec::new(),
        lineage: None,
        object,
    }
}

const A: &str = "main@sha1:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const B: &str = "main@sha1:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

#[tokio::test]
async fn healthy_pods_never_make_a_held_change_delivered() {
    let mut trace = trace_pod(cluster(), None).await;
    trace.controllers = vec![controller(DeliveryState::Blocked, A, B)];
    verdict::conclude(&mut trace);
    assert_eq!(trace.workloads[0].rollout, DeliveryRollout::Complete);
    assert_eq!(trace.state, DeliveryState::Blocked);
    assert_eq!(
        trace.summary,
        "Deployment api runs shop/api:a. Kustomization apps last applied main@sha1:aaaaaaa. main@sha1:bbbbbbb is available."
    );
}

#[tokio::test]
async fn a_later_commit_that_changes_nothing_is_not_shown_as_waiting() {
    let mut trace = trace_pod(cluster(), None).await;
    trace.controllers = vec![DeliveryController {
        provider: DeliveryProvider::Argo,
        ..controller(DeliveryState::Delivered, A, B)
    }];
    verdict::conclude(&mut trace);
    assert_eq!(trace.state, DeliveryState::Delivered);
    assert_eq!(
        trace.summary,
        "Deployment api runs shop/api:a. Kustomization apps last applied main@sha1:aaaaaaa. It found nothing to sync at main@sha1:bbbbbbb."
    );
}

#[tokio::test]
async fn a_revision_of_an_earlier_source_is_named_as_such() {
    let mut trace = trace_pod(cluster(), None).await;
    let mut read = controller(DeliveryState::Delivered, "1.0.0", "1.0.0");
    read.provider = DeliveryProvider::Argo;
    // Only the available revision is of a source in the spec.
    read.revisions[1].source_index = Some(0);
    trace.controllers = vec![read];
    let mut summary = |applied: &str, available: &str| {
        trace.controllers[0].revisions[0].value = applied.into();
        trace.controllers[0].revisions[1].value = available.into();
        verdict::conclude(&mut trace);
        trace.summary.clone()
    };
    assert!(summary("1.0.0", "1.0.0").ends_with(
        "last applied 1.0.0 from an earlier source. It found nothing to sync at 1.0.0."
    ));
    assert!(summary(A, A).ends_with(
        "last applied main@sha1:aaaaaaa from an earlier source. It found nothing to sync at main@sha1:aaaaaaa."
    ));
}

#[tokio::test]
async fn an_applied_change_that_cannot_pull_its_image_is_a_failed_rollout() {
    let mut cluster = cluster();
    let deployment = cluster.get_mut(DEPLOYMENT).expect("deployment");
    deployment["spec"]["template"]["spec"]["containers"][0]["image"] = json!("shop/api:b");
    deployment["status"]["replicas"] = json!(2);
    cluster.get_mut(PODS).expect("pods")["items"]
        .as_array_mut()
        .expect("items")
        .push(pod(
            "api-2",
            "set-uid",
            "shop/api:b",
            Some("ImagePullBackOff"),
        ));
    let mut trace = trace_pod(cluster, None).await;
    trace.controllers = vec![controller(DeliveryState::Delivered, B, B)];
    verdict::conclude(&mut trace);

    assert_eq!(trace.state, DeliveryState::Failed);
    let blocker = &trace.controllers[0].blockers[0];
    assert_eq!(blocker.kind, DeliveryBlockerKind::Rollout);
    assert_eq!(blocker.inspect.name, "api-2");
    // Only the old Pod is ready, so only its image runs.
    assert!(trace.summary.starts_with("Deployment api runs shop/api:a."));
}

// Failure mode: the evidence names a field where the init container is not reported.
#[tokio::test]
async fn an_init_container_that_stops_a_pod_is_named_where_it_reports() {
    let mut cluster = cluster();
    cluster.get_mut(DEPLOYMENT).expect("deployment")["status"]["replicas"] = json!(2);
    let mut stopped = pod("api-2", "set-uid", "shop/api:a", Some("PodInitializing"));
    stopped["spec"]["initContainers"] = json!([{"name": "migrate", "image": "shop/migrate:a"}]);
    stopped["status"]["initContainerStatuses"] = json!([{
        "name": "migrate", "ready": false, "state": {"waiting": {"reason": "ImagePullBackOff"}}
    }]);
    cluster.get_mut(PODS).expect("pods")["items"]
        .as_array_mut()
        .expect("items")
        .push(stopped);
    let mut trace = trace_pod(cluster, None).await;
    trace.controllers = vec![controller(DeliveryState::Delivered, B, B)];
    verdict::conclude(&mut trace);

    assert_eq!(
        trace.controllers[0].blockers[0].evidence[0].field,
        "status.initContainerStatuses[migrate].state"
    );
}

#[tokio::test]
async fn a_remote_destination_keeps_the_controller_report_without_a_verdict() {
    let mut trace = trace_pod(cluster(), None).await;
    let mut remote = controller(DeliveryState::Delivered, B, B);
    remote.destination.state = DeliveryDestinationState::Unverified;
    trace.controllers = vec![remote];
    verdict::conclude(&mut trace);
    assert_eq!(trace.state, DeliveryState::Unverified);
}

fn claim(confirmation: DeliveryClaimConfirmation) -> DeliveryClaim {
    DeliveryClaim {
        provider: DeliveryProvider::Flux,
        kind: "Kustomization".into(),
        name: "apps".into(),
        namespace: Some("flux-system".into()),
        evidence: evidence(
            DeliveryBasis::Declared,
            &reference("Deployment", "api"),
            "metadata.labels",
        ),
        confirmation,
    }
}

#[tokio::test]
async fn a_controller_that_does_not_list_the_workload_says_nothing_about_it() {
    let mut trace = trace_pod(cluster(), None).await;
    let mut conclude = |state, confirmation, destination| {
        let mut read = controller(state, B, B);
        read.destination.state = destination;
        trace.controllers = vec![read];
        trace.claims = vec![claim(confirmation)];
        trace.state = DeliveryState::Unverified;
        verdict::conclude(&mut trace);
        assert_eq!(trace.claims[0].confirmation, confirmation);
        (trace.state, trace.summary.clone())
    };
    let here = DeliveryDestinationState::SameCluster;
    let confirmed = DeliveryClaimConfirmation::Confirmed;
    assert_eq!(
        conclude(DeliveryState::Delivered, confirmed, here).0,
        DeliveryState::Delivered
    );
    assert_eq!(
        conclude(
            DeliveryState::Delivered,
            DeliveryClaimConfirmation::Unknown,
            here
        )
        .0,
        DeliveryState::Unverified
    );
    for reported in [
        DeliveryState::Delivered,
        DeliveryState::Failed,
        DeliveryState::Blocked,
    ] {
        let (state, summary) = conclude(reported, DeliveryClaimConfirmation::NotReported, here);
        assert_eq!(state, DeliveryState::Unverified);
        assert!(summary.contains("does not list it"), "{summary}");

        let (state, summary) = conclude(reported, confirmed, DeliveryDestinationState::Unverified);
        assert_eq!(state, DeliveryState::Unverified);
        assert!(
            summary.contains("not verified as this cluster"),
            "{summary}"
        );
    }
}

#[tokio::test]
async fn an_old_pod_that_crashes_does_not_fail_the_new_rollout() {
    // Only configuration changed, so both revisions run the same image.
    let rolling = |new_reason| {
        let mut cluster = cluster();
        let deployment = cluster.get_mut(DEPLOYMENT).expect("deployment");
        deployment["metadata"]["annotations"] = json!({ "deployment.kubernetes.io/revision": "2" });
        deployment["status"]["replicas"] = json!(2);
        cluster.get_mut(SETS).expect("sets")["items"] = json!([
            replica_set("api-a", "set-uid", "1"),
            replica_set("api-b", "new-uid", "2"),
        ]);
        cluster.get_mut(PODS).expect("pods")["items"] = json!([
            pod("api-1", "set-uid", "shop/api:a", Some("CrashLoopBackOff")),
            pod("api-2", "new-uid", "shop/api:a", Some(new_reason)),
        ]);
        cluster
    };
    let trace = trace_pod(rolling("ContainerCreating"), None).await;
    let workload = &trace.workloads[0];
    assert_eq!(workload.rollout, DeliveryRollout::Progressing);
    let pods: Vec<_> = workload
        .pods
        .iter()
        .map(|pod| (pod.object.name.as_str(), pod.revision))
        .collect();
    assert_eq!(
        pods,
        [
            ("api-1", Some(DeliveryPodRevision::Previous)),
            ("api-2", Some(DeliveryPodRevision::Current)),
        ]
    );

    let mut trace = trace_pod(rolling("CrashLoopBackOff"), None).await;
    // A failed rollout stays visible when the controller's own report is incomplete.
    trace.controllers = vec![controller(DeliveryState::Unverified, B, B)];
    verdict::conclude(&mut trace);
    assert_eq!(trace.state, DeliveryState::Failed);
    assert_eq!(trace.controllers[0].blockers[0].inspect.name, "api-2");

    // Without revision numbers nothing says which template fails.
    let mut unnumbered = rolling("CrashLoopBackOff");
    unnumbered.get_mut(DEPLOYMENT).expect("deployment")["metadata"]["annotations"] = json!({});
    let trace = trace_pod(unnumbered, None).await;
    assert_eq!(trace.workloads[0].rollout, DeliveryRollout::Unknown);
}

#[tokio::test]
async fn an_unobserved_template_has_no_current_pods_yet() {
    let mut cluster = cluster();
    cluster.get_mut(DEPLOYMENT).expect("deployment")["status"]["observedGeneration"] = json!(1);
    cluster.get_mut(PODS).expect("pods")["items"] = json!([pod(
        "api-1",
        "set-uid",
        "shop/api:a",
        Some("CrashLoopBackOff")
    )]);
    let trace = trace_pod(cluster, None).await;
    assert_eq!(trace.workloads[0].pods[0].revision, None);
    assert_eq!(trace.workloads[0].rollout, DeliveryRollout::Progressing);
}

#[tokio::test]
async fn stateful_and_daemon_pods_are_matched_by_their_revision_label() {
    for (kind, plural, label, annotations, status) in [
        (
            "StatefulSet",
            "statefulsets",
            "controller-revision-hash",
            json!({}),
            json!({ "updateRevision": "2" }),
        ),
        (
            "DaemonSet",
            "daemonsets",
            "pod-template-generation",
            json!({ "deprecated.daemonset.template.generation": "2" }),
            json!({}),
        ),
    ] {
        let mut cluster = cluster();
        let pods = ["1", "2"].map(|revision| {
            let name = format!("api-{revision}");
            let mut pod = pod(&name, "api-uid", "shop/api:a", Some("CrashLoopBackOff"));
            pod["metadata"]["ownerReferences"] = owner("apps/v1", kind, "api", "api-uid");
            pod["metadata"]["labels"] = json!({ label: revision });
            pod
        });
        cluster.insert(POD.into(), pods[0].clone());
        cluster.get_mut(PODS).expect("pods")["items"] = json!(pods);
        cluster.insert(
            format!("/apis/apps/v1/namespaces/prod/{plural}/api"),
            json!({
                "apiVersion": "apps/v1", "kind": kind,
                "metadata": {
                    "name": "api", "namespace": "prod", "uid": "api-uid",
                    "annotations": annotations,
                },
                "spec": { "selector": { "matchLabels": { "app": "api" } } },
                "status": status,
            }),
        );
        let trace = trace_pod(cluster, None).await;
        let revisions: Vec<_> = trace.workloads[0]
            .pods
            .iter()
            .map(|pod| pod.revision)
            .collect();
        assert_eq!(
            revisions,
            [
                Some(DeliveryPodRevision::Previous),
                Some(DeliveryPodRevision::Current)
            ],
            "{kind}"
        );
    }
}

/// `api` as the top workload of kind `kind`, with the healthy Pod `api-1` unless `waiting`.
fn standalone(kind: &str, object: &Value, waiting: Option<&str>) -> BTreeMap<String, Value> {
    let mut cluster = cluster();
    let mut pod = pod("api-1", "api-uid", "shop/api:a", waiting);
    pod["metadata"]["ownerReferences"] = owner("apps/v1", kind, "api", "api-uid");
    cluster.insert(POD.into(), pod.clone());
    cluster.get_mut(PODS).expect("pods")["items"] = json!([pod]);
    let mut full = json!({
        "apiVersion": "apps/v1", "kind": kind,
        "metadata": { "name": "api", "namespace": "prod", "uid": "api-uid" },
        "spec": { "selector": { "matchLabels": { "app": "api" } } },
    });
    for (section, fields) in object.as_object().expect("object") {
        for (key, value) in fields.as_object().expect("fields") {
            full[section][key] = value.clone();
        }
    }
    let plural = format!("{}s", kind.to_lowercase());
    cluster.insert(format!("/apis/apps/v1/namespaces/prod/{plural}/api"), full);
    cluster
}

#[tokio::test]
async fn the_pods_of_an_edited_replica_set_say_nothing_about_its_template() {
    let rollout = owner("argoproj.io/v1alpha1", "Rollout", "api", "rollout-uid");
    let custom = owner("example.org/v1", "PodSet", "api", "custom-uid");
    for (generation, waiting, owners, expected) in [
        (
            1,
            Some("ImagePullBackOff"),
            json!([]),
            DeliveryRollout::Failed,
        ),
        (
            2,
            Some("ImagePullBackOff"),
            json!([]),
            DeliveryRollout::Unknown,
        ),
        (1, None, json!([]), DeliveryRollout::Complete),
        (2, None, json!([]), DeliveryRollout::Unknown),
        // A Rollout makes a new one for each template. Another controller may edit this one.
        (2, None, rollout, DeliveryRollout::Complete),
        (2, None, custom, DeliveryRollout::Unknown),
    ] {
        let set = json!({
            "metadata": { "generation": generation, "ownerReferences": owners },
            "spec": { "replicas": 1 },
            "status": {
                "observedGeneration": generation,
                "readyReplicas": i32::from(waiting.is_none()),
            },
        });
        let trace = trace_pod(standalone("ReplicaSet", &set, waiting), None).await;
        assert_eq!(
            trace.workloads[0].rollout, expected,
            "{generation} {waiting:?}"
        );
    }
}

#[tokio::test]
async fn the_running_image_is_the_one_the_kubelet_reports() {
    let summary = async |image: Option<&str>| {
        let mut cluster = cluster();
        let pod = &mut cluster.get_mut(PODS).expect("pods")["items"][0];
        // The Pod spec was edited in place and the container was not restarted yet.
        pod["spec"]["containers"][0]["image"] = json!("shop/api:b");
        pod["status"]["containerStatuses"][0]["image"] = json!(image);
        trace_pod(cluster, None).await.summary
    };
    let running = summary(Some("shop/api:a")).await;
    assert!(
        running.starts_with("Deployment api runs shop/api:a."),
        "{running}"
    );
    let unreported = summary(None).await;
    assert!(
        unreported.starts_with("What Deployment api runs is unverified."),
        "{unreported}"
    );
}

#[tokio::test]
async fn a_failing_init_container_is_named_by_its_own_status() {
    let mut cluster = cluster();
    cluster.get_mut(DEPLOYMENT).expect("deployment")["status"]["availableReplicas"] = json!(0);
    let pod = &mut cluster.get_mut(PODS).expect("pods")["items"][0];
    pod["spec"]["initContainers"] = json!([{ "name": "migrate", "image": "shop/migrate:b" }]);
    pod["status"]["initContainerStatuses"] = json!([{
        "name": "migrate", "ready": false,
        "state": { "waiting": { "reason": "ImagePullBackOff" } },
    }]);
    let mut trace = trace_pod(cluster, None).await;
    trace.controllers = vec![controller(DeliveryState::Delivered, B, B)];
    verdict::conclude(&mut trace);
    assert_eq!(trace.state, DeliveryState::Failed);
    assert_eq!(
        trace.controllers[0].blockers[0].evidence[0].field,
        "status.initContainerStatuses[migrate].state"
    );
}

#[tokio::test]
async fn revisions_that_share_their_first_digits_stay_apart() {
    let mut trace = trace_pod(cluster(), None).await;
    let applied = format!("main@sha1:aaaaaaaa{}", "0".repeat(32));
    let available = format!("main@sha1:aaaaaaab{}", "0".repeat(32));
    trace.controllers = vec![controller(DeliveryState::Blocked, &applied, &available)];
    verdict::conclude(&mut trace);
    assert!(
        trace
            .summary
            .ends_with("last applied main@sha1:aaaaaaaa. main@sha1:aaaaaaab is available."),
        "{}",
        trace.summary
    );
}

#[test]
fn a_target_of_another_api_group_is_refused() {
    let accepts = |role, kind: &str, api_version: Option<&str>| {
        validate_target(
            "prod",
            &DeliveryTraceTarget {
                role,
                api_version: api_version.map(str::to_string),
                kind: kind.into(),
                namespace: Some("argocd".into()),
                name: "shop".into(),
                uid: None,
            },
        )
        .is_ok()
    };
    let controller = DeliveryTargetRole::Controller;
    for (kind, version) in [
        ("Application", "argoproj.io/v1alpha1"),
        ("Kustomization", "kustomize.toolkit.fluxcd.io/v1"),
        ("HelmRelease", "helm.toolkit.fluxcd.io/v2beta2"),
    ] {
        assert!(accepts(controller, kind, Some(version)), "{version}");
    }
    for version in [
        None,
        Some("app.k8s.io/v1beta1"),
        Some("argoproj.io/"),
        Some("argoproj.io"),
        Some("argoproj.io.example/v1alpha1"),
    ] {
        assert!(!accepts(controller, "Application", version), "{version:?}");
    }
    let workload = DeliveryTargetRole::Workload;
    assert!(accepts(workload, "Deployment", None));
    assert!(accepts(workload, "Deployment", Some("apps/v1")));
    assert!(accepts(workload, "Pod", Some("v1")));
    assert!(!accepts(workload, "Deployment", Some("example.org/v1")));
}

#[tokio::test]
async fn an_owner_that_was_not_read_leaves_its_claims_unknown() {
    let mut rollout = cluster();
    rollout.get_mut(SET).expect("set")["metadata"]["ownerReferences"] =
        owner("argoproj.io/v1alpha1", "Rollout", "api", "rollout-uid");
    let mut unreadable = cluster();
    unreadable.insert(DEPLOYMENT.into(), denied());
    for (cluster, name) in [(rollout, "Rollout api"), (unreadable, "Deployment api")] {
        let trace = trace_pod(cluster, None).await;
        assert!(
            trace.summary.ends_with(&format!(
                "{name} controls it and could not be traced, so whether Argo CD or Flux manages it is unknown."
            )),
            "{}",
            trace.summary
        );
    }
}

#[tokio::test]
async fn the_owner_walk_stops_at_a_loop_and_at_its_limit() {
    let mut looped = cluster();
    looped.get_mut(DEPLOYMENT).expect("deployment")["metadata"]["ownerReferences"] =
        owner("apps/v1", "ReplicaSet", "api-a", "set-uid");
    let trace = trace_pod(looped, None).await;
    assert_eq!(trace.owner_chain.len(), 3);
    assert_eq!(trace.gaps[0].reason, DeliveryGapReason::Truncated);

    let mut deep = cluster();
    for index in 0..20 {
        let name = if index == 0 {
            "api-a".to_string()
        } else {
            format!("set-{index}")
        };
        let uid = if index == 0 {
            "set-uid".to_string()
        } else {
            format!("uid-{index}")
        };
        let mut set = replica_set(&name, &uid, "1");
        set["metadata"]["ownerReferences"] = owner(
            "apps/v1",
            "ReplicaSet",
            &format!("set-{}", index + 1),
            &format!("uid-{}", index + 1),
        );
        deep.insert(
            format!("/apis/apps/v1/namespaces/prod/replicasets/{name}"),
            set,
        );
    }
    let trace = trace_pod(deep, None).await;
    assert_eq!(trace.owner_chain.len(), 6);
    let gap = &trace.gaps[0];
    assert_eq!(gap.reason, DeliveryGapReason::Truncated);
    assert_eq!(
        gap.object.as_ref().map(|object| object.name.as_str()),
        Some("set-5")
    );
}
