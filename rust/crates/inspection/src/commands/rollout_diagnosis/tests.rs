use super::*;
use crate::commands::FixedClusterAccess;
use crate::models::{HealthAssessmentCompleteness, HealthAssessmentState};
use crate::models::{RolloutFailureKind, RolloutNextTab, RolloutState};
use http::{Request, Response, StatusCode};
use kube::{Client, client::Body};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

mod observation;
mod waiting;

const IMAGE: &str = "registry.example/api:2";
const NAMESPACE: &str = "/namespaces/shop";

/// Replies by path. Event replies are keyed by the involved object's UID.
#[derive(Default)]
struct Cluster {
    replies: HashMap<String, (StatusCode, Value)>,
    requests: Arc<Mutex<Vec<String>>>,
}

impl Cluster {
    fn reply(mut self, path: &str, body: Value) -> Self {
        self.replies.insert(path.to_owned(), (StatusCode::OK, body));
        self
    }

    fn deny(mut self, path: &str) -> Self {
        let body = json!({"kind":"Status","apiVersion":"v1","metadata":{},"status":"Failure",
            "message":"forbidden","reason":"Forbidden","code":403});
        self.replies
            .insert(path.to_owned(), (StatusCode::FORBIDDEN, body));
        self
    }

    fn deployment(self, body: Value) -> Self {
        self.reply(&apps("deployments/api"), body)
    }

    fn sets(self, items: Vec<Value>) -> Self {
        self.reply(&apps("replicasets"), list_of("ReplicaSetList", items))
    }

    fn pods(self, items: Vec<Value>) -> Self {
        self.reply(&core("pods"), list_of("PodList", items))
    }

    fn events(self, uid: &str, items: Vec<Value>) -> Self {
        self.reply(&events_of(uid), list_of("EventList", items))
    }

    async fn read(self, kind: &str, name: &str, uid: &str) -> Result<RolloutDiagnosis, AppError> {
        let Self { replies, requests } = self;
        let service = tower::service_fn(move |request: Request<Body>| {
            assert_eq!(request.method(), http::Method::GET);
            let query = request.uri().query().unwrap_or_default();
            let key = query.split("involvedObject.uid%3D").nth(1).map_or_else(
                || request.uri().path().to_owned(),
                |uid| events_of(uid.split('&').next().unwrap()),
            );
            requests.lock().unwrap().push(key.clone());
            let (status, body) = replies.get(&key).cloned().unwrap_or_else(|| {
                if key.starts_with("events:") {
                    (StatusCode::OK, list_of("EventList", vec![]))
                } else {
                    (
                        StatusCode::NOT_FOUND,
                        json!({"kind":"Status","apiVersion":"v1","metadata":{},"status":"Failure",
                            "message":"not found","reason":"NotFound","code":404}),
                    )
                }
            });
            async move {
                Ok::<_, std::convert::Infallible>(
                    Response::builder()
                        .status(status)
                        .body(Body::from(serde_json::to_vec(&body).unwrap()))
                        .unwrap(),
                )
            }
        });
        FixedClusterAccess::new(Client::new(service, "default"))
            .scope()
            .run(async {
                let access = ClusterAccess::resolve(None)?;
                rollout_diagnosis_from(
                    &access,
                    "test".into(),
                    kind.into(),
                    name.into(),
                    "shop".into(),
                    Some(uid.into()),
                )
                .await
            })
            .await
    }

    async fn deployment_read(self) -> RolloutDiagnosis {
        self.read("Deployment", "api", "dep").await.unwrap()
    }
}

fn apps(path: &str) -> String {
    format!("/apis/apps/v1{NAMESPACE}/{path}")
}

fn core(path: &str) -> String {
    format!("/api/v1{NAMESPACE}/{path}")
}

fn events_of(uid: &str) -> String {
    format!("events:{uid}")
}

fn list_of(kind: &str, items: Vec<Value>) -> Value {
    let version = if kind == "ReplicaSetList" {
        "apps/v1"
    } else {
        "v1"
    };
    json!({"kind":kind,"apiVersion":version,"metadata":{},"items":items})
}

fn owner(kind: &str, name: &str, uid: &str) -> Value {
    json!([{"apiVersion":"apps/v1","kind":kind,"name":name,"uid":uid,"controller":true}])
}

