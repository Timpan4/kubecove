mod refusals;

use super::capacity::test_support::capacity;
use super::creation::quota_refusal;
use super::requests::{RequestSpec, display, pod_requests};
use super::scheduler_message::parse;
use super::*;
use crate::commands::FixedClusterAccess;
use crate::commands::quantity::Quantity;
use crate::models::JobState;
use http::{Request, Response, StatusCode};
use kube::client::Body;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// Responses by path. A path that is not listed answers 403, like a missing grant.
type Cluster = BTreeMap<&'static str, Value>;

fn cluster(entries: impl IntoIterator<Item = (&'static str, Value)>) -> Cluster {
    entries.into_iter().collect()
}

fn list(items: Value) -> Value {
    json!({"apiVersion": "v1", "kind": "List", "metadata": {}, "items": items})
}

async fn run(
    cluster: Cluster,
    kind: &str,
    name: &str,
    uid: Option<&str>,
) -> (Result<WorkloadDiagnosis, AppError>, Vec<String>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let service = tower::service_fn(move |request: Request<Body>| {
        assert_eq!(request.method(), http::Method::GET);
        log.lock().unwrap().push(request.uri().to_string());
        let found = cluster.get(request.uri().path()).cloned();
        let status = match &found {
            Some(Value::Null) => StatusCode::NOT_FOUND,
            Some(_) => StatusCode::OK,
            None => StatusCode::FORBIDDEN,
        };
        let body = found.filter(|body| !body.is_null()).unwrap_or_else(|| {
            json!({"status": "Failure", "message": "refused", "reason": "x", "code": status.as_u16()})
        });
        async move {
            let mut response = Response::new(Body::from(body.to_string().into_bytes()));
            *response.status_mut() = status;
            Ok::<_, std::convert::Infallible>(response)
        }
    });
    let result = FixedClusterAccess::new(Client::new(service, "default"))
        .scope()
        .run(async {
            let client = ClusterAccess::resolve(None)?.read_client("test").await?;
            let mut reads = Reads {
                client,
                cluster: "test".into(),
                namespace: "shop".into(),
                gaps: Vec::new(),
            };
            Box::pin(diagnose(&mut reads, kind, name, uid)).await
        })
        .await;
    let seen = seen.lock().unwrap().clone();
    (result, seen)
}

const UNSCHEDULABLE: &str = "0/2 nodes are available: 1 Insufficient cpu, 1 node(s) had untolerated taint {dedicated: gpu, batch}. preemption: 0/2 nodes are available: 2 Preemption is not helpful for scheduling.";

fn owner(kind: &str, api: &str, name: &str, uid: &str) -> Value {
    json!([{"apiVersion": api, "kind": kind, "name": name, "uid": uid, "controller": true}])
}

fn pending_pod() -> Value {
    json!({
        "metadata": {"name": "api-1", "namespace": "shop", "uid": "pod", "ownerReferences": owner("ReplicaSet", "apps/v1", "api-rs", "rs")},
        "spec": {
            "containers": [{"name": "api", "resources": {"requests": {"cpu": "3"}}}],
            "nodeSelector": {"disk": "ssd"},
            "topologySpreadConstraints": [{"maxSkew": 1, "topologyKey": "zone", "whenUnsatisfiable": "ScheduleAnyway"}],
            "volumes": [
                {"name": "data", "persistentVolumeClaim": {"claimName": "data"}},
                {"name": "tmp", "ephemeral": {"volumeClaimTemplate": {"spec": {}}}},
                {"name": "secret", "persistentVolumeClaim": {"claimName": "denied"}}
            ]
        },
        "status": {"phase": "Pending", "conditions": [{"type": "PodScheduled", "status": "False", "reason": "Unschedulable", "message": UNSCHEDULABLE}]}
    })
}

fn node(name: &str, cpu: &str) -> Value {
    json!({"metadata": {"name": name}, "status": {"allocatable": {"cpu": cpu, "pods": "10"}}})
}

fn running(node: &str, cpu: &str) -> Value {
    json!({"metadata": {"name": "x"}, "spec": {"nodeName": node, "containers": [{"name": "c", "resources": {"requests": {"cpu": cpu}}}]}})
}

fn event(name: &str, uid: &str, reason: &str, message: &str, series: Value) -> Value {
    json!({
        "metadata": {"name": name, "namespace": "shop"}, "reason": reason, "message": message, "series": series,
        "involvedObject": {"uid": uid}, "eventTime": "2026-12-01T10:00:00.000000Z", "reportingComponent": "default-scheduler"
    })
}

fn pending_cluster() -> Cluster {
    cluster([
        ("/api/v1/namespaces/shop/pods/api-1", pending_pod()),
        (
            "/apis/apps/v1/namespaces/shop/replicasets/api-rs",
            json!({"apiVersion": "meta.k8s.io/v1", "kind": "PartialObjectMetadata", "metadata": {"name": "api-rs", "uid": "rs", "ownerReferences": owner("Deployment", "apps/v1", "api", "deploy")}}),
        ),
        (
            "/api/v1/namespaces/shop/events",
            list(json!([
                event("old", "pod", "FailedScheduling", "older", Value::Null),
                event(
                    "series",
                    "pod",
                    "FailedScheduling",
                    UNSCHEDULABLE,
                    json!({"count": 7, "lastObservedTime": "2026-12-01T12:00:00.000000Z"})
                ),
                event(
                    "other",
                    "previous-pod",
                    "FailedScheduling",
                    "another Pod",
                    Value::Null
                ),
            ])),
        ),
        (
            "/api/v1/namespaces/shop/persistentvolumeclaims/data",
            json!({"metadata": {"name": "data", "uid": "claim"}, "status": {"phase": "Pending"}}),
        ),
        (
            "/api/v1/namespaces/shop/persistentvolumeclaims/api-1-tmp",
            json!({"metadata": {"name": "api-1-tmp"}, "status": {"phase": "Bound"}}),
        ),
        (
            "/apis/autoscaling/v2/namespaces/shop/horizontalpodautoscalers",
            list(json!([
                {"metadata": {"name": "api"}, "spec": {"maxReplicas": 5, "scaleTargetRef": {"apiVersion": "apps/v1", "kind": "Deployment", "name": "api"},
                    "metrics": [{"type": "Resource", "resource": {"name": "cpu", "target": {"type": "Utilization", "averageUtilization": 80}}}]},
                 "status": {"desiredReplicas": 0, "conditions": [{"type": "ScalingActive", "status": "False", "reason": "FailedGetResourceMetric", "message": "no metrics"}]}},
                {"metadata": {"name": "rollout"}, "spec": {"maxReplicas": 5, "scaleTargetRef": {"apiVersion": "argoproj.io/v1alpha1", "kind": "Deployment", "name": "api"}}}
            ])),
        ),
        (
            "/api/v1/nodes",
            list(json!([node("a", "4"), node("b", "2")])),
        ),
        ("/api/v1/pods", list(json!([running("a", "1500m")]))),
    ])
}

#[tokio::test]
async fn pending_pod_reports_the_scheduler_its_owner_claims_autoscaler_and_node_room() {
    let (result, seen) = run(pending_cluster(), "Pod", "api-1", Some("pod")).await;
    let diagnosis = result.unwrap();
    let owners: Vec<_> = diagnosis
        .owners
        .iter()
        .map(|owner| owner.kind.as_str())
        .collect();
    assert_eq!(owners, ["ReplicaSet", "Deployment"]);

    let scheduling = diagnosis.scheduling.unwrap();
    let events: Vec<_> = scheduling
        .events
        .iter()
        .map(|event| {
            (
                event.name.as_str(),
                event.count,
                event.last_seen_at.as_deref(),
            )
        })
        .collect();
    // The series counts and dates the repeated Event, and another Pod's Event is excluded.
    assert_eq!(
        events,
        [
            ("series", 7, Some("2026-12-01T12:00:00+00:00")),
            ("old", 1, Some("2026-12-01T10:00:00+00:00"))
        ]
    );
    let reasons = scheduling.reasons.unwrap();
    assert_eq!((reasons.nodes, reasons.reasons.len()), (2, 2));
    assert_eq!(
        scheduling
            .constraints
            .iter()
            .map(|item| item.value.as_str())
            .collect::<Vec<_>>(),
        ["disk=ssd", "max skew 1 per zone, preferred only"]
    );
    let claims: Vec<_> = scheduling
        .claims
        .iter()
        .map(|claim| (claim.object.name.as_str(), claim.phase.as_deref()))
        .collect();
    assert_eq!(
        claims,
        [
            ("api-1-tmp", Some("Bound")),
            ("data", Some("Pending")),
            ("denied", None)
        ]
    );
    let capacity = scheduling.capacity.unwrap();
    assert_eq!(
        capacity.findings,
        ["No node currently has enough unrequested cpu. The Pod requests 3."]
    );
    assert_eq!(
        capacity.nodes[0].amounts[0].unrequested.as_deref(),
        Some("2500m")
    );

    let autoscalers = diagnosis.autoscalers.unwrap();
    assert_eq!(
        autoscalers.len(),
        1,
        "a Rollout named like the Deployment is not its target"
    );
    assert_eq!(autoscalers[0].metrics[0].measured, None);
    assert_eq!(
        autoscalers[0].metrics[0].target.as_deref(),
        Some("80% of requests")
    );
    assert_eq!(diagnosis.gaps.len(), 1);
    assert_eq!(diagnosis.gaps[0].reason, DeliveryGapReason::Denied);

    let pods = seen
        .iter()
        .find(|uri| uri.starts_with("/api/v1/pods?"))
        .unwrap();
    assert!(
        pods.contains("limit=500") && pods.contains("spec.nodeName%21%3D"),
        "{pods}"
    );
}

#[tokio::test]
async fn denied_node_and_pod_lists_leave_a_partial_explanation() {
    let mut only_nodes = pending_cluster();
    only_nodes.remove("/api/v1/pods");
    let diagnosis = run(only_nodes, "Pod", "api-1", None).await.0.unwrap();
    let capacity = diagnosis.scheduling.unwrap().capacity.unwrap();
    assert_eq!(capacity.pods_read, None);
    // Node b is too small even when empty. Node a stays undecided instead of counting as free.
    assert_eq!(
        capacity.findings,
        ["Allocatable alone does not rule out every node. How much of it is requested is unknown."]
    );
    assert_eq!(capacity.nodes[0].amounts[0].requested, None);
    assert!(
        diagnosis
            .gaps
            .iter()
            .any(|gap| gap.message.starts_with("Pods in all namespaces"))
    );

    let mut neither = pending_cluster();
    neither.remove("/api/v1/nodes");
    let (result, seen) = run(neither, "Pod", "api-1", None).await;
    let diagnosis = result.unwrap();
    let scheduling = diagnosis.scheduling.unwrap();
    assert!(scheduling.capacity.is_none() && scheduling.reasons.is_some());
    assert!(!seen.iter().any(|uri| uri.starts_with("/api/v1/pods?")));
}

#[tokio::test]
async fn node_room_is_never_summed_from_a_truncated_list() {
    let more = |item: Value, count: usize| {
        let mut page = list(json!(vec![item; count]));
        page["metadata"]["continue"] = json!("more");
        page
    };
    let mut nodes = pending_cluster();
    nodes.insert("/api/v1/nodes", more(node("a", "8"), 1000));
    let nodes = run(nodes, "Pod", "api-1", None).await.0.unwrap();
    assert!(nodes.scheduling.unwrap().capacity.is_none());
    assert!(
        nodes
            .gaps
            .iter()
            .any(|gap| gap.message.starts_with("Nodes: only 1000"))
    );

    let mut pods = pending_cluster();
    pods.insert("/api/v1/pods", more(running("a", "0"), 10_000));
    let pods = run(pods, "Pod", "api-1", None).await.0.unwrap();
    let capacity = pods.scheduling.unwrap().capacity.unwrap();
    assert_eq!(capacity.pods_read, None);
    assert_eq!(capacity.nodes[0].amounts[0].requested, None);
}

#[tokio::test]
async fn a_replaced_or_assigned_or_gated_pod_is_not_explained_by_node_room() {
    let error = run(pending_cluster(), "Pod", "api-1", Some("earlier"))
        .await
        .0
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::NotFound);

    let mut assigned = pending_cluster();
    let mut pod = pending_pod();
    pod["spec"]["nodeName"] = json!("a");
    assigned.insert("/api/v1/namespaces/shop/pods/api-1", pod);
    let scheduling = run(assigned, "Pod", "api-1", None)
        .await
        .0
        .unwrap()
        .scheduling
        .unwrap();
    assert_eq!(scheduling.node.as_deref(), Some("a"));
    assert!(
        scheduling.capacity.is_none()
            && scheduling.events.is_empty()
            && scheduling.reasons.is_none()
    );

    let mut gated = pending_cluster();
    let mut pod = pending_pod();
    pod["spec"]["schedulingGates"] = json!([{"name": "example.com/quota"}]);
    pod["status"]["conditions"][0]["reason"] = json!("SchedulingGated");
    gated.insert("/api/v1/namespaces/shop/pods/api-1", pod);
    let scheduling = run(gated, "Pod", "api-1", None)
        .await
        .0
        .unwrap()
        .scheduling
        .unwrap();
    assert!(scheduling.capacity.is_none());
    assert_eq!(scheduling.constraints[0].value, "example.com/quota");
}

