//! A Deployment whose template changed while it was paused. Its controller counts no updated
//! Pods, creates no `ReplicaSet` and leaves the revision annotation on the previous one.
use super::*;

fn paused(new_image: &str, waiting: Option<&str>) -> BTreeMap<String, Value> {
    let template = |image: &str, labels: Value| json!({ "metadata": { "labels": labels }, "spec": { "containers": [{ "name": "app", "image": image }] } });
    let mut cluster = cluster();
    let deployment = cluster.get_mut(DEPLOYMENT).expect("deployment");
    deployment["metadata"]["annotations"] = json!({ "deployment.kubernetes.io/revision": "1" });
    deployment["spec"]["paused"] = json!(true);
    deployment["spec"]["template"] = template(new_image, json!({ "app": "api" }));
    let mut set = replica_set("api-a", "set-uid", "1");
    set["spec"]["template"] = template(
        "shop/api:a",
        json!({ "app": "api", "pod-template-hash": "a" }),
    );
    cluster.get_mut(SETS).expect("sets")["items"] = json!([set]);
    cluster.get_mut(PODS).expect("pods")["items"] =
        json!([pod("api-1", "set-uid", "shop/api:a", waiting)]);
    cluster
}

fn status(cluster: &mut BTreeMap<String, Value>, replicas: i32, status: Value) {
    let deployment = cluster.get_mut(DEPLOYMENT).expect("deployment");
    deployment["spec"]["replicas"] = json!(replicas);
    deployment["status"] = status;
}

#[tokio::test]
async fn pods_from_before_a_paused_change_do_not_run_the_new_template() {
    let serving = json!({ "observedGeneration": 2, "replicas": 1, "readyReplicas": 1, "availableReplicas": 1 });
    let mut changed = paused("shop/api:b", None);
    status(&mut changed, 1, serving.clone());
    let workload = &trace_pod(changed, None).await.workloads[0];
    assert_eq!(
        workload.pods[0].revision,
        Some(DeliveryPodRevision::Previous)
    );
    assert_eq!(workload.rollout, DeliveryRollout::Progressing);

    // Neither a crash nor an earlier verdict is about a template that never ran.
    let mut crashing = paused("shop/api:b", Some("CrashLoopBackOff"));
    let mut timed_out = serving;
    timed_out["conditions"] = json!([{
        "type": "Progressing", "status": "False", "reason": "ProgressDeadlineExceeded",
    }]);
    status(&mut crashing, 1, timed_out);
    let trace = trace_pod(crashing, None).await;
    assert_eq!(trace.workloads[0].rollout, DeliveryRollout::Progressing);
}

#[tokio::test]
async fn a_paused_deployment_without_replicas_is_complete_only_with_its_replica_set() {
    for (image, expected) in [
        ("shop/api:a", DeliveryRollout::Complete),
        ("shop/api:b", DeliveryRollout::Progressing),
    ] {
        let mut cluster = paused(image, None);
        status(&mut cluster, 0, json!({ "observedGeneration": 2 }));
        let trace = trace_pod(cluster, None).await;
        assert_eq!(trace.workloads[0].rollout, expected, "{image}");
    }
}
