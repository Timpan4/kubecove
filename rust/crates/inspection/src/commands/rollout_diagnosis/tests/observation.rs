//! Running Pods that never become ready, and the object state clients compare.
use super::*;
use crate::models::RolloutFactField;

fn running(ready: bool, since: &str) -> Value {
    let condition = if ready {
        json!({"type":"Ready","status":"True","lastTransitionTime":since})
    } else {
        json!({"type":"Ready","status":"False","reason":"ContainersNotReady",
            "message":"containers with unready status: [api]","lastTransitionTime":since})
    };
    json!({"phase":"Running","conditions":[condition],"containerStatuses":[{
        "name":"api","image":IMAGE,"imageID":"","ready":ready,"restartCount":4,
        "state":{"running":{"startedAt":since}},
        "lastState":{"terminated":{"exitCode":1,"finishedAt":"2026-12-01T09:59:00Z"}}}]})
}

fn now() -> String {
    later(0)
}

fn later(seconds: i64) -> String {
    let time = chrono::Utc::now() + chrono::Duration::seconds(seconds);
    time.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

const LONG_AGO: &str = "2026-12-01T10:00:00Z";

#[tokio::test]
async fn a_running_pod_that_stays_unready_is_a_failure_only_once_proven() {
    // It only just started, and Kubernetes still waits for it.
    let starting = stuck()
        .pods(vec![pod("api-2-a", "rs2", running(false, &now()))])
        .deployment_read()
        .await;
    assert_eq!(starting.state, RolloutState::Progressing);
    assert_eq!(starting.failures, []);

    // The same Pod, after Kubernetes gave up on the rollout.
    let mut gave_up = stuck_deployment();
    gave_up["status"]["conditions"] = json!([{"type":"Progressing","status":"False",
        "reason":"ProgressDeadlineExceeded","lastUpdateTime":later(5)}]);
    let proven = stuck()
        .deployment(gave_up)
        .pods(vec![pod("api-2-a", "rs2", running(false, &now()))])
        .deployment_read()
        .await;
    let failure = &proven.failures[0];
    assert_eq!(failure.kind, RolloutFailureKind::NotReady);
    assert_eq!(failure.reason, "ContainersNotReady");
    assert_eq!(failure.container.as_deref(), Some("api"));
    assert_eq!(failure.evidence.path, "condition Ready");
    assert_eq!(
        proven.summary,
        "Revision 2 is stuck: 1 Pod runs but api is not ready. 2 of 3 replicas are available."
    );
    assert_eq!(proven.next[0].tab, RolloutNextTab::Events);

    // Unready for longer than the deadline, as in a paused rollout.
    let waited = stuck()
        .pods(vec![pod("api-2-a", "rs2", running(false, LONG_AGO))])
        .deployment_read()
        .await;
    assert_eq!(waited.failures[0].kind, RolloutFailureKind::NotReady);

    let ready = stuck()
        .pods(vec![pod("api-2-a", "rs2", running(true, LONG_AGO))])
        .deployment_read()
        .await;
    assert_eq!(ready.failures, []);
}

#[tokio::test]
async fn a_crash_loop_is_not_reported_a_second_time_as_unready() {
    let mut status = running(false, LONG_AGO);
    status["containerStatuses"][0]["state"] =
        json!({"waiting":{"reason":"CrashLoopBackOff","message":"back-off"}});
    let result = stuck()
        .pods(vec![pod("api-2-a", "rs2", status)])
        .deployment_read()
        .await;
    assert_eq!(result.failures.len(), 1);
    assert_eq!(result.failures[0].kind, RolloutFailureKind::CrashLoop);
}

#[tokio::test]
async fn a_read_lists_the_state_of_the_objects_it_saw() {
    let result = stuck()
        .pods(vec![pod("api-2-a", "rs2", running(false, LONG_AGO))])
        .deployment_read()
        .await;
    let seen: Vec<_> = result
        .observed
        .iter()
        .map(|item| item.object.uid.as_str())
        .collect();
    assert_eq!(seen, ["dep", "rs2", "api-2-a-uid"]);
    let facts: Vec<_> = result.observed[2]
        .facts
        .iter()
        .map(|fact| {
            let recorded = fact.recorded_at.as_deref();
            (fact.field, fact.value.as_str(), recorded)
        })
        .collect();
    let images = format!("api: {IMAGE}");
    assert_eq!(
        facts,
        [
            (
                RolloutFactField::Readiness,
                "Not ready (ContainersNotReady)",
                Some("2026-12-01T10:00:00+00:00")
            ),
            (
                RolloutFactField::Restarts,
                "4",
                Some("2026-12-01T09:59:00+00:00")
            ),
            (RolloutFactField::Images, images.as_str(), None),
            (RolloutFactField::Owner, "ReplicaSet api-2 (UID rs2)", None),
        ]
    );
    assert_eq!(result.observed[0].facts[0].value, "2 of 3 ready");
}

#[tokio::test]
async fn pods_beyond_the_limit_are_counted_and_the_opened_pod_is_kept() {
    let mut items: Vec<_> = (0..25)
        .map(|index| pod(&format!("api-2-{index:02}"), "rs2", running(true, LONG_AGO)))
        .collect();
    let opened = pod("api-2-z", "rs2", running(false, &now()));
    items.push(opened.clone());
    let result = stuck()
        .pods(items)
        .reply(&core("pods/api-2-z"), opened)
        .reply(
            &apps("replicasets/api-2"),
            set("api-2", "rs2", "dep", "2", 0),
        )
        .read("Pod", "api-2-z", "api-2-z-uid")
        .await
        .unwrap();
    // The Deployment, its new ReplicaSet and 20 Pods.
    assert_eq!(result.observed.len(), 22);
    assert_eq!(result.observed[2].object.name, "api-2-z");
    assert_eq!(result.unobserved_pods, 6);
}

#[tokio::test]
async fn a_pod_without_a_deployment_is_still_observed() {
    let mut lone = pod("lone", "x", running(true, LONG_AGO));
    lone["metadata"]["ownerReferences"] = json!([]);
    let result = Cluster::default()
        .reply(&core("pods/lone"), lone)
        .read("Pod", "lone", "lone-uid")
        .await
        .unwrap();
    assert_eq!(result.state, RolloutState::NotApplicable);
    assert_eq!(result.observed[0].object.uid, "lone-uid");
    assert_eq!(result.observed[0].facts.last().unwrap().value, "none");
}

/// The set and Pod of the previous revision, as an opened Pod reaches them.
fn old_pod() -> (Value, Value) {
    let mut old = pod("api-1-a", "rs1", running(false, LONG_AGO));
    old["metadata"]["ownerReferences"] = owner("ReplicaSet", "api-1", "rs1");
    (old, set("api-1", "rs1", "dep", "1", 2))
}

fn uids(result: &RolloutDiagnosis) -> Vec<&str> {
    let observed = result.observed.iter();
    observed.map(|item| item.object.uid.as_str()).collect()
}

#[tokio::test]
async fn an_opened_pod_of_another_revision_is_observed_but_not_blamed() {
    let read = |deployment: Value, new: Vec<Value>| {
        let (old, old_set) = old_pod();
        stuck()
            .deployment(deployment)
            .pods(new)
            .reply(&core("pods/api-1-a"), old)
            .reply(&apps("replicasets/api-1"), old_set)
            .read("Pod", "api-1-a", "api-1-a-uid")
    };
    let new = (0..20)
        .map(|index| pod(&format!("api-2-{index:02}"), "rs2", running(true, LONG_AGO)))
        .collect();
    let result = read(stuck_deployment(), new).await.unwrap();
    assert_eq!(uids(&result)[..3], ["dep", "rs2", "api-1-a-uid"]);
    // The opened Pod takes one of the 20 places.
    assert_eq!((result.observed.len(), result.unobserved_pods), (22, 1));
    assert_eq!(result.failures, []);

    // The new ReplicaSet is not known yet.
    let mut unprocessed = stuck_deployment();
    unprocessed["metadata"]["generation"] = json!(3);
    let result = read(unprocessed, vec![]).await.unwrap();
    assert_eq!(uids(&result), ["dep", "api-1-a-uid"]);
}

#[tokio::test]
async fn a_replica_set_that_was_read_is_observed_without_its_deployment() {
    let read = |cluster: Cluster| {
        let (old, _) = old_pod();
        cluster
            .reply(&core("pods/api-1-a"), old)
            .read("Pod", "api-1-a", "api-1-a-uid")
    };
    let (_, old_set) = old_pod();
    let known = Cluster::default()
        .reply(&apps("replicasets/api-1"), old_set)
        .deny(&apps("deployments/api"));
    let result = read(known).await.unwrap();
    assert_eq!(uids(&result), ["rs1", "api-1-a-uid"]);
    assert_eq!(result.observed[0].facts[0].value, "1");

    let denied = Cluster::default().deny(&apps("replicasets/api-1"));
    assert_eq!(uids(&read(denied).await.unwrap()), ["api-1-a-uid"]);
}

#[tokio::test]
async fn the_summary_counts_only_the_pods_that_fail_the_way_it_names() {
    let mut proxy = pod("api-2-b", "rs2", running(false, LONG_AGO));
    proxy["status"]["containerStatuses"][0]["name"] = json!("proxy");
    let result = stuck()
        .pods(vec![pod("api-2-a", "rs2", running(false, LONG_AGO)), proxy])
        .deployment_read()
        .await;
    assert_eq!(result.failures.len(), 2);
    assert_eq!(result.replicas.unwrap().affected, 2);
    assert_eq!(
        result.summary,
        "Revision 2 is stuck: 1 Pod runs but api is not ready, and 1 other failure. 2 of 3 replicas are available."
    );
}

#[tokio::test]
async fn time_before_the_containers_started_does_not_count_as_running_unready() {
    let mut pulled = running(false, LONG_AGO);
    pulled["containerStatuses"][0]["state"]["running"]["startedAt"] = json!(now());
    let result = stuck()
        .pods(vec![pod("api-2-a", "rs2", pulled)])
        .deployment_read()
        .await;
    assert_eq!(result.failures, []);
}

#[tokio::test]
async fn only_a_sidecar_must_run_before_a_pod_counts_as_running_unready() {
    let read = |restart_policy: Value, state: Value| {
        let mut own = pod("api-2-a", "rs2", running(false, LONG_AGO));
        own["spec"]["initContainers"] =
            json!([{"name":"init","image":"init:1","restartPolicy":restart_policy}]);
        own["status"]["initContainerStatuses"] = json!([{"name":"init","image":"init:1",
            "imageID":"","ready":false,"restartCount":3,"state":state}]);
        stuck().pods(vec![own]).deployment_read()
    };
    let kinds = |result: RolloutDiagnosis| -> Vec<RolloutFailureKind> {
        result.failures.iter().map(|failure| failure.kind).collect()
    };
    let crashing = json!({"waiting":{"reason":"CrashLoopBackOff"}});
    let crashed = read(json!("Always"), crashing).await;
    assert_eq!(kinds(crashed), [RolloutFailureKind::CrashLoop]);

    let running = json!({"running":{"startedAt":LONG_AGO}});
    let beside = read(json!("Always"), running).await;
    // The sidecar is unready as well, so neither is singled out.
    assert_eq!(beside.failures[0].container, None);
    assert_eq!(kinds(beside), [RolloutFailureKind::NotReady]);

    let done = json!({"terminated":{"exitCode":0,"reason":"Completed"}});
    let finished = read(Value::Null, done).await;
    assert_eq!(kinds(finished), [RolloutFailureKind::NotReady]);
}

#[tokio::test]
async fn an_unready_sidecar_is_named_when_only_it_is_unready() {
    let mut own = pod("api-2-a", "rs2", running(false, LONG_AGO));
    own["spec"]["initContainers"] =
        json!([{"name":"proxy","image":"proxy:1","restartPolicy":"Always"}]);
    own["status"]["containerStatuses"][0]["ready"] = json!(true);
    own["status"]["initContainerStatuses"] = json!([{"name":"proxy","image":"sha256:1","imageID":"",
        "ready":false,"restartCount":0,"state":{"running":{"startedAt":LONG_AGO}}}]);
    let result = stuck().pods(vec![own]).deployment_read().await;
    let failure = &result.failures[0];
    assert_eq!(failure.container.as_deref(), Some("proxy"));
    assert_eq!(failure.image.as_deref(), Some("proxy:1"));
    assert!(failure.init_container);
}

#[tokio::test]
async fn an_older_verdict_on_the_deployment_does_not_blame_a_pod_that_just_started() {
    let read = |condition: Value, status: Value| {
        let mut deployment = stuck_deployment();
        deployment["spec"]["replicas"] = json!(1);
        deployment["status"] = json!({"observedGeneration":2,"replicas":1,"updatedReplicas":1,
            "conditions":[condition]});
        stuck()
            .deployment(deployment)
            .pods(vec![pod("api-2-a", "rs2", status)])
            .deployment_read()
    };
    let finished = json!({"type":"Progressing","status":"True",
        "reason":"NewReplicaSetAvailable","lastUpdateTime":LONG_AGO});
    let replacement = read(finished.clone(), running(false, &now())).await;
    assert_eq!(replacement.state, RolloutState::Unavailable);
    assert_eq!(replacement.failures, []);

    // Its first unready condition can be recorded a moment after its containers started.
    let mut recorded_late = running(false, &now());
    recorded_late["containerStatuses"][0]["state"]["running"]["startedAt"] = json!(later(-1));
    let replacement = read(finished.clone(), recorded_late).await;
    assert_eq!(replacement.failures, []);

    // Its containers have run since before the rollout finished, so it was ready before.
    let mut lost = running(false, "2026-12-01T09:59:59Z");
    lost["conditions"][0]["lastTransitionTime"] = json!(now());
    let lost = read(finished, lost).await;
    assert_eq!(lost.failures[0].kind, RolloutFailureKind::NotReady);

    let gave_up = json!({"type":"Progressing","status":"False",
        "reason":"ProgressDeadlineExceeded","lastUpdateTime":LONG_AGO});
    let mut restarted = running(false, LONG_AGO);
    restarted["containerStatuses"][0]["state"]["running"]["startedAt"] = json!(now());
    let restarted = read(gave_up, restarted).await;
    assert_eq!(restarted.state, RolloutState::Stuck);
    assert_eq!(restarted.failures, []);
}

#[tokio::test]
async fn every_failing_pod_is_counted_beyond_the_ones_a_failure_names() {
    let mut items: Vec<_> = (0..6)
        .map(|index| pod(&format!("api-2-{index}"), "rs2", running(false, LONG_AGO)))
        .collect();
    items.push(pod("api-2-z", "rs2", waiting_on("ErrImagePull", "denied")));
    let result = stuck().pods(items).deployment_read().await;
    assert_eq!(result.replicas.unwrap().affected, 7);
    let mut failures: Vec<_> = result
        .failures
        .iter()
        .map(|failure| (failure.affected, failure.pods.len()))
        .collect();
    failures.sort_unstable();
    assert_eq!(failures, [(1, 1), (6, 5)]);
}

#[tokio::test]
async fn an_opened_pod_is_observed_as_the_newer_list_has_it() {
    let result = stuck()
        .pods(vec![pod(
            "api-2-a",
            "rs2",
            waiting_on("CrashLoopBackOff", "back-off"),
        )])
        .reply(
            &core("pods/api-2-a"),
            pod("api-2-a", "rs2", running(true, LONG_AGO)),
        )
        .reply(
            &apps("replicasets/api-2"),
            set("api-2", "rs2", "dep", "2", 0),
        )
        .read("Pod", "api-2-a", "api-2-a-uid")
        .await
        .unwrap();
    assert_eq!(result.failures[0].kind, RolloutFailureKind::CrashLoop);
    assert_eq!(uids(&result), ["dep", "rs2", "api-2-a-uid"]);
    let facts = &result.observed[2].facts;
    assert_eq!(
        (facts[0].value.as_str(), facts[1].value.as_str()),
        ("Not ready", "0")
    );
}