fn requests(spec: Value) -> Vec<(String, String, String)> {
    let spec: RequestSpec = serde_json::from_value(spec).unwrap();
    let rows = pod_requests(&spec).unwrap().rows();
    rows.into_iter()
        .map(|row| (row.resource, row.amount, row.basis))
        .collect()
}

fn row(resource: &str, amount: &str, basis: &str) -> (String, String, String) {
    (resource.into(), amount.into(), basis.into())
}

#[test]
fn effective_requests_follow_the_scheduler() {
    let container = |name: &str, cpu: &str, memory: &str| json!({"name": name, "resources": {"requests": {"cpu": cpu, "memory": memory}}});
    let sidecar = |name: &str, cpu: &str, memory: &str| {
        let mut container = container(name, cpu, memory);
        container["restartPolicy"] = json!("Always");
        container
    };
    // CPU: 500m + 300m sidecars. Memory: migrate runs beside only the first sidecar.
    let mut spec = json!({
        "initContainers": [sidecar("proxy", "100m", "64Mi"), container("migrate", "200m", "1Gi"), sidecar("late", "200m", "64Mi")],
        "containers": [container("api", "250m", "128Mi"), container("web", "250m", "128Mi"), {"name": "none"}],
        "overhead": {"memory": "16Mi"}
    });
    assert_eq!(
        requests(spec.clone()),
        [
            row("cpu", "800m", "containers + sidecars"),
            row(
                "memory",
                "~1.07Gi",
                "init container migrate + sidecars + overhead"
            ),
        ]
    );
    spec["resources"] = json!({"requests": {"cpu": "2"}});
    assert_eq!(requests(spec)[0], row("cpu", "2", "Pod-level requests"));
    assert_eq!(
        requests(json!({"containers": [{"name": "c", "resources": {}}]})),
        []
    );

    let broken: RequestSpec =
        serde_json::from_value(json!({"containers": [container("c", "lots", "1Gi")]})).unwrap();
    assert!(
        pod_requests(&broken).is_none(),
        "an unreadable amount must not count as zero"
    );
}

