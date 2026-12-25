use super::*;
use crate::commands::FixedClusterAccess;
use crate::models::{
    CapacityFindingKind as Kind, CapacityProviderState as State, NodeObstacleKind as Obstacle,
};
use http::{Request, Response, StatusCode};
use kube::Client;
use kube::client::Body;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Responses by path. A path that is not listed answers 403, like a missing grant. Null is a 404.
type Cluster = BTreeMap<&'static str, Value>;

const POD: &str = "/api/v1/namespaces/shop/pods/api-3";
const PODS: &str = "/api/v1/namespaces/shop/pods";
const DEPLOYMENT: &str = "/apis/apps/v1/namespaces/shop/deployments/api";
const REPLICA_SETS: &str = "/apis/apps/v1/namespaces/shop/replicasets";
const EVENTS: &str = "/api/v1/namespaces/shop/events";
const METRICS: &str = "/apis/metrics.k8s.io/v1beta1/namespaces/shop/pods";
const AUTOSCALERS: &str = "/apis/autoscaling/v2/namespaces/shop/horizontalpodautoscalers";
const QUOTAS: &str = "/api/v1/namespaces/shop/resourcequotas";
const NODES: &str = "/api/v1/nodes";
const UNSCHEDULABLE: &str =
    "0/1 nodes are available: 1 node(s) didn't match Pod's node affinity/selector.";

