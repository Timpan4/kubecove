//! A rollout that waits is not stuck, and one that was never started is not ready. The objects
//! hold what the Deployment controller and the kubelet of Kubernetes 1.34 write.
use super::*;

const IN_THE_PAST: i64 = -3600;

fn at(seconds: i64) -> String {
    let time = chrono::Utc::now() + chrono::Duration::seconds(seconds);
    time.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn progressing(status: &str, reason: &str, updated: i64) -> Value {
    json!({"type":"Progressing","status":status,"reason":reason,
        "lastTransitionTime":at(IN_THE_PAST),"lastUpdateTime":at(updated)})
}

/// A Deployment whose only updated Pod is not available yet.
fn deployment(condition: Value) -> Value {
    let mut deployment = stuck_deployment();
    deployment["spec"]["progressDeadlineSeconds"] = json!(600);
    deployment["status"]["conditions"] = json!([condition]);
    deployment
}

/// A rollout that finished an hour ago and lost its only Pod since.
fn finished(completed: i64) -> Value {
    let mut deployment = deployment(progressing("True", "NewReplicaSetAvailable", completed));
    deployment["spec"]["replicas"] = json!(1);
    deployment["status"]["replicas"] = json!(1);
    deployment["status"]["updatedReplicas"] = json!(1);
    deployment["status"]["readyReplicas"] = json!(0);
    deployment["status"]["availableReplicas"] = json!(0);
    deployment
}

/// A running Pod that is not ready. The kubelet writes both conditions in its first status and
/// moves `Ready` again only when it changes.
fn unready(initialized: i64, started: i64, unready: i64) -> Value {
    pod(
        "api-2-a",
        "rs2",
        json!({"phase":"Running","conditions":[
            {"type":"Initialized","status":"True","lastTransitionTime":at(initialized)},
            {"type":"Ready","status":"False","reason":"ContainersNotReady",
                "lastTransitionTime":at(unready)}],
            "containerStatuses":[{"name":"api","image":IMAGE,"imageID":"","ready":false,
                "started":false,"restartCount":0,"state":{"running":{"startedAt":at(started)}}}]}),
    )
}

async fn read(deployment: Value, pod: Value) -> RolloutDiagnosis {
    stuck()
        .deployment(deployment)
        .pods(vec![pod])
        .deployment_read()
        .await
}

/// A template changed while paused. The controller counts no updated Pods, creates no
/// `ReplicaSet` and leaves the annotation on the previous revision.
fn paused_with_a_new_template() -> (Value, Value) {
    let mut deployment = deployment(progressing("Unknown", "DeploymentPaused", -60));
    deployment["metadata"]["annotations"]["deployment.kubernetes.io/revision"] = json!("1");
    deployment["spec"]["paused"] = json!(true);
    deployment["spec"]["template"] = json!({"metadata":{"labels":{"app":"api"}},
        "spec":{"containers":[{"name":"api","image":"registry.example/api:2"}]}});
    let status = &mut deployment["status"];
    status.as_object_mut().unwrap().remove("updatedReplicas");
    status["readyReplicas"] = json!(3);
    status["availableReplicas"] = json!(3);
    let mut old = set("api-1", "rs1", "dep", "1", 3);
    old["spec"]["template"]["metadata"] =
        json!({"labels":{"app":"api","pod-template-hash":"api-1"}});
    (deployment, old)
}

#[tokio::test]
async fn a_paused_change_is_not_shown_as_the_revision_that_serves() {
    let (deployment, old) = paused_with_a_new_template();
    let paused = |deployment: Value| {
        Cluster::default()
            .deployment(deployment)
            .sets(vec![old.clone()])
            .pods(vec![])
            .deployment_read()
    };
    let result = paused(deployment.clone()).await;
    assert_eq!(result.state, RolloutState::Paused);
    assert_eq!(result.new_revision, None);
    assert_eq!(result.last_available.unwrap().revision, Some(1));
    assert_eq!(result.gaps[0].status, RolloutGapStatus::Missing);
    assert_eq!(
        result.summary,
        "The rollout is paused, and the latest change is not rolled out. 3 of 3 replicas are available."
    );

    // Without replicas, the counts alone look like a finished rollout.
    let mut empty = deployment.clone();
    empty["spec"]["replicas"] = json!(0);
    empty["status"] = json!({"observedGeneration":2,
        "conditions":[progressing("Unknown", "DeploymentPaused", -60)]});
    assert_eq!(paused(empty).await.state, RolloutState::Paused);

    // The controller keeps the verdict on the previous revision.
    let mut timed_out = deployment.clone();
    timed_out["status"]["conditions"] =
        json!([progressing("False", "ProgressDeadlineExceeded", -60)]);
    assert_eq!(paused(timed_out).await.state, RolloutState::Paused);

    // Paused halfway, the new revision has its ReplicaSet.
    let mut same = deployment;
    same["spec"]["template"]["spec"]["containers"][0]["image"] = json!("registry.example/api:1");
    same["status"]["updatedReplicas"] = json!(1);
    let result = paused(same).await;
    assert_eq!(result.new_revision.unwrap().object.uid, "rs1");
}

#[tokio::test]
async fn a_pod_is_not_blamed_while_the_deployment_is_inside_its_deadline() {
    let slow = || unready(-1500, -1500, -1500);
    // Another Pod became available a minute ago, which restarted the deadline.
    let waiting = read(
        deployment(progressing("True", "ReplicaSetUpdated", -60)),
        slow(),
    )
    .await;
    assert_eq!(waiting.state, RolloutState::Progressing);
    assert_eq!(waiting.failures, []);

    let gave_up = read(
        deployment(progressing("False", "ProgressDeadlineExceeded", -60)),
        slow(),
    )
    .await;
    assert_eq!(gave_up.state, RolloutState::Stuck);
    assert_eq!(gave_up.failures[0].kind, RolloutFailureKind::NotReady);

    // The deadline passed, and the controller has not said so.
    let late = read(
        deployment(progressing("True", "ReplicaSetUpdated", -900)),
        slow(),
    )
    .await;
    assert_eq!(late.state, RolloutState::Stuck);
}

#[tokio::test]
async fn a_real_failure_is_stuck_inside_the_deadline() {
    for reason in ["CrashLoopBackOff", "ImagePullBackOff", "ErrImagePull"] {
        let result = read(
            deployment(progressing("True", "ReplicaSetUpdated", -5)),
            pod("api-2-a", "rs2", waiting_on(reason, "back-off")),
        )
        .await;
        assert_eq!(result.state, RolloutState::Stuck, "{reason}");
        assert_eq!(result.failures[0].reason, reason);
    }
}

#[tokio::test]
async fn a_pod_is_not_blamed_while_its_probes_still_allow_it_to_start() {
    let started = |seconds: i64, started: bool, probes: Value| {
        let mut pod = unready(seconds, seconds, seconds);
        pod["status"]["containerStatuses"][0]["started"] = json!(started);
        for (field, probe) in probes.as_object().unwrap() {
            pod["spec"]["containers"][0][field] = probe.clone();
        }
        read(finished(IN_THE_PAST), pod)
    };
    let startup = json!({"startupProbe":{"initialDelaySeconds":60,"periodSeconds":10,
        "failureThreshold":120,"timeoutSeconds":1}});
    let delayed = json!({"readinessProbe":{"initialDelaySeconds":1200,"periodSeconds":10}});
    for probes in [&startup, &delayed] {
        assert_eq!(started(-1000, false, probes.clone()).await.failures, []);
        let expired = started(-1300, false, probes.clone()).await;
        assert_eq!(expired.failures[0].kind, RolloutFailureKind::NotReady);
    }
    let endless = json!({"startupProbe":{"periodSeconds":i32::MAX,"failureThreshold":i32::MAX}});
    assert_eq!(started(-1300, false, endless).await.failures, []);
    // Its startup probe succeeded, so that time is over.
    assert_eq!(started(-1000, true, startup).await.failures.len(), 1);
    assert_eq!(started(-1000, true, json!({})).await.failures.len(), 1);
}

#[tokio::test]
async fn a_replacement_that_was_ready_is_named_at_once() {
    // It started long after the rollout finished, was ready, and lost that a minute ago.
    let lost = read(finished(IN_THE_PAST), unready(-305, -300, -60)).await;
    assert_eq!(lost.state, RolloutState::Unavailable);
    assert_eq!(lost.failures[0].kind, RolloutFailureKind::NotReady);

    for (pod, why) in [
        (unready(-300, -299, -300), "never ready"),
        (unready(-290, -285, -300), "its init containers ran first"),
        (unready(-300, -60, -61), "it restarted"),
        (unready(-300, -60, -60), "restarted in the same second"),
    ] {
        let result = read(finished(IN_THE_PAST), pod).await;
        assert_eq!(result.failures, [], "{why}");
    }
}

#[tokio::test]
async fn the_same_second_does_not_order_a_start_and_a_verdict() {
    // Read once: `at` could otherwise return two different seconds.
    let same = at(-60);
    let with = |mut deployment: Value| {
        deployment["status"]["conditions"][0]["lastUpdateTime"] = json!(same);
        let mut pod = unready(-60, -60, -60);
        for condition in pod["status"]["conditions"].as_array_mut().unwrap() {
            condition["lastTransitionTime"] = json!(same);
        }
        pod["status"]["containerStatuses"][0]["state"]["running"]["startedAt"] = json!(same);
        read(deployment, pod)
    };
    assert_eq!(with(finished(-60)).await.failures, []);
    let gave_up = with(deployment(progressing(
        "False",
        "ProgressDeadlineExceeded",
        -60,
    )))
    .await;
    assert_eq!(gave_up.state, RolloutState::Stuck);
    assert_eq!(gave_up.failures, []);
}