#[test]
fn amounts_use_the_resources_unit_and_mark_rounding() {
    for (resource, amount, text) in [
        ("cpu", "1500m", "1500m"),
        ("cpu", "4000m", "4"),
        ("cpu", "100u", "~0m"),
        ("cpu", "-250m", "-250m"),
        ("memory", "1536Mi", "1.5Gi"),
        ("memory", "3670017Ki", "~3.5Gi"),
        ("memory", "100", "100"),
        ("nvidia.com/gpu", "2048", "2048"),
    ] {
        assert_eq!(
            display(resource, Quantity::parse(amount).unwrap()),
            text,
            "{amount}"
        );
    }
}

#[test]
fn only_a_message_in_the_known_form_is_split() {
    let (nodes, reasons) = parse(UNSCHEDULABLE).unwrap();
    let reasons: Vec<_> = reasons
        .iter()
        .map(|item| (item.nodes, item.text.as_str()))
        .collect();
    assert_eq!(nodes, 2);
    assert_eq!(
        reasons,
        [
            (1, "Insufficient cpu"),
            (1, "node(s) had untolerated taint {dedicated: gpu, batch}")
        ]
    );
    for message in [
        "0/3 nodes are available: pod has unbound immediate PersistentVolumeClaims.",
        "0/3 nodes are available: 2 Insufficient cpu, extender said no.",
        "0/3 nodes are available: 9 Insufficient cpu.",
        "0/3 nodes are available: 1 Insufficient cpu. Something else happened.",
        "persistentvolumeclaim \"data\" not found",
        "skip schedule deleting pod: shop/api",
    ] {
        assert!(parse(message).is_none(), "{message}");
    }
}