/// Three desired replicas: two old ones serve and one new one is updated.
fn stuck_deployment() -> Value {
    json!({
        "apiVersion":"apps/v1","kind":"Deployment",
        "metadata":{"name":"api","namespace":"shop","uid":"dep","generation":2,
            "annotations":{"deployment.kubernetes.io/revision":"2"}},
        "spec":{"replicas":3,"selector":{"matchLabels":{"app":"api"}},"template":{}},
        "status":{"observedGeneration":2,"replicas":3,"updatedReplicas":1,"readyReplicas":2,
            "availableReplicas":2,"conditions":[
                {"type":"Progressing","status":"True","reason":"ReplicaSetUpdated"}]}
    })
}

fn set(name: &str, uid: &str, owner_uid: &str, revision: &str, available: i32) -> Value {
    json!({
        "metadata":{"name":name,"namespace":"shop","uid":uid,
            "annotations":{"deployment.kubernetes.io/revision":revision},
            "ownerReferences":owner("Deployment","api",owner_uid)},
        "spec":{"replicas":1,"selector":{"matchLabels":{"app":"api","hash":name}},
            "template":{"spec":{"containers":[
                {"name":"api","image":format!("registry.example/api:{revision}")}]}}},
        "status":{"replicas":1,"availableReplicas":available}
    })
}

fn both_sets() -> Vec<Value> {
    vec![
        set("api-1", "rs1", "dep", "1", 2),
        set("api-2", "rs2", "dep", "2", 0),
    ]
}

fn pod(name: &str, set_uid: &str, status: Value) -> Value {
    json!({
        "metadata":{"name":name,"namespace":"shop","uid":format!("{name}-uid"),
            "ownerReferences":owner("ReplicaSet","api-2",set_uid)},
        "spec":{"containers":[{"name":"api","image":IMAGE}]},
        "status":status
    })
}

fn waiting_on(reason: &str, message: &str) -> Value {
    json!({"phase":"Pending","containerStatuses":[{
        "name":"api","image":IMAGE,"imageID":"","ready":false,"restartCount":0,
        "state":{"waiting":{"reason":reason,"message":message}}}]})
}

fn event(name: &str, uid: &str, reason: &str, message: &str) -> Value {
    json!({
        "metadata":{"name":name,"namespace":"shop"},
        "involvedObject":{"kind":"Pod","name":"api-2-a","namespace":"shop","uid":uid},
        "type":"Warning","reason":reason,"message":message,
        "lastTimestamp":"2026-12-01T10:00:00Z"
    })
}

fn stuck() -> Cluster {
    Cluster::default()
        .deployment(stuck_deployment())
        .sets(both_sets())
}

#[tokio::test]
async fn follows_owner_uids_and_leaves_same_named_and_old_objects_out() {
    let mut foreign = pod("foreign", "rs-of-deleted-deployment", Value::Null);
    foreign["status"] = waiting_on("CrashLoopBackOff", "someone else's crash");
    let mut old = pod("old", "rs1", Value::Null);
    old["status"] = waiting_on("CrashLoopBackOff", "previous revision");
    let mut leaving = pod(
        "leaving",
        "rs2",
        waiting_on("CrashLoopBackOff", "going away"),
    );
    leaving["metadata"]["deletionTimestamp"] = json!("2026-12-01T10:00:00Z");

    let mut sets = both_sets();
    // A deleted Deployment with the same name left this set behind.
    sets.push(set("api-stale", "stale", "previous-dep", "2", 9));
    sets.rotate_right(1);
    let result = Cluster::default()
        .deployment(stuck_deployment())
        .sets(sets)
        .pods(vec![
            foreign,
            old,
            leaving,
            pod(
                "api-2-a",
                "rs2",
                waiting_on(
                    "CrashLoopBackOff",
                    "back-off 5m0s restarting failed container=api",
                ),
            ),
        ])
        .deployment_read()
        .await;

    assert_eq!(result.state, RolloutState::Stuck);
    let new = result.new_revision.unwrap();
    assert_eq!((new.object.uid.as_str(), new.revision), ("rs2", Some(2)));
    assert_eq!(new.images[0].image, "registry.example/api:2");
    let last = result.last_available.unwrap();
    assert_eq!((last.object.uid.as_str(), last.available), ("rs1", 2));
    assert_eq!(last.images[0].image, "registry.example/api:1");
    assert_eq!(result.failures.len(), 1);
    let failure = &result.failures[0];
    assert_eq!(failure.kind, RolloutFailureKind::CrashLoop);
    assert_eq!(failure.evidence.object.uid, "api-2-a-uid");
    assert_eq!(
        failure.evidence.path,
        "status.containerStatuses[api].state.waiting"
    );
    let replicas = result.replicas.unwrap();
    assert_eq!(
        (replicas.desired, replicas.available, replicas.affected),
        (3, 2, 1)
    );
    assert_eq!(result.next[0].tab, RolloutNextTab::Logs);
    assert_eq!(result.next[0].object.uid, "api-2-a-uid");
    assert_eq!(
        result.summary,
        "Revision 2 is stuck: 1 Pod fails with CrashLoopBackOff in api. 2 of 3 replicas are available."
    );
    assert_eq!(result.gaps, []);
}