async fn run(cluster: Cluster, kind: &str, name: &str) -> Result<CapacityChain, AppError> {
    let service = tower::service_fn(move |request: Request<Body>| {
        assert_eq!(request.method(), http::Method::GET);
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
    FixedClusterAccess::new(Client::new(service, "default"))
        .scope()
        .run(async {
            let client = ClusterAccess::resolve(None)?.read_client("test").await?;
            let mut reads = Reads {
                client,
                cluster: "test".into(),
                namespace: "shop".into(),
                gaps: Vec::new(),
            };
            Box::pin(chain(&mut reads, kind, name, None)).await
        })
        .await
}

fn list(items: Value) -> Value {
    json!({"apiVersion": "v1", "kind": "List", "metadata": {}, "items": items})
}

fn owner(kind: &str, name: &str, uid: &str) -> Value {
    json!([{"apiVersion": "apps/v1", "kind": kind, "name": name, "uid": uid, "controller": true}])
}

fn containers() -> Value {
    json!([{"name": "api", "resources": {"requests": {"cpu": "500m"}}}])
}

fn running(name: &str) -> Value {
    json!({
        "metadata": {"name": name, "namespace": "shop", "uid": name},
        "spec": {"nodeName": "a", "containers": containers()},
        "status": {"phase": "Running"}
    })
}

fn waiting_pod() -> Value {
    json!({
        "metadata": {"name": "api-3", "namespace": "shop", "uid": "pod", "ownerReferences": owner("ReplicaSet", "api-rs", "rs")},
        "spec": {"containers": containers(), "nodeSelector": {"disk": "ssd"}},
        "status": {"phase": "Pending", "conditions": [{"type": "PodScheduled", "status": "False", "reason": "Unschedulable", "message": UNSCHEDULABLE}]}
    })
}

fn deployment(replicas: i32, updated: i32) -> Value {
    json!({
        "metadata": {"name": "api", "namespace": "shop", "uid": "deploy"},
        "spec": {"replicas": replicas, "selector": {"matchLabels": {"app": "api"}}, "template": {"spec": {"containers": containers()}}},
        "status": {"updatedReplicas": updated}
    })
}

fn sample(name: &str, usage: Value) -> Value {
    json!({"metadata": {"name": name}, "timestamp": "2026-12-01T10:00:00Z", "containers": [{"name": "api", "usage": usage}]})
}

fn autoscaler(status: Value) -> Value {
    list(json!([{
        "metadata": {"name": "api"},
        "spec": {"maxReplicas": 5, "scaleTargetRef": {"apiVersion": "apps/v1", "kind": "Deployment", "name": "api"},
            "metrics": [{"type": "Resource", "resource": {"name": "cpu", "target": {"type": "Utilization", "averageUtilization": 80}}}]},
        "status": status
    }]))
}

fn quota(used: &str, hard: &str, scopes: Value) -> Value {
    json!({
        "metadata": {"name": "compute"}, "spec": {"scopes": scopes},
        "status": {"hard": {"requests.cpu": hard}, "used": {"requests.cpu": used}}
    })
}

fn node(name: &str, labels: Value, spec: Value) -> Value {
    json!({"metadata": {"name": name, "labels": labels}, "spec": spec, "status": {"allocatable": {"cpu": "4", "pods": "10"}}})
}

fn groups(served: &[(&str, &str)]) -> Value {
    let groups: Vec<_> = served
        .iter()
        .map(|(group, version)| {
            let version = json!({"groupVersion": format!("{group}/{version}"), "version": version});
            json!({"name": group, "versions": [version], "preferredVersion": version})
        })
        .collect();
    json!({"kind": "APIGroupList", "apiVersion": "v1", "groups": groups})
}

fn served(group_version: &str, kinds: &[(&str, &str, bool)]) -> Value {
    let resources: Vec<_> = kinds
        .iter()
        .map(|(kind, plural, namespaced)| {
            json!({"name": plural, "singularName": "", "namespaced": namespaced, "kind": kind, "verbs": ["get", "list"]})
        })
        .collect();
    json!({"kind": "APIResourceList", "apiVersion": "v1", "groupVersion": group_version, "resources": resources})
}

/// A Deployment that has its Pods, metrics, quota and nodes in order.
fn healthy() -> Cluster {
    let usage = json!({"cpu": "100m", "memory": "64Mi"});
    Cluster::from([
        (DEPLOYMENT, deployment(2, 2)),
        (PODS, list(json!([running("api-1"), running("api-2")]))),
        (
            METRICS,
            list(json!([
                sample("api-1", usage.clone()),
                sample("api-2", usage)
            ])),
        ),
        (
            AUTOSCALERS,
            autoscaler(json!({
                "currentReplicas": 2, "desiredReplicas": 2,
                "conditions": [{"type": "ScalingActive", "status": "True", "reason": "ValidMetricFound"}],
                "currentMetrics": [{"type": "Resource", "resource": {"name": "cpu", "current": {"averageUtilization": 20}}}]
            })),
        ),
        (QUOTAS, list(json!([quota("1", "2", json!([]))]))),
        (
            "/api/v1/namespaces/shop/limitranges",
            list(json!([{
                "metadata": {"name": "defaults"},
                "spec": {"limits": [{"type": "Container", "max": {"cpu": "2"}, "defaultRequest": {"memory": "64Mi"}}]}
            }])),
        ),
        (NODES, list(json!([node("a", json!({}), json!({}))]))),
        (
            "/api/v1/pods",
            list(json!([running("api-1"), running("api-2")])),
        ),
        (EVENTS, list(json!([]))),
        ("/apis", groups(&[])),
    ])
}

/// Three replicas wanted, two created, and the third refused by `failure`.
fn short_of_one(failure: Value) -> Cluster {
    let mut cluster = healthy();
    cluster.insert(DEPLOYMENT, deployment(3, 2));
    cluster.insert(
        REPLICA_SETS,
        list(json!([{
            "metadata": {"name": "api-rs", "uid": "rs", "ownerReferences": owner("Deployment", "api", "deploy")},
            "spec": {"replicas": 3, "selector": {"matchLabels": {"app": "api"}}},
            "status": {"replicas": 2, "conditions": failure}
        }])),
    );
    cluster.insert(QUOTAS, list(json!([quota("1", "1", json!([]))])));
    cluster
}

/// The third Pod exists and waits for a node with a label that no node has.
fn unschedulable() -> Cluster {
    let mut cluster = healthy();
    cluster.insert(DEPLOYMENT, deployment(3, 3));
    cluster.insert(POD, waiting_pod());
    cluster.insert(
        PODS,
        list(json!([running("api-1"), running("api-2"), waiting_pod()])),
    );
    cluster.insert(
        "/apis/apps/v1/namespaces/shop/replicasets/api-rs",
        json!({"apiVersion": "meta.k8s.io/v1", "kind": "PartialObjectMetadata", "metadata": {"name": "api-rs", "uid": "rs", "ownerReferences": owner("Deployment", "api", "deploy")}}),
    );
    cluster.insert(
        EVENTS,
        list(json!([{
            "metadata": {"name": "event", "namespace": "shop"}, "reason": "FailedScheduling", "message": UNSCHEDULABLE,
            "involvedObject": {"uid": "pod"}, "eventTime": "2026-12-01T10:00:00.000000Z", "reportingComponent": "default-scheduler"
        }])),
    );
    cluster
}

fn findings(chain: &CapacityChain) -> Vec<(Kind, &str)> {
    let found = chain.findings.iter();
    found
        .map(|item| (item.kind, item.summary.as_str()))
        .collect()
}

fn gaps(chain: &CapacityChain) -> Vec<(DeliveryGapReason, &str)> {
    let gaps = chain.gaps.iter();
    gaps.map(|gap| (gap.reason, gap.message.as_str())).collect()
}

#[tokio::test]
async fn a_workload_with_its_pods_has_no_finding_and_keeps_use_apart_from_requests() {
    let chain = run(healthy(), "Deployment", "api").await.unwrap();
    assert_eq!(findings(&chain), []);
    assert_eq!(gaps(&chain), []);
    let measured = chain.measured.unwrap();
    let amounts: Vec<_> = measured
        .amounts
        .iter()
        .map(|row| {
            (
                row.resource.as_str(),
                row.used.as_str(),
                row.requested.as_deref(),
            )
        })
        .collect();
    // Memory is used but not requested, which is not a request of zero.
    assert_eq!(
        amounts,
        [("cpu", "200m", Some("1")), ("memory", "128Mi", None)]
    );
    let limit = &chain.quotas.unwrap()[0].limits[0];
    assert_eq!(
        (limit.per_pod.as_deref(), limit.short),
        (Some("500m"), false)
    );
    let ranges = chain.limit_ranges.unwrap();
    let ranges: Vec<_> = ranges[0]
        .limits
        .iter()
        .map(|row| {
            (
                row.resource.as_str(),
                row.max.as_deref(),
                row.default_request.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        ranges,
        [("cpu", Some("2"), None), ("memory", None, Some("64Mi"))]
    );
}

#[tokio::test]
async fn an_exhausted_quota_is_the_only_finding_with_or_without_a_refusal() {
    let failure = json!([{
        "type": "ReplicaFailure", "status": "True", "reason": "FailedCreate",
        "message": "pods \"api-x\" is forbidden: exceeded quota: compute, requested: requests.cpu=500m, used: requests.cpu=1, limited: requests.cpu=1"
    }]);
    let mut refused = short_of_one(failure);
    refused.insert(
        "/api/v1/namespaces/shop/resourcequotas/compute",
        quota("1", "1", json!([])),
    );
    let chain = run(refused, "Deployment", "api").await.unwrap();
    assert_eq!(
        findings(&chain),
        [(
            Kind::QuotaExhausted,
            "ResourceQuota compute refused a Pod. It asked for requests.cpu 500m, and 0 is left."
        )]
    );

    let expired = run(short_of_one(json!([])), "Deployment", "api")
        .await
        .unwrap();
    assert!(expired.creation.is_none());
    assert_eq!(
        findings(&expired),
        [(
            Kind::QuotaExhausted,
            "ResourceQuota compute has 0 of requests.cpu left, and one more Pod adds 500m."
        )]
    );

    // A quota for BestEffort Pods does not count this one.
    let mut scoped = short_of_one(json!([]));
    let quotas = json!([quota("1", "1", json!(["BestEffort"]))]);
    scoped.insert(QUOTAS, list(quotas));
    let scoped = run(scoped, "Deployment", "api").await.unwrap();
    assert_eq!(findings(&scoped), []);
}

#[tokio::test]
async fn a_missing_metric_is_the_only_finding_and_never_a_zero() {
    let mut cluster = healthy();
    cluster.insert(METRICS, Value::Null);
    // `currentReplicas` is absent too, which must not read as a wish for more Pods.
    cluster.insert(
        AUTOSCALERS,
        autoscaler(json!({
            "desiredReplicas": 2,
            "conditions": [{"type": "ScalingActive", "status": "False", "reason": "FailedGetResourceMetric", "message": "no metrics"}]
        })),
    );
    cluster.insert(QUOTAS, list(json!([quota("1", "1", json!([]))])));
    let chain = run(cluster, "Deployment", "api").await.unwrap();
    assert_eq!(
        findings(&chain),
        [(
            Kind::MissingMetric,
            "HorizontalPodAutoscaler api has no value for cpu, so it cannot scale on it."
        )]
    );
    assert_eq!(chain.measured, None);
    assert_eq!(
        gaps(&chain),
        [(
            DeliveryGapReason::Missing,
            "Measured use: the metrics API is not installed."
        )]
    );
}

#[tokio::test]
async fn an_unsatisfied_constraint_is_the_only_finding_and_the_scheduler_is_quoted() {
    let chain = run(unschedulable(), "Pod", "api-3").await.unwrap();
    assert_eq!(
        findings(&chain),
        [(
            Kind::UnsatisfiedConstraint,
            "The only node does not meet the node selector disk=ssd."
        )]
    );
    let owners: Vec<_> = chain.owners.iter().map(|item| item.kind.as_str()).collect();
    assert_eq!(owners, ["ReplicaSet", "Deployment"]);
    let pods = chain.pods.unwrap();
    assert_eq!((pods.desired, pods.running, pods.waiting), (Some(3), 2, 1));
    assert_eq!(chain.pending.unwrap().events[0].message, UNSCHEDULABLE);
}

#[tokio::test]
async fn a_denied_namespace_leaves_gaps_and_no_finding() {
    let only_pod = Cluster::from([(POD, waiting_pod())]);
    let chain = run(only_pod, "Pod", "api-3").await.unwrap();
    assert_eq!(findings(&chain), []);
    assert!(chain.pods.is_none() && chain.measured.is_none() && chain.autoscalers.is_none());
    assert!(chain.quotas.is_none() && chain.limit_ranges.is_none() && chain.nodes.is_none());
    let states: Vec<_> = chain.providers.iter().map(|item| item.state).collect();
    assert_eq!(states, [State::Unreadable, State::Unreadable]);
    assert_ne!(chain.gaps.len(), 0);
    for (reason, message) in gaps(&chain) {
        assert_eq!(reason, DeliveryGapReason::Denied, "{message}");
    }

    let error = run(Cluster::new(), "Pod", "api-3").await.unwrap_err();
    assert_eq!(error.kind, AppErrorKind::Forbidden);
}

#[tokio::test]
async fn a_partial_sample_leaves_its_pod_out_of_use_and_requests() {
    let mut cluster = healthy();
    let samples = json!([
        sample("api-1", json!({"cpu": "100m", "memory": "64Mi"})),
        sample("api-2", json!({"cpu": "100m"}))
    ]);
    cluster.insert(METRICS, list(samples));
    let chain = run(cluster, "Deployment", "api").await.unwrap();
    let measured = chain.measured.as_ref().unwrap();
    assert_eq!(measured.pods, 1);
    assert_eq!(measured.amounts[0].used, "100m");
    assert_eq!(measured.amounts[0].requested.as_deref(), Some("500m"));
    assert_eq!(
        gaps(&chain),
        [(
            DeliveryGapReason::Missing,
            "Measured use: the metrics API has no sample of 1 of the 2 running Pods."
        )]
    );
}

#[tokio::test]
async fn nodes_name_each_constraint_that_the_pod_misses() {
    let taint = |key: &str, effect: &str| json!([{"key": key, "value": "yes", "effect": effect}]);
    let zone = |zone: &str| json!({"zone": zone});
    let mut nodes = vec![
        node(
            "cordoned",
            zone("a"),
            json!({"unschedulable": true, "taints": [{"key": "node.kubernetes.io/unschedulable", "effect": "NoSchedule"}]}),
        ),
        node("other-zone", zone("b"), json!({})),
        node(
            "tainted",
            zone("a"),
            json!({"taints": taint("gpu", "NoSchedule")}),
        ),
        node(
            "tolerated",
            zone("a"),
            json!({"taints": taint("dedicated", "NoExecute")}),
        ),
        node(
            "preferred",
            zone("a"),
            json!({"taints": taint("gpu", "PreferNoSchedule")}),
        ),
    ];
    let mut pod = waiting_pod();
    pod["spec"] = json!({
        "containers": containers(),
        "tolerations": [{"key": "dedicated", "operator": "Exists"}],
        "affinity": {"nodeAffinity": {"requiredDuringSchedulingIgnoredDuringExecution": {"nodeSelectorTerms": [
            {"matchExpressions": [{"key": "zone", "operator": "In", "values": ["a"]}]}
        ]}}}
    });
    let mut cluster = unschedulable();
    cluster.insert(POD, pod);
    cluster.insert(NODES, list(json!(nodes)));
    let chain = run(cluster.clone(), "Pod", "api-3").await.unwrap();
    // Two nodes meet every constraint, so nothing is claimed about the cluster as a whole.
    assert_eq!(findings(&chain), []);
    let rows = chain.nodes.unwrap().nodes;
    let obstacles: BTreeMap<_, Vec<_>> = rows
        .iter()
        .map(|row| {
            let kinds = row.obstacles.iter().map(|item| item.kind);
            (row.name.as_str(), kinds.collect())
        })
        .collect();
    assert_eq!(
        obstacles,
        BTreeMap::from([
            ("cordoned", vec![Obstacle::Cordoned]),
            ("other-zone", vec![Obstacle::NodeAffinity]),
            ("preferred", vec![]),
            ("tainted", vec![Obstacle::Taint]),
            ("tolerated", vec![]),
        ])
    );

    nodes.truncate(3);
    cluster.insert(NODES, list(json!(nodes)));
    let chain = run(cluster, "Pod", "api-3").await.unwrap();
    assert_eq!(
        findings(&chain),
        [(
            Kind::UnsatisfiedConstraint,
            "Every node either misses a declared constraint or has too little left."
        )]
    );
}

#[tokio::test]
async fn a_provider_is_read_not_installed_or_unreadable_and_trigger_metadata_stays_out() {
    let mut cluster = healthy();
    cluster.insert("/apis", groups(&[("keda.sh", "v1alpha1")]));
    cluster.insert(
        "/apis/keda.sh/v1alpha1",
        served(
            "keda.sh/v1alpha1",
            &[("ScaledObject", "scaledobjects", true)],
        ),
    );
    let scaled = |name: &str, target: &str| {
        json!({
            "metadata": {"name": name, "namespace": "shop"},
            "spec": {"scaleTargetRef": {"name": target}, "maxReplicaCount": 9,
                "triggers": [{"type": "rabbitmq", "metadata": {"host": "amqp://user:hunter2@queue"}}]},
            "status": {"conditions": [
                {"type": "Ready", "status": "True"},
                {"type": "Fallback", "status": "True", "reason": "FallbackExists"}
            ]}
        })
    };
    cluster.insert(
        "/apis/keda.sh/v1alpha1/namespaces/shop/scaledobjects",
        list(json!([scaled("api", "api"), scaled("other", "worker")])),
    );
    let chain = run(cluster, "Deployment", "api").await.unwrap();
    assert!(!serde_json::to_string(&chain).unwrap().contains("hunter2"));
    let states: Vec<_> = chain.providers.iter().map(|item| item.state).collect();
    assert_eq!(states, [State::Read, State::NotInstalled]);
    let objects = &chain.providers[0].objects;
    assert_eq!(
        objects.len(),
        1,
        "another workload's ScaledObject is left out"
    );
    let facts: Vec<_> = objects[0]
        .facts
        .iter()
        .map(|fact| fact.value.as_str())
        .collect();
    assert_eq!(facts, ["0 to 9 allowed", "rabbitmq"]);
    let conditions: Vec<_> = objects[0]
        .conditions
        .iter()
        .map(|item| item.condition_type.as_str())
        .collect();
    assert_eq!(conditions, ["Fallback"]);

    let mut denied = healthy();
    denied.insert("/apis", groups(&[("karpenter.sh", "v1")]));
    denied.insert(
        "/apis/karpenter.sh/v1",
        served("karpenter.sh/v1", &[("NodePool", "nodepools", false)]),
    );
    let chain = run(denied, "Deployment", "api").await.unwrap();
    let states: Vec<_> = chain.providers.iter().map(|item| item.state).collect();
    assert_eq!(states, [State::NotInstalled, State::Unreadable]);
    assert_eq!(
        gaps(&chain),
        [(
            DeliveryGapReason::Denied,
            "Karpenter NodePools: you have no permission."
        )]
    );
}