#[test]
fn capacity_never_claims_more_than_the_amounts_show() {
    let wanted = |cpu: &str, memory: &str| {
        [("cpu", cpu), ("memory", memory)]
            .map(|(name, amount)| (name.to_string(), Quantity::parse(amount).unwrap()))
            .into()
    };
    let nodes = json!([
        {"metadata": {"name": "cpu"}, "status": {"allocatable": {"cpu": "8", "memory": "1Gi", "pods": "1"}}},
        {"metadata": {"name": "memory"}, "spec": {"unschedulable": true}, "status": {"allocatable": {"cpu": "1", "memory": "32Gi", "pods": "1"}}}
    ]);
    let first = |capacity: crate::models::NodeCapacity| capacity.findings[0].clone();
    let none = Some(json!([]));
    assert_eq!(
        first(capacity(nodes.clone(), none.clone(), &wanted("4", "8Gi"))),
        "No single node currently has enough of every requested resource unrequested."
    );
    let some = capacity(nodes.clone(), none, &wanted("1", "8Gi"));
    assert!(some.nodes[0].cordoned && some.nodes[0].name == "memory");
    assert!(first(some).starts_with("1 of 2 nodes currently have enough unrequested. Taints"));
    assert_eq!(
        first(capacity(nodes.clone(), None, &wanted("9", "1Gi"))),
        "No node has enough allocatable cpu. The Pod requests 9."
    );
    let full = json!([running("cpu", "0"), running("memory", "0")]);
    assert_eq!(
        first(capacity(nodes, Some(full), &wanted("1", "1Gi"))),
        "Every node currently holds as many Pods as it allows."
    );

    // An amount that cannot be read is not room.
    let four = wanted("4", "0");
    let unread = json!([running("a", "x"), running("b", "7")]);
    assert_eq!(
        first(capacity(
            json!([node("a", "8"), node("b", "8")]),
            Some(unread),
            &four
        )),
        "Allocatable alone does not rule out every node. How much of it is requested is unknown."
    );
    assert_eq!(
        first(capacity(json!([node("a", "x")]), Some(json!([])), &four)),
        "Some nodes report an allocatable amount that could not be parsed."
    );
}

