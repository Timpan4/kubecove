//! Both commands against a fixture API server: what the workload really does decides the verdict.
use super::*;
use kubecove_kube::commands::discovery_fixture::{FixtureKind, client_with_lists};
use std::collections::BTreeMap;

const KUSTOMIZATION: &str =
    "/apis/kustomize.toolkit.fluxcd.io/v1/namespaces/flux-system/kustomizations/shop";
const APPLICATION: &str = "/apis/argoproj.io/v1alpha1/namespaces/argocd/applications/shop";
const DEPLOYMENT: &str = "/apis/apps/v1/namespaces/prod/deployments/api";
const SETS: &str = "/apis/apps/v1/namespaces/prod/replicasets";
const PODS: &str = "/api/v1/namespaces/prod/pods";
const POD: &str = "/api/v1/namespaces/prod/pods/api-a";

const KINDS: &[FixtureKind] = &[
    FixtureKind {
        group: "kustomize.toolkit.fluxcd.io",
        version: "v1",
        kind: "Kustomization",
        plural: "kustomizations",
        namespaced: true,
    },
    FixtureKind {
        group: "argoproj.io",
        version: "v1alpha1",
        kind: "Application",
        plural: "applications",
        namespaced: true,
    },
];

type Answers = BTreeMap<String, Value>;

fn owned_by(kind: &str, name: &str, uid: &str) -> Value {
    json!([{ "apiVersion": "apps/v1", "kind": kind, "name": name, "uid": uid, "controller": true }])
}