#[tokio::test]
async fn a_finished_rollout_clears_the_failure_and_ignores_old_warnings() {
    let mut deployment = stuck_deployment();
    deployment["status"] = json!({"observedGeneration":2,"replicas":3,"updatedReplicas":3,
        "readyReplicas":3,"availableReplicas":3});
    let cluster = stuck()
        .deployment(deployment)
        .pods(vec![pod("api-2-a", "rs2", waiting_on("ErrImagePull", "x"))])
        .events("dep", vec![event("e", "dep", "Failed", "old failure")]);
    let requests = cluster.requests.clone();
    let result = cluster.deployment_read().await;
    assert_eq!(result.state, RolloutState::Healthy);
    assert_eq!(result.health.state, HealthAssessmentState::Healthy);
    assert!(result.failures.is_empty() && result.events.is_empty());
    assert_eq!(requests.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn an_old_warning_does_not_make_a_progressing_rollout_a_failure() {
    let result = stuck()
        .pods(vec![pod("api-2-a", "rs2", json!({"phase":"Pending"}))])
        .events(
            "api-2-a-uid",
            vec![
                event("same", "api-2-a-uid", "Failed", "old failure"),
                event("other", "recreated-uid", "Failed", "another Pod"),
            ],
        )
        .deployment_read()
        .await;
    assert_eq!(result.state, RolloutState::Progressing);
    assert_eq!(result.health.state, HealthAssessmentState::NeedsAttention);
    assert_eq!(result.failures, []);
    assert_eq!(result.events.len(), 1);
    assert_eq!(result.events[0].evidence.path, "Event same");
}

#[tokio::test]
async fn the_registry_reason_comes_from_the_status_then_the_pods_own_event() {
    let pull = |message: &str| waiting_on("ImagePullBackOff", message);
    let bare = format!("Back-off pulling image \"{IMAGE}\"");
    let detailed = format!("{bare}: ErrImagePull: manifest unknown");
    let from_status = stuck()
        .pods(vec![
            pod("bare", "rs2", pull(&bare)),
            pod("api-2-a", "rs2", pull(&detailed)),
        ])
        .deployment_read()
        .await;
    let failure = &from_status.failures[0];
    assert_eq!((from_status.failures.len(), failure.affected), (1, 2));
    let reason = failure.registry_reason.as_ref().unwrap();
    assert_eq!(reason.message, "ErrImagePull: manifest unknown");
    assert_eq!(reason.evidence.object.uid, "api-2-a-uid");

    let pulled = |image: &str| {
        event(
            "pull",
            "api-2-a-uid",
            "Failed",
            &format!("Failed to pull image \"{image}\": unauthorized"),
        )
    };
    let read = |events: Vec<Value>| {
        stuck()
            .pods(vec![pod("api-2-a", "rs2", pull(&bare))])
            .events("api-2-a-uid", events)
            .deployment_read()
    };
    let from_event = read(vec![pulled(IMAGE)]).await;
    let reason = from_event.failures[0].registry_reason.as_ref().unwrap();
    assert_eq!(reason.message, "unauthorized");
    assert_eq!(reason.evidence.path, "Event pull");

    // Another image's failure says nothing about this one.
    let unavailable = read(vec![pulled("registry.example/api:1")]).await;
    assert_eq!(unavailable.failures[0].registry_reason, None);
    assert_eq!(unavailable.state, RolloutState::Stuck);
}

#[tokio::test]
async fn denied_replica_sets_and_events_are_named_and_the_rest_is_kept() {
    let mut deployment = stuck_deployment();
    deployment["status"]["conditions"] = json!([{"type":"Progressing","status":"False",
        "reason":"ProgressDeadlineExceeded","message":"timed out progressing"}]);
    let result = Cluster::default()
        .deployment(deployment)
        .deny(&apps("replicasets"))
        .deny(&events_of("dep"))
        .deployment_read()
        .await;
    assert_eq!(result.state, RolloutState::Stuck);
    assert_eq!(
        result.conditions[0].reason.as_deref(),
        Some("ProgressDeadlineExceeded")
    );
    assert_eq!(result.replicas.unwrap().available, 2);
    let gaps: Vec<_> = result
        .gaps
        .iter()
        .map(|gap| (gap.status, gap.message.as_str()))
        .collect();
    assert_eq!(
        gaps,
        [
            (
                RolloutGapStatus::Denied,
                "Permission denied to list ReplicaSets in shop."
            ),
            (
                RolloutGapStatus::Denied,
                "Permission denied to list Events in shop."
            ),
        ]
    );
    assert_eq!(
        result.health.completeness,
        HealthAssessmentCompleteness::Partial
    );
}

#[tokio::test]
async fn unreadable_pods_leave_the_rollout_unknown() {
    let result = stuck().deny(&core("pods")).deployment_read().await;
    assert_eq!(result.state, RolloutState::Unknown);
    assert_eq!(result.health.state, HealthAssessmentState::Unknown);
    assert_eq!(result.new_revision.unwrap().object.uid, "rs2");
}

#[tokio::test]
async fn a_pod_reaches_its_rollout_and_a_recreated_pod_does_not() {
    let failing = || {
        pod(
            "api-2-a",
            "rs2",
            waiting_on("CreateContainerConfigError", "secret \"db\" not found"),
        )
    };
    let cluster = || {
        stuck()
            .reply(&core("pods/api-2-a"), failing())
            .reply(
                &apps("replicasets/api-2"),
                set("api-2", "rs2", "dep", "2", 0),
            )
            // The list is denied, so the Pod itself is what remains.
            .deny(&core("pods"))
    };
    let result = cluster()
        .read("Pod", "api-2-a", "api-2-a-uid")
        .await
        .unwrap();
    assert_eq!(result.deployment.unwrap().uid, "dep");
    assert_eq!(result.state, RolloutState::Stuck);
    assert_eq!(result.failures[0].reason, "CreateContainerConfigError");
    assert_eq!(result.gaps.len(), 1);

    let error = cluster()
        .read("Pod", "api-2-a", "previous-uid")
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::NotFound);
}

#[tokio::test]
async fn a_broken_owner_chain_keeps_the_pods_own_failure() {
    let base = || {
        Cluster::default().reply(
            &core("pods/api-2-a"),
            pod("api-2-a", "rs2", waiting_on("CrashLoopBackOff", "back-off")),
        )
    };
    let denied = base()
        .deny(&apps("replicasets/api-2"))
        .read("Pod", "api-2-a", "api-2-a-uid")
        .await
        .unwrap();
    assert_eq!(denied.state, RolloutState::Unknown);
    assert_eq!(denied.failures[0].kind, RolloutFailureKind::CrashLoop);
    assert_eq!(denied.gaps[0].status, RolloutGapStatus::Denied);
    assert_eq!(denied.deployment, None);

    // The name now belongs to another ReplicaSet.
    let replaced = base()
        .reply(
            &apps("replicasets/api-2"),
            set("api-2", "new-uid", "dep", "2", 0),
        )
        .deployment(stuck_deployment())
        .read("Pod", "api-2-a", "api-2-a-uid")
        .await
        .unwrap();
    assert_eq!(replaced.gaps[0].status, RolloutGapStatus::Missing);
    assert_eq!(replaced.deployment, None);
}

#[tokio::test]
async fn different_failures_of_one_revision_are_all_reported() {
    let unschedulable = json!({"phase":"Pending","conditions":[{"type":"PodScheduled",
        "status":"False","reason":"Unschedulable","message":"0/3 nodes are available"}]});
    let mut init = pod(
        "init",
        "rs2",
        json!({"phase":"Pending","initContainerStatuses":[{
            "name":"migrate","image":"m","imageID":"","ready":false,"restartCount":2,
            "state":{"terminated":{"exitCode":3,"reason":"Error"}}}]}),
    );
    init["spec"]["initContainers"] = json!([{"name":"migrate","image":"migrate:2"}]);
    let result = stuck()
        .pods(vec![pod("api-2-a", "rs2", unschedulable), init])
        .deployment_read()
        .await;
    assert_eq!(result.replicas.as_ref().unwrap().affected, 2);
    let failures: Vec<_> = result
        .failures
        .iter()
        .map(|f| (f.kind, f.container.as_deref(), f.message.as_deref()))
        .collect();
    assert_eq!(
        failures,
        [
            (
                RolloutFailureKind::Unschedulable,
                None,
                Some("0/3 nodes are available")
            ),
            (
                RolloutFailureKind::ContainerExit,
                Some("migrate"),
                Some("Error (exit 3)")
            ),
        ]
    );
    assert!(result.failures[1].init_container);
    assert_eq!(result.health.reasons.len(), 2);
    assert_eq!(
        result.summary,
        "Revision 2 is stuck: 1 Pod fails with Unschedulable, and 1 other failure. 2 of 3 replicas are available."
    );
}

#[tokio::test]
async fn pods_share_a_failure_only_when_the_cause_is_the_same() {
    let ended = |name: &str, reason: &str, code: i32| {
        let state = json!({"terminated":{"exitCode":code,"reason":reason}});
        let container = json!({"name":"api","image":IMAGE,"imageID":"","ready":false,
            "restartCount":0,"state":state});
        pod(
            name,
            "rs2",
            json!({"phase":"Running","containerStatuses":[container]}),
        )
    };
    let unschedulable = |name: &str, message: &str| {
        let condition = json!({"type":"PodScheduled","status":"False","reason":"Unschedulable",
            "message":message});
        pod(
            name,
            "rs2",
            json!({"phase":"Pending","conditions":[condition]}),
        )
    };
    let result = stuck()
        .pods(vec![
            ended("a", "OOMKilled", 137),
            ended("b", "Error", 1),
            ended("c", "OOMKilled", 137),
            unschedulable("d", "0/3 nodes are available: 3 Insufficient cpu."),
            unschedulable("e", "persistentvolumeclaim \"data\" not found"),
            pod("f", "rs2", waiting_on("ErrImagePull", "manifest unknown")),
            pod("g", "rs2", waiting_on("ImagePullBackOff", "")),
        ])
        .deployment_read()
        .await;
    let failures: Vec<_> = result
        .failures
        .iter()
        .map(|failure| (failure.reason.as_str(), failure.affected))
        .collect();
    assert_eq!(
        failures,
        [
            ("OOMKilled", 2),
            ("Error", 1),
            ("Unschedulable", 1),
            ("Unschedulable", 1),
            ("ErrImagePull", 2),
        ]
    );
}

#[tokio::test]
async fn an_unobserved_change_does_not_blame_the_previous_revision() {
    let mut deployment = stuck_deployment();
    deployment["metadata"]["generation"] = json!(3);
    let result = stuck()
        .deployment(deployment)
        .pods(vec![pod(
            "api-2-a",
            "rs2",
            waiting_on("CrashLoopBackOff", "x"),
        )])
        .deployment_read()
        .await;
    assert_eq!(result.state, RolloutState::Progressing);
    assert_eq!(result.new_revision, None);
    assert_eq!(result.failures, []);
    assert!(
        result.summary.contains("No Pods were checked.")
            && !result.summary.contains("No Pod reports a failure")
    );
    assert_eq!(result.gaps[0].status, RolloutGapStatus::Missing);
}

// Failure mode: full counts from before the last change, or beside old replicas, read as healthy.
#[tokio::test]
async fn full_counts_are_not_healthy_until_they_describe_only_the_current_revision() {
    for (observed, total, expected) in [
        (2, 3, RolloutState::Healthy),
        (1, 3, RolloutState::Progressing),
        (2, 4, RolloutState::Progressing),
    ] {
        let mut deployment = stuck_deployment();
        deployment["status"] = json!({"observedGeneration":observed,"replicas":total,
            "updatedReplicas":3,"readyReplicas":3,"availableReplicas":3});
        let result = stuck()
            .deployment(deployment)
            .pods(vec![])
            .deployment_read()
            .await;
        assert_eq!(result.state, expected, "{observed} {total}");
        assert_eq!(
            result.health.state == HealthAssessmentState::Healthy,
            expected == RolloutState::Healthy
        );
    }
}

#[tokio::test]
async fn credentials_in_conditions_events_and_errors_are_redacted() {
    let leak = |source: &str| {
        format!("{source}: Get \"https://bot:fake-pass@hook.example\": refused, token=fake-token")
    };
    let mut deployment = stuck_deployment();
    deployment["status"]["conditions"] = json!([{"type":"ReplicaFailure","status":"True",
        "reason":"FailedCreate","message":leak("condition")}]);
    let mut cluster = stuck()
        .deployment(deployment)
        .pods(vec![pod(
            "api-2-a",
            "rs2",
            waiting_on("ErrImagePull", &leak("registry")),
        )])
        .events(
            "api-2-a-uid",
            vec![event("e", "api-2-a-uid", "FailedMount", &leak("event"))],
        );
    let error = json!({"kind":"Status","apiVersion":"v1","metadata":{},"status":"Failure",
        "message":leak("read error"),"reason":"BadRequest","code":400});
    cluster
        .replies
        .insert(events_of("dep"), (StatusCode::BAD_REQUEST, error));
    let shown = serde_json::to_string(&cluster.deployment_read().await).unwrap();
    for source in ["condition", "registry", "event", "read error"] {
        assert!(shown.contains(&format!("{source}: Get")), "{source}");
    }
    assert!(!shown.contains("fake-"), "{shown}");
}