const QUOTA_REFUSAL: &str = "pods \"api-x\" is forbidden: exceeded quota: compute, requested: pods=1,requests.cpu=500m, used: pods=2,requests.cpu=1800m, limited: pods=9,requests.cpu=2";

fn short_replica_set(observed: i32) -> Value {
    json!({
        "metadata": {"name": "api-rs", "namespace": "shop", "uid": "rs", "ownerReferences": owner("Deployment", "apps/v1", "api", "deploy")},
        "spec": {"replicas": 2, "selector": {"matchLabels": {"app": "api"}}},
        "status": {"replicas": observed, "conditions": [{"type": "ReplicaFailure", "status": "True", "reason": "FailedCreate", "message": QUOTA_REFUSAL}]}
    })
}

#[tokio::test]
async fn a_refused_pod_leads_from_the_deployment_to_the_quota_it_names() {
    let mut other = short_replica_set(0);
    other["metadata"]["ownerReferences"] = owner("Deployment", "apps/v1", "api", "previous");
    let responses = |observed: i32| {
        cluster([
            (
                "/apis/apps/v1/namespaces/shop/deployments/api",
                json!({"metadata": {"name": "api", "uid": "deploy"}, "spec": {"replicas": 2, "selector": {"matchLabels": {"app": "api"}}, "template": {}}, "status": {"replicas": observed}}),
            ),
            (
                "/apis/apps/v1/namespaces/shop/replicasets",
                list(json!([other.clone(), short_replica_set(observed)])),
            ),
            (
                "/api/v1/namespaces/shop/events",
                list(json!([event(
                    "refused",
                    "rs",
                    "FailedCreate",
                    QUOTA_REFUSAL,
                    Value::Null
                )])),
            ),
            (
                "/api/v1/namespaces/shop/resourcequotas/compute",
                json!({"metadata": {"name": "compute"}, "status": {"used": {"requests.cpu": "1900m", "pods": "2"}, "hard": {"requests.cpu": "2", "pods": "9", "services": "1"}}}),
            ),
            (
                "/apis/autoscaling/v2/namespaces/shop/horizontalpodautoscalers",
                list(json!([])),
            ),
        ])
    };
    let diagnosis = run(responses(0), "Deployment", "api", None)
        .await
        .0
        .unwrap();
    let creation = diagnosis.creation.unwrap();
    assert_eq!(creation.controller.uid.as_deref(), Some("rs"));
    assert_eq!(
        (creation.desired, creation.observed, creation.events.len()),
        (2, 0, 1)
    );
    let limits: Vec<_> = creation.quotas[0]
        .limits
        .iter()
        .map(|limit| {
            (
                limit.resource.as_str(),
                limit.used.as_deref(),
                limit.hard.as_deref(),
                limit.refused.as_deref(),
            )
        })
        .collect();
    // Current use from the quota, not the amount the refusal recorded.
    assert_eq!(
        limits,
        [
            ("pods", Some("2"), Some("9"), Some("1")),
            ("requests.cpu", Some("1900m"), Some("2"), Some("500m"))
        ]
    );
    assert_eq!(diagnosis.autoscalers, Some(Vec::new()));

    let recovered = run(responses(2), "Deployment", "api", None)
        .await
        .0
        .unwrap();
    assert!(
        recovered.creation.is_none(),
        "an old refusal must not explain a recovered workload"
    );

    // A rolling update keeps every old Pod while the quota refuses the surge Pod.
    let deployment = "/apis/apps/v1/namespaces/shop/deployments/api";
    let mut surging = responses(0);
    surging.get_mut(deployment).unwrap()["status"] = json!({"replicas": 2, "updatedReplicas": 0});
    let diagnosis = run(surging, "Deployment", "api", None).await.0.unwrap();
    assert_eq!(diagnosis.creation.unwrap().quotas.len(), 1);

    // A finished rollout needs no ReplicaSets, so a denied list leaves no gap.
    let mut finished = responses(2);
    finished.get_mut(deployment).unwrap()["status"] = json!({"replicas": 2, "updatedReplicas": 2});
    finished.remove("/apis/apps/v1/namespaces/shop/replicasets");
    let diagnosis = run(finished, "Deployment", "api", None).await.0.unwrap();
    assert!(diagnosis.creation.is_none() && diagnosis.gaps.is_empty());
}