fn pod(version: &str, waiting: Option<&str>) -> Value {
    let ready = waiting.is_none();
    let state = waiting.map_or(
        json!({ "running": {} }),
        |reason| json!({ "waiting": { "reason": reason } }),
    );
    let (name, image) = (format!("api-{version}"), format!("shop/api:{version}"));
    json!({
        "apiVersion": "v1", "kind": "Pod",
        "metadata": {
            "name": name, "namespace": "prod", "uid": format!("{name}-uid"),
            "ownerReferences": owned_by("ReplicaSet", &format!("set-{version}"), &format!("set-{version}-uid")),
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

/// Deployment `api` of `version` with one Pod, which waits for the reason in `waiting`. The
/// Kustomization `shop` handled `T1` and applied `B`.
fn cluster(version: &str, generation: i64, waiting: Option<&str>) -> Answers {
    let ready = i64::from(waiting.is_none());
    let pod = pod(version, waiting);
    BTreeMap::from([
        (
            KUSTOMIZATION.into(),
            json!({
                "apiVersion": "kustomize.toolkit.fluxcd.io/v1", "kind": "Kustomization",
                "metadata": {
                    "name": "shop", "namespace": "flux-system", "uid": "controller-uid",
                    "generation": 2, "resourceVersion": "10",
                    "annotations": { "reconcile.fluxcd.io/requestedAt": T1 },
                },
                "spec": {},
                "status": {
                    "observedGeneration": 2,
                    "lastHandledReconcileAt": T1,
                    "lastAppliedRevision": format!("main@sha1:{B}"),
                    "inventory": { "entries": [{ "id": "prod_api_apps_Deployment", "v": "v1" }] },
                    "conditions": [
                        { "type": "Ready", "status": "True", "observedGeneration": 2 },
                    ],
                },
            }),
        ),
        (
            DEPLOYMENT.into(),
            json!({
                "apiVersion": "apps/v1", "kind": "Deployment",
                "metadata": {
                    "name": "api", "namespace": "prod", "uid": "deploy-uid", "generation": generation,
                },
                "spec": {
                    "replicas": 1,
                    "selector": { "matchLabels": { "app": "api" } },
                    "template": { "spec": { "containers": [
                        { "name": "app", "image": format!("shop/api:{version}") },
                    ] } },
                },
                "status": {
                    "observedGeneration": generation, "replicas": 1, "updatedReplicas": 1,
                    "readyReplicas": ready, "availableReplicas": ready,
                },
            }),
        ),
        (
            SETS.into(),
            json!({
                "apiVersion": "apps/v1", "kind": "ReplicaSetList", "metadata": {}, "items": [{
                    "apiVersion": "apps/v1", "kind": "ReplicaSet",
                    "metadata": {
                        "name": format!("set-{version}"), "namespace": "prod",
                        "uid": format!("set-{version}-uid"),
                        "ownerReferences": owned_by("Deployment", "api", "deploy-uid"),
                    },
                }],
            }),
        ),
        (
            PODS.into(),
            json!({ "apiVersion": "v1", "kind": "PodList", "metadata": {}, "items": [pod] }),
        ),
    ])
}

fn denied() -> Value {
    json!({
        "kind": "Status", "apiVersion": "v1", "metadata": {}, "status": "Failure",
        "message": "forbidden", "reason": "Forbidden", "code": 403,
    })
}

/// The Deployment while its Pod of version `a` crashed.
fn crashed() -> RecoveryWorkloadMark {
    RecoveryWorkloadMark {
        object: deployment(),
        generation: Some(1),
        template_images: vec!["shop/api:a".into()],
        pod_uids: vec!["api-a-uid".into()],
        rollout: Some(DeliveryRollout::Failed),
    }
}

fn reconcile() -> RecoveryRequest {
    let mut request = request(RecoveryAction::FluxReconcile, "Kustomization");
    request.snapshot.workloads = vec![crashed()];
    request.workload = Some(deployment());
    request
}

async fn read(answers: Answers, request: &RecoveryRequest) -> RecoveryReport {
    let client = client_with_lists(KINDS, answers);
    report(&client, CLUSTER, request).await.expect("report")
}

#[tokio::test]
async fn a_new_template_with_ready_pods_is_recovered() {
    let mut request = reconcile();
    let named = read(cluster("b", 2, None), &request).await;
    assert_eq!(named.verdict, RecoveryVerdict::Recovered, "{named:?}");
    assert_eq!(
        named.summary,
        "Deployment prod/api rolled out, and its Pod is ready."
    );
    assert_eq!(named.stages.len(), 5);
    assert_eq!(named.gaps, []);
    // Without a named workload, the inventory says what counts.
    request.workload = None;
    let every = read(cluster("b", 2, None), &request).await;
    assert_eq!(every.verdict, RecoveryVerdict::Recovered);
}

#[tokio::test]
async fn an_applied_revision_whose_pods_crash_is_not_recovered() {
    let report = read(cluster("b", 2, Some("CrashLoopBackOff")), &reconcile()).await;
    assert_eq!(report.stages[3].state, Stage::Confirmed);
    assert_eq!(report.verdict, RecoveryVerdict::NotRecovered);
    assert_eq!(
        report.summary,
        "Deployment prod/api did not recover: container app in Pod api-b reports CrashLoopBackOff."
    );
}

#[tokio::test]
async fn a_workload_that_already_ran_is_not_called_recovered() {
    let mut request = reconcile();
    request.snapshot.workloads[0].rollout = Some(DeliveryRollout::Complete);
    let report = read(cluster("a", 1, None), &request).await;
    assert_eq!(report.verdict, RecoveryVerdict::Completed);
    assert_eq!(report.stages[4].state, Stage::NotApplicable);
    assert!(
        report.summary.ends_with(
            " Deployment prod/api was already running before, has 1 ready Pod now, and this operation did not change it."
        ),
        "{}",
        report.summary
    );
    // An autoscaler raises only the generation, and an eviction replaces only the Pod.
    let mut evicted = cluster("a", 1, None);
    evicted.get_mut(PODS).expect("pods")["items"][0]["metadata"]["uid"] = json!("api-a-new-uid");
    for answers in [cluster("a", 2, None), evicted] {
        let report = read(answers, &request).await;
        assert_eq!(report.verdict, RecoveryVerdict::Completed, "{report:?}");
        assert!(
            report
                .summary
                .ends_with("nothing shows that this operation gave it a new template."),
            "{}",
            report.summary
        );
    }
    // A new template is a result, also when the workload ran before.
    let report = read(cluster("b", 2, None), &request).await;
    assert_eq!(report.verdict, RecoveryVerdict::Recovered, "{report:?}");
}

#[tokio::test]
async fn a_deleted_pod_on_a_lost_node_does_not_hold_back_a_recovery() {
    let mut answers = cluster("b", 2, None);
    let mut stuck = pod("b", None);
    stuck["metadata"]["name"] = json!("api-b-lost");
    stuck["metadata"]["uid"] = json!("api-b-lost-uid");
    stuck["metadata"]["deletionTimestamp"] = json!(T1);
    stuck["status"]["conditions"][0]["status"] = json!("False");
    let pods = answers.get_mut(PODS).expect("pods")["items"]
        .as_array_mut()
        .expect("items");
    pods.push(stuck);
    let report = read(answers, &reconcile()).await;
    assert_eq!(report.verdict, RecoveryVerdict::Recovered, "{report:?}");
}

#[tokio::test]
async fn healthy_pods_are_no_result_while_the_controller_is_offline() {
    let mut answers = cluster("b", 2, None);
    answers.get_mut(KUSTOMIZATION).expect("controller")["status"]["lastHandledReconcileAt"] =
        json!(T0);
    let report = read(answers, &reconcile()).await;
    assert_eq!(report.verdict, RecoveryVerdict::InProgress);
    assert_eq!(report.stages[4].state, Stage::Waiting);
}

#[tokio::test]
async fn a_replaced_object_is_never_followed() {
    for path in [KUSTOMIZATION, DEPLOYMENT] {
        let mut answers = cluster("b", 2, None);
        answers.get_mut(path).expect("object")["metadata"]["uid"] = json!("new-uid");
        let report = read(answers, &reconcile()).await;
        assert_eq!(report.verdict, RecoveryVerdict::Unknown, "{path}");
        assert_eq!(report.gaps.len(), 1, "{path}");
        assert!(report.workloads.is_empty(), "{path}");
    }
}

#[tokio::test]
async fn denied_or_truncated_workload_reads_are_gaps() {
    let truncated = json!({
        "apiVersion": "v1", "kind": "PodList",
        "metadata": { "continue": "more" }, "items": [pod("b", None)],
    });
    for (path, answer, reason) in [
        (DEPLOYMENT, denied(), DeliveryGapReason::Denied),
        (PODS, denied(), DeliveryGapReason::Denied),
        (PODS, truncated, DeliveryGapReason::Truncated),
    ] {
        let mut answers = cluster("b", 2, None);
        answers.insert(path.into(), answer);
        let report = read(answers, &reconcile()).await;
        assert_eq!(report.verdict, RecoveryVerdict::Unknown, "{path}");
        assert_eq!(report.stages[3].state, Stage::Confirmed, "{path}");
        assert_eq!(report.gaps[0].reason, reason, "{path}");
    }
}

#[tokio::test]
async fn a_remote_destination_is_not_guessed_from_objects_here() {
    let mut answers = cluster("b", 2, None);
    answers.get_mut(KUSTOMIZATION).expect("controller")["spec"]["kubeConfig"] =
        json!({ "secretRef": { "name": "remote" } });
    let report = read(answers, &reconcile()).await;
    assert_eq!(report.verdict, RecoveryVerdict::Unknown);
    assert!(report.workloads.is_empty(), "{:?}", report.workloads);
    assert!(!report.gaps.is_empty(), "{:?}", report.verdict);
}

#[tokio::test]
async fn a_workload_the_controller_does_not_list_proves_nothing() {
    let mut answers = cluster("b", 2, None);
    answers.get_mut(KUSTOMIZATION).expect("controller")["status"]["inventory"]["entries"] =
        json!([]);
    let report = read(answers, &reconcile()).await;
    assert_eq!(report.verdict, RecoveryVerdict::Unknown);
    assert_eq!(report.workloads.len(), 1);
}

fn application(selected: Value) -> Value {
    json!({
        "apiVersion": "argoproj.io/v1alpha1", "kind": "Application",
        "metadata": {
            "name": "shop", "namespace": "argocd", "uid": "controller-uid", "resourceVersion": "20",
        },
        "spec": {
            "source": { "repoURL": "https://git.example/shop.git" },
            "destination": { "server": "https://kubernetes.default.svc", "namespace": "prod" },
        },
        "status": {
            "reconciledAt": "2026-12-23T10:00:30Z",
            "sync": { "status": "Synced", "revision": B },
            "history": [{ "id": 1, "revision": B, "deployStartedAt": T1 }],
            "operationState": {
                "phase": "Succeeded", "startedAt": T1, "finishedAt": "2026-12-23T10:00:20Z",
                "operation": { "sync": { "revision": B, "resources": selected } },
                "syncResult": { "revision": B },
            },
            "resources": [{
                "group": "apps", "version": "v1", "kind": "Deployment",
                "namespace": "prod", "name": "api", "status": "Synced",
            }],
        },
    })
}

#[tokio::test]
async fn a_selective_sync_does_not_take_credit_for_what_it_left_out() {
    let mut request = request(RecoveryAction::ArgoSync, "Application");
    request.snapshot.workloads = vec![RecoveryWorkloadMark {
        rollout: Some(DeliveryRollout::Complete),
        ..crashed()
    }];
    request.workload = Some(deployment());
    let unknown = RecoveryVerdict::Unknown;
    let included = [RecoveryVerdict::Completed, RecoveryVerdict::Recovered];
    for (selected, verdicts) in [
        (json!([]), included),
        (
            json!([{ "group": "apps", "kind": "Deployment", "name": "api" }]),
            included,
        ),
        (
            json!([{ "group": "apps", "kind": "Deployment", "name": "web" }]),
            [unknown; 2],
        ),
    ] {
        // Only the second Deployment has a new template. Someone else can also change it
        // meanwhile, which is no result of a sync that left it out.
        for ((version, generation), verdict) in [("a", 1), ("b", 2)].into_iter().zip(verdicts) {
            let mut answers = cluster(version, generation, None);
            answers.insert(APPLICATION.into(), application(selected.clone()));
            let report = read(answers, &request).await;
            assert_eq!(report.verdict, verdict, "{selected} {version}: {report:?}");
            if verdict == RecoveryVerdict::Unknown {
                assert_eq!(
                    report.summary,
                    "Deployment prod/api has 1 ready Pod, but the sync did not include it."
                );
            }
        }
    }
}

#[tokio::test]
async fn an_identical_sync_after_a_lost_answer_leaves_only_the_workload_state() {
    let mut request = request(RecoveryAction::ArgoSync, "Application");
    request.snapshot.workloads = vec![crashed()];
    request.workload = Some(deployment());
    request.submission_unconfirmed = true;
    request.reviewed_sync = Some(json!({ "revision": B }));
    let mut answers = cluster("b", 2, None);
    answers.insert(APPLICATION.into(), application(json!([])));
    let report = read(answers, &request).await;
    assert_eq!(report.verdict, RecoveryVerdict::Unknown);
    assert_eq!(
        report.summary,
        "An operation with the same settings ran. KubeCove cannot tell whether it is this request."
    );
    assert_eq!(
        report.stages[4].message,
        "Deployment prod/api has 1 ready Pod, but this operation does not show that it delivered it."
    );
}

#[tokio::test]
async fn a_resource_action_is_judged_by_the_change_it_made() {
    let mut request = request(RecoveryAction::ArgoResourceAction, "Application");
    request.snapshot.workloads = vec![crashed()];
    request.workload = Some(deployment());
    for (lost, generation, pod_uid, verdict) in [
        (false, 1, "api-a-uid", RecoveryVerdict::InProgress),
        // An autoscaler changed the replicas, and the Pod recovered on its own.
        (false, 2, "api-a-uid", RecoveryVerdict::Unknown),
        // A restart keeps the images and replaces the Pods.
        (false, 2, "restarted-uid", RecoveryVerdict::Recovered),
        // After a lost answer, someone else can have restarted it.
        (true, 2, "restarted-uid", RecoveryVerdict::Unknown),
    ] {
        request.submission_unconfirmed = lost;
        let mut answers = cluster("a", generation, None);
        answers.insert(APPLICATION.into(), application(json!([])));
        answers.get_mut(PODS).expect("pods")["items"][0]["metadata"]["uid"] = json!(pod_uid);
        let report = read(answers, &request).await;
        assert_eq!(
            report.verdict, verdict,
            "{lost} {generation} {pod_uid}: {report:?}"
        );
    }
}

#[tokio::test]
async fn a_resource_action_that_brings_pods_back_from_zero_is_recovered() {
    let mut request = request(RecoveryAction::ArgoResourceAction, "Application");
    request.snapshot.workloads = vec![at_zero()];
    request.workload = Some(deployment());
    for (manager, subresource, verdict) in [
        ("argocd-server", "", RecoveryVerdict::Recovered),
        // An autoscaler can raise it right after the action.
        ("keda-operator", "scale", RecoveryVerdict::Unknown),
    ] {
        let mut answers = cluster("a", 3, None);
        answers.insert(APPLICATION.into(), application(json!([])));
        set_replicas(&mut answers, manager, subresource);
        let report = read(answers, &request).await;
        assert_eq!(report.verdict, verdict, "{manager}: {report:?}");
    }
}

#[tokio::test]
async fn a_snapshot_follows_a_pod_to_the_workload_that_outlives_it() {
    let mut answers = cluster("a", 1, Some("CrashLoopBackOff"));
    answers.insert(POD.into(), pod("a", Some("CrashLoopBackOff")));
    answers.insert(
        "/apis/apps/v1/namespaces/prod/replicasets/set-a".into(),
        json!({
            "apiVersion": "apps/v1", "kind": "ReplicaSet",
            "metadata": {
                "name": "set-a", "namespace": "prod", "uid": "set-a-uid",
                "ownerReferences": owned_by("Deployment", "api", "deploy-uid"),
            },
        }),
    );
    let opened = DeliveryObjectRef {
        api_version: Some("v1".into()),
        kind: "Pod".into(),
        name: "api-a".into(),
        uid: Some("api-a-uid".into()),
        ..deployment()
    };
    let client = client_with_lists(KINDS, answers);
    let before = snapshot(&client, CLUSTER, &target("Kustomization"), Some(&opened))
        .await
        .expect("snapshot");
    assert_eq!(before.resource_version, "10");
    assert_eq!(before.operation.id.as_deref(), Some(T1));
    assert_eq!(before.applied_revisions, [format!("main@sha1:{B}")]);
    assert_eq!(before.workloads, [crashed()]);

    // The rollout deleted the Pod that was opened.
    let mut request = reconcile();
    request.snapshot = before;
    request.workload = Some(opened);
    let report = read(cluster("b", 2, None), &request).await;
    assert_eq!(report.verdict, RecoveryVerdict::Recovered, "{report:?}");
}

// Zero of zero replicas is a complete rollout, but nothing ran that could have stayed the same.
#[tokio::test]
async fn pods_that_return_after_a_scale_to_zero_are_recovered() {
    let mut answers = cluster("a", 2, None);
    let deployment = answers.get_mut(DEPLOYMENT).expect("deployment");
    deployment["spec"]["replicas"] = json!(0);
    deployment["status"] = json!({ "observedGeneration": 2 });
    answers.get_mut(PODS).expect("pods")["items"] = json!([]);
    let client = client_with_lists(KINDS, answers);
    let mut request = reconcile();
    request.snapshot = snapshot(&client, CLUSTER, &target("Kustomization"), None)
        .await
        .expect("snapshot");
    // The request of this test is `T1`, which its object already handled.
    request.snapshot.operation.id = Some(T0.into());
    let mut answers = cluster("a", 3, None);
    set_replicas(&mut answers, "kustomize-controller", "");
    let report = read(answers, &request).await;
    assert_eq!(report.verdict, RecoveryVerdict::Recovered, "{report:?}");
}

/// The Deployment while it was scaled to zero.
fn at_zero() -> RecoveryWorkloadMark {
    RecoveryWorkloadMark {
        generation: Some(2),
        pod_uids: Vec::new(),
        rollout: None,
        ..crashed()
    }
}

/// Records who last set the replicas of the Deployment, and through which subresource.
fn set_replicas(answers: &mut Answers, manager: &str, subresource: &str) {
    answers.get_mut(DEPLOYMENT).expect("deployment")["metadata"]["managedFields"] = json!([{
        "manager": manager, "operation": "Update", "apiVersion": "apps/v1",
        "subresource": subresource, "fieldsType": "FieldsV1",
        "fieldsV1": { "f:spec": { "f:replicas": {} } },
    }]);
}

#[tokio::test]
async fn pods_that_the_operation_did_not_start_are_not_its_recovery() {
    let mut request = reconcile();
    request.snapshot.workloads = vec![at_zero()];
    let elsewhere = Some("nothing shows that this operation set its replicas");
    for (generation, manager, subresource, reason) in [
        (3, "kustomize-controller", "", None),
        (3, "keda-operator", "scale", elsewhere),
        (3, "kubectl-patch", "", elsewhere),
        (3, "argocd-controller", "", elsewhere),
        (
            2,
            "kustomize-controller",
            "",
            Some("its spec did not change"),
        ),
    ] {
        let mut answers = cluster("a", generation, None);
        set_replicas(&mut answers, manager, subresource);
        let report = read(answers, &request).await;
        let Some(reason) = reason else {
            assert_eq!(report.verdict, RecoveryVerdict::Recovered, "{report:?}");
            continue;
        };
        assert_eq!(report.verdict, RecoveryVerdict::Completed, "{report:?}");
        assert_eq!(
            report.stages[4].message,
            format!(
                "Deployment prod/api was scaled to zero before and has 1 ready Pod now, but {reason}."
            )
        );
    }
}

#[tokio::test]
async fn a_workload_missing_from_the_snapshot_counts_only_when_it_is_new() {
    let mut request = reconcile();
    request.snapshot.workloads.clear();
    for (created, verdict) in [
        (json!("2026-12-23T10:00:01Z"), RecoveryVerdict::Recovered),
        (json!(T1), RecoveryVerdict::Unknown),
        (Value::Null, RecoveryVerdict::Unknown),
    ] {
        let mut answers = cluster("b", 2, None);
        answers.get_mut(DEPLOYMENT).expect("deployment")["metadata"]["creationTimestamp"] =
            created.clone();
        let report = read(answers, &request).await;
        assert_eq!(report.verdict, verdict, "{created}: {report:?}");
        if verdict == RecoveryVerdict::Unknown {
            assert_eq!(
                report.summary,
                "Deployment prod/api was not read before the operation, so nothing shows what it changed."
            );
        }
    }
}

/// Makes the Kustomization list exactly these inventory entries.
fn manage(answers: &mut Answers, ids: &[&str]) {
    let entries: Vec<Value> = ids
        .iter()
        .map(|id| json!({ "id": id, "v": "v1" }))
        .collect();
    answers.get_mut(KUSTOMIZATION).expect("controller")["status"]["inventory"]["entries"] =
        json!(entries);
}

#[tokio::test]
async fn a_finished_pod_does_not_hold_back_its_controller() {
    let mut request = reconcile();
    request.workload = None;
    let mut finished = pod("a", Some("Completed"));
    finished["status"]["phase"] = json!("Succeeded");
    let mut answers = cluster("b", 2, None);
    answers.insert(POD.into(), finished);
    manage(&mut answers, &["prod_api-a__Pod"]);
    let alone = read(answers.clone(), &request).await;
    assert_eq!(alone.verdict, RecoveryVerdict::Completed, "{alone:?}");
    assert_eq!(alone.stages[4].state, Stage::NotApplicable);

    manage(
        &mut answers,
        &["prod_api-a__Pod", "prod_api_apps_Deployment"],
    );
    let both = read(answers, &request).await;
    assert_eq!(both.verdict, RecoveryVerdict::Recovered, "{both:?}");
    assert_eq!(
        both.summary,
        "All 2 workloads of Kustomization flux-system/shop are rolled out, and their Pods are ready or finished."
    );
}

#[tokio::test]
async fn a_staged_template_does_not_hide_that_a_stateful_set_already_ran() {
    let mut running = pod("a", None);
    running["metadata"]["ownerReferences"] = owned_by("StatefulSet", "api", "stateful-uid");
    running["metadata"]["labels"] = json!({ "controller-revision-hash": "1" });
    let mut answers = cluster("a", 1, None);
    answers.get_mut(PODS).expect("pods")["items"] = json!([running]);
    answers.insert(
        "/apis/apps/v1/namespaces/prod/statefulsets/api".into(),
        json!({
            "apiVersion": "apps/v1", "kind": "StatefulSet",
            "metadata": {
                "name": "api", "namespace": "prod", "uid": "stateful-uid", "generation": 1,
            },
            "spec": {
                "replicas": 1,
                "selector": { "matchLabels": { "app": "api" } },
                "updateStrategy": { "rollingUpdate": { "partition": 1 } },
                "template": { "spec": { "containers": [{ "name": "app", "image": "shop/api:a" }] } },
            },
            "status": {
                "observedGeneration": 1, "replicas": 1, "readyReplicas": 1, "updatedReplicas": 0,
                "currentRevision": "1", "updateRevision": "2",
            },
        }),
    );
    manage(&mut answers, &["prod_api_apps_StatefulSet"]);
    let mut request = reconcile();
    request.workload = None;
    request.snapshot.workloads = vec![RecoveryWorkloadMark {
        object: DeliveryObjectRef {
            kind: "StatefulSet".into(),
            uid: Some("stateful-uid".into()),
            ..deployment()
        },
        rollout: Some(DeliveryRollout::Complete),
        ..crashed()
    }];
    let report = read(answers.clone(), &request).await;
    assert_eq!(report.verdict, RecoveryVerdict::Completed, "{report:?}");
    assert_eq!(
        report.stages[4].message,
        "StatefulSet prod/api was already running before, has 1 ready Pod now, and this operation did not change it."
    );
    // Its Pods still have to be ready.
    answers.get_mut(PODS).expect("pods")["items"][0]["status"]["conditions"][0]["status"] =
        json!("False");
    let report = read(answers, &request).await;
    assert_eq!(report.verdict, RecoveryVerdict::InProgress, "{report:?}");
}

#[tokio::test]
async fn a_new_daemon_set_is_waited_for_until_its_nodes_are_counted() {
    let mut answers = cluster("b", 2, None);
    answers.insert(
        "/apis/apps/v1/namespaces/prod/daemonsets/agent".into(),
        json!({
            "apiVersion": "apps/v1", "kind": "DaemonSet",
            "metadata": {
                "name": "agent", "namespace": "prod", "uid": "agent-uid", "generation": 1,
                "creationTimestamp": T1,
            },
            "spec": { "selector": { "matchLabels": { "app": "agent" } } },
            "status": { "desiredNumberScheduled": 0, "currentNumberScheduled": 0 },
        }),
    );
    manage(
        &mut answers,
        &["prod_api_apps_Deployment", "prod_agent_apps_DaemonSet"],
    );
    let mut request = reconcile();
    request.workload = None;
    let report = read(answers, &request).await;
    assert_eq!(report.verdict, RecoveryVerdict::InProgress, "{report:?}");
}

#[tokio::test]
async fn a_snapshot_of_an_application_keeps_the_baseline_of_its_next_operation() {
    let mut answers = cluster("a", 1, None);
    answers.insert(APPLICATION.into(), application(json!([])));
    let client = client_with_lists(KINDS, answers);
    let before = snapshot(&client, CLUSTER, &target("Application"), None)
        .await
        .expect("snapshot");
    assert_eq!(
        before.operation,
        RecoveryOperationMark {
            id: Some(T1.into()),
            phase: Some("Succeeded".into()),
        }
    );
    assert_eq!(
        before.reconciled_at.as_deref(),
        Some("2026-12-23T10:00:30Z")
    );
    assert_eq!(before.applied_revisions, [B]);
    assert_eq!(before.workloads.len(), 1);
}

#[tokio::test]
async fn a_snapshot_of_another_object_is_refused() {
    let client = client_with_lists(KINDS, cluster("a", 1, None));
    let mut replaced = target("Kustomization");
    replaced.uid = "old-uid".into();
    let error = snapshot(&client, CLUSTER, &replaced, None)
        .await
        .expect_err("replaced");
    assert_eq!(error.kind, AppErrorKind::NotFound);
}