#[test]
fn quota_names_come_only_from_quota_admission_text() {
    assert_eq!(quota_refusal(QUOTA_REFUSAL).unwrap().0, "compute");
    let (name, refused) = quota_refusal(
        "pods \"x\" is forbidden: failed quota: mem: must specify limits.memory for: c",
    )
    .unwrap();
    assert!(name == "mem" && refused.is_empty());
    for message in [
        "pods \"x\" is forbidden: violates PodSecurity \"restricted:latest\"",
        "exceeded quota: ../secrets/x, requested: pods=1, used: pods=1, limited: pods=1",
        "exceeded quota: compute",
    ] {
        assert!(quota_refusal(message).is_none(), "{message}");
    }
}

fn job(failed: i32) -> Value {
    json!({
        "metadata": {"name": "nightly-1", "namespace": "shop", "uid": "job", "ownerReferences": owner("CronJob", "batch/v1", "nightly", "cron")},
        "spec": {"backoffLimit": 2, "completions": 1, "parallelism": 1, "selector": {"matchLabels": {"batch.kubernetes.io/controller-uid": "job"}}, "template": {}},
        "status": {"failed": failed, "conditions": [
            {"type": "FailureTarget", "status": "True", "reason": "BackoffLimitExceeded"},
            {"type": "Failed", "status": "True", "reason": "BackoffLimitExceeded", "message": "Job has reached the specified backoff limit"}
        ]}
    })
}

fn failed_pod(name: &str, uid: &str, created: &str, code: i32) -> Value {
    json!({
        "metadata": {"name": name, "uid": name, "creationTimestamp": created, "ownerReferences": owner("Job", "batch/v1", "nightly-1", uid)},
        "status": {"phase": "Failed", "containerStatuses": [
            {"name": "sidecar", "image": "", "imageID": "", "ready": false, "restartCount": 0, "state": {"terminated": {"exitCode": 0}}},
            {"name": "dump", "image": "", "imageID": "", "ready": false, "restartCount": 0, "state": {"terminated": {"exitCode": code, "reason": "OOMKilled"}}}
        ]}
    })
}

#[tokio::test]
async fn a_failed_job_names_the_failing_container_and_counts_deleted_pods_as_a_gap() {
    let responses = cluster([
        ("/apis/batch/v1/namespaces/shop/jobs/nightly-1", job(3)),
        (
            "/api/v1/namespaces/shop/pods",
            list(json!([
                failed_pod("first", "job", "2026-12-01T01:00:00Z", 1),
                failed_pod("second", "job", "2026-12-01T02:00:00Z", 137),
                failed_pod("stranger", "another", "2026-12-01T03:00:00Z", 2),
            ])),
        ),
    ]);
    let (result, seen) = run(responses, "Job", "nightly-1", None).await;
    let diagnosis = result.unwrap();
    let job = diagnosis.job.unwrap();
    assert_eq!(job.state, JobState::Failed);
    assert_eq!(
        job.condition.unwrap().message.as_deref(),
        Some("Job has reached the specified backoff limit")
    );
    let failures: Vec<_> = job
        .failed_pods
        .iter()
        .flat_map(|pod| {
            pod.containers
                .iter()
                .map(|item| (pod.object.name.as_str(), item.name.as_str(), item.exit_code))
        })
        .collect();
    assert_eq!(failures, [("second", "dump", 137), ("first", "dump", 1)]);
    assert_eq!(diagnosis.gaps.len(), 1);
    assert!(
        diagnosis.gaps[0]
            .message
            .starts_with("1 of 3 failed Pods no longer exist")
    );
    assert!(diagnosis.creation.is_none() && !seen.iter().any(|uri| uri.contains("/events")));
}

#[tokio::test]
async fn cron_runs_match_jobs_by_owner_uid_newest_first() {
    let run_of = |name: &str, cron: &str, created: &str, status: Value| json!({"metadata": {"name": name, "uid": name, "creationTimestamp": created, "ownerReferences": owner("CronJob", "batch/v1", "nightly", cron)}, "status": status});
    let cron = json!({"metadata": {"name": "nightly", "uid": "cron"}, "spec": {"schedule": "0 1 * * *", "jobTemplate": {}}, "status": {"lastScheduleTime": "2026-12-02T01:00:00Z"}});
    let path = "/apis/batch/v1/namespaces/shop/cronjobs/nightly";
    let jobs = "/apis/batch/v1/namespaces/shop/jobs";
    let done = json!({"completionTime": "2026-12-01T01:05:00Z", "conditions": [{"type": "Complete", "status": "True"}]});
    let failed = json!({"failed": 1, "conditions": [{"type": "Failed", "status": "True", "reason": "DeadlineExceeded", "lastTransitionTime": "2026-12-02T01:30:00Z"}]});
    let responses = cluster([
        (path, cron.clone()),
        (
            jobs,
            list(json!([
                run_of("nightly-1", "cron", "2026-12-01T01:00:00Z", done),
                run_of("nightly-2", "cron", "2026-12-02T01:00:00Z", failed),
                run_of(
                    "nightly-9",
                    "previous-cron",
                    "2026-12-03T01:00:00Z",
                    json!({})
                ),
            ])),
        ),
    ]);
    let runs = run(responses, "CronJob", "nightly", None)
        .await
        .0
        .unwrap()
        .cron_job
        .unwrap();
    let rows: Vec<_> = runs
        .runs
        .iter()
        .map(|run| {
            (
                run.object.name.as_str(),
                run.state,
                run.reason.as_deref(),
                run.finished_at.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            (
                "nightly-2",
                JobState::Failed,
                Some("DeadlineExceeded"),
                Some("2026-12-02T01:30:00+00:00")
            ),
            (
                "nightly-1",
                JobState::Complete,
                None,
                Some("2026-12-01T01:05:00+00:00")
            ),
        ]
    );

    let pruned = run(
        cluster([(path, cron), (jobs, list(json!([])))]),
        "CronJob",
        "nightly",
        None,
    )
    .await;
    assert_eq!(pruned.0.unwrap().gaps[0].reason, DeliveryGapReason::Missing);
}

#[tokio::test]
async fn a_succeeded_retry_and_a_stopped_sidecar_are_not_failed_pods() {
    let status = |name: &str, state: Value| json!({"name": name, "image": "", "imageID": "", "ready": false, "restartCount": 0, "state": state});
    let ended = |code: i32| json!({"terminated": {"exitCode": code}});
    let pod = |name: &str, phase: &str, proxy: Value, code: i32| {
        json!({
            "metadata": {"name": name, "uid": name, "ownerReferences": owner("Job", "batch/v1", "nightly-1", "job")},
            "spec": {"initContainers": [{"name": "proxy", "restartPolicy": "Always"}], "containers": [{"name": "dump"}]},
            "status": {"phase": phase, "initContainerStatuses": [proxy], "containerStatuses": [status("dump", ended(code))]}
        })
    };
    let mut crashing = status("proxy", json!({"waiting": {"reason": "CrashLoopBackOff"}}));
    crashing["lastState"] = ended(2);
    let responses = cluster([
        ("/apis/batch/v1/namespaces/shop/jobs/nightly-1", job(1)),
        (
            "/api/v1/namespaces/shop/pods",
            list(json!([
                pod("retried", "Succeeded", status("proxy", ended(143)), 0),
                pod("failed", "Failed", status("proxy", ended(137)), 1),
                pod("blocked", "Pending", crashing, 0),
            ])),
        ),
    ]);
    let diagnosis = run(responses, "Job", "nightly-1", None).await.0.unwrap();
    let failures: Vec<_> = diagnosis
        .job
        .unwrap()
        .failed_pods
        .into_iter()
        .flat_map(|pod| {
            let name = pod.object.name;
            pod.containers
                .into_iter()
                .map(move |item| (name.clone(), item.name))
        })
        .collect();
    let expected = [("failed", "dump"), ("blocked", "proxy")];
    assert_eq!(
        failures,
        expected.map(|(pod, container)| (pod.to_string(), container.to_string()))
    );
}
