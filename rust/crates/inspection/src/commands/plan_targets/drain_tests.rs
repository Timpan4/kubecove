use super::super::bulk::tests::{Seen, failure, merged, preview};
use super::*;
use crate::models::{PlanKind, PlanPreview};
use http::Method;

fn pod(name: &str, change: impl FnOnce(&mut Value)) -> Value {
    let mut pod = json!({
        "apiVersion": "v1", "kind": "Pod",
        "metadata": {
            "name": name, "namespace": "shop", "uid": format!("uid-{name}"),
            "resourceVersion": "3", "labels": { "app": "api" },
            "ownerReferences": [{
                "apiVersion": "apps/v1", "kind": "ReplicaSet", "name": "api-1", "uid": "uid-rs",
                "controller": true
            }]
        },
        "spec": { "nodeName": "worker-1", "containers": [] },
        "status": {
            "phase": "Running", "conditions": [{ "type": "Ready", "status": "True" }]
        }
    });
    change(&mut pod);
    pod
}

fn budget(name: &str, allowed: i32, change: impl FnOnce(&mut Value)) -> Value {
    let mut budget = json!({
        "apiVersion": "policy/v1", "kind": "PodDisruptionBudget",
        "metadata": { "name": name, "namespace": "shop", "uid": format!("uid-{name}"), "generation": 2 },
        "spec": { "minAvailable": 2, "selector": { "matchLabels": { "app": "api" } } },
        "status": {
            "disruptionsAllowed": allowed, "currentHealthy": 2, "desiredHealthy": 2,
            "expectedPods": 3, "observedGeneration": 2
        }
    });
    change(&mut budget);
    budget
}

fn decide(pod: Value, budgets: &[Value], options: &NodeDrainOptions) -> Decision {
    let pod: Pod = serde_json::from_value(pod).unwrap();
    let budgets: Vec<PodDisruptionBudget> = budgets
        .iter()
        .map(|budget| serde_json::from_value(budget.clone()).unwrap())
        .collect();
    classify(&pod, Some(&budgets), options)
}

fn unready(pod: &mut Value) {
    pod["status"]["conditions"][0]["status"] = json!("False");
}

#[test]
fn pods_that_an_eviction_cannot_or_need_not_move_are_left_alone() {
    let daemon =
        |pod: &mut Value| pod["metadata"]["ownerReferences"][0]["kind"] = json!("DaemonSet");
    let ignore = NodeDrainOptions {
        ignore_daemon_sets: true,
        ..Default::default()
    };
    for pod in [
        // A static Pod is controlled by its Node, so it must not count as a managed Pod.
        pod("static", |pod| {
            pod["metadata"]["annotations"] = json!({ "kubernetes.io/config.mirror": "hash" });
        }),
        pod("stopping", |pod| {
            pod["metadata"]["deletionTimestamp"] = json!("2026-12-24T10:00:00Z");
        }),
        pod("done", |pod| pod["status"]["phase"] = json!("Succeeded")),
        pod("agent", daemon),
    ] {
        let decision = decide(pod, &[budget("api", 0, |_| {})], &ignore);
        assert!(matches!(decision, Decision::Leave(_)), "{decision:?}");
    }
    let decision = decide(pod("agent", daemon), &[], &NodeDrainOptions::default());
    assert!(matches!(decision, Decision::Block(_)), "{decision:?}");
}

#[test]
fn data_loss_and_unmanaged_pods_need_their_own_option() {
    let risky = || {
        pod("single", |pod| {
            pod["metadata"]["ownerReferences"] = json!([]);
            pod["spec"]["volumes"] = json!([{ "name": "cache", "emptyDir": {} }]);
        })
    };
    let options = |data, unmanaged| NodeDrainOptions {
        delete_empty_dir_data: data,
        evict_unmanaged: unmanaged,
        ..Default::default()
    };
    for (data, unmanaged) in [(false, false), (true, false), (false, true)] {
        let Decision::Block(reason) = decide(risky(), &[], &options(data, unmanaged)) else {
            panic!("data {data}, unmanaged {unmanaged} must block");
        };
        assert_eq!(reason.contains("emptyDir"), !data, "{reason}");
        assert_eq!(reason.contains("controller"), !unmanaged, "{reason}");
    }
    let Decision::Evict { notices, .. } = decide(risky(), &[], &options(true, true)) else {
        panic!("both options allow it");
    };
    let notices = notices.join(" ");
    assert!(notices.contains("cache") && notices.contains("controller"));
}

#[test]
fn a_budget_blocks_what_the_eviction_api_would_refuse() {
    let options = NodeDrainOptions::default();
    let healthy = || pod("api", |_| {});
    for budgets in [
        vec![budget("api", 0, |_| {})],
        vec![budget("api", 1, |_| {}), budget("second", 1, |_| {})],
        // An empty selector matches every Pod in the namespace.
        vec![budget("api", 0, |budget| {
            budget["spec"]["selector"] = json!({});
        })],
        vec![budget("api", 1, |budget| {
            budget["status"]["observedGeneration"] = json!(1);
        })],
        vec![budget("api", 1, |budget| {
            budget.as_object_mut().unwrap().remove("status");
        })],
    ] {
        let decision = decide(healthy(), &budgets, &options);
        assert!(matches!(decision, Decision::Block(_)), "{decision:?}");
    }
    for budgets in [
        vec![budget("api", 0, |budget| {
            budget["metadata"]["namespace"] = json!("other");
        })],
        vec![budget("api", 0, |budget| {
            budget["spec"].as_object_mut().unwrap().remove("selector");
        })],
        vec![budget("api", 0, |budget| {
            budget["spec"]["selector"] = json!({ "matchLabels": { "app": "web" } });
        })],
    ] {
        let decision = decide(healthy(), &budgets, &options);
        assert!(
            matches!(decision, Decision::Evict { budget: None, .. }),
            "{decision:?}"
        );
    }
    let decision = decide(healthy(), &[budget("api", 1, |_| {})], &options);
    assert!(
        matches!(
            decision,
            Decision::Evict {
                budget: Some(0),
                ..
            }
        ),
        "{decision:?}"
    );
}

#[test]
fn unready_pods_follow_the_unhealthy_eviction_policy() {
    let policy = |policy: &str, healthy: i32| {
        budget("api", 0, |budget| {
            budget["spec"]["unhealthyPodEvictionPolicy"] = json!(policy);
            budget["status"]["currentHealthy"] = json!(healthy);
        })
    };
    for (budget, evicts) in [
        (policy("IfHealthyBudget", 2), true),
        (policy("IfHealthyBudget", 1), false),
        (policy("AlwaysAllow", 0), true),
        (policy("FutureRule", 2), false),
    ] {
        let decision = decide(
            pod("api", unready),
            std::slice::from_ref(&budget),
            &NodeDrainOptions::default(),
        );
        assert_eq!(
            matches!(decision, Decision::Evict { .. }),
            evicts,
            "{budget} {decision:?}"
        );
    }
    let pending = pod("api", |pod| {
        unready(pod);
        pod["status"]["phase"] = json!("Pending");
    });
    let decision = decide(
        pending,
        &[policy("IfHealthyBudget", 0)],
        &NodeDrainOptions::default(),
    );
    assert!(matches!(decision, Decision::Evict { .. }), "{decision:?}");
}

/// A cluster with one Node, its Pods and one answer for the budget list.
async fn drain(
    cordoned: bool,
    pods: Vec<Value>,
    budgets: impl Fn(&Seen) -> (u16, Value),
) -> (Result<PlanPreview, AppError>, Vec<Seen>) {
    let node = json!({
        "apiVersion": "v1", "kind": "Node",
        "metadata": { "name": "worker-1", "uid": "uid-node", "resourceVersion": "9" },
        "spec": if cordoned { json!({ "unschedulable": true }) } else { json!({}) }
    });
    // A real list gives its items no apiVersion and kind.
    let items: Vec<Value> = pods
        .into_iter()
        .map(|mut pod| {
            let fields = pod.as_object_mut().unwrap();
            fields.remove("apiVersion");
            fields.remove("kind");
            pod
        })
        .collect();
    preview(
        PlanKind::NodeDrain,
        |request| {
            let path = request.path.as_str();
            if path.contains("/nodes/worker-1") {
                let body = if request.method == Method::PATCH {
                    merged(node.clone(), &request.body)
                } else {
                    node.clone()
                };
                (200, body)
            } else if path.contains("/eviction") {
                let status = json!({ "kind": "Status", "apiVersion": "v1", "status": "Success" });
                (201, status)
            } else if path.contains("/poddisruptionbudgets") {
                budgets(request)
            } else if path.contains("/namespaces/shop/pods/") {
                let mut pod = items
                    .iter()
                    .find(|pod| {
                        let name = pod["metadata"]["name"].as_str().unwrap();
                        path.contains(&format!("/pods/{name}"))
                    })
                    .unwrap()
                    .clone();
                pod["apiVersion"] = json!("v1");
                pod["kind"] = json!("Pod");
                (200, pod)
            } else {
                assert!(path.contains("spec.nodeName%3Dworker-1"), "{path}");
                (200, list("PodList", "v1", items.clone(), ""))
            }
        },
        async |reviewer: &mut PlanReviewer| {
            review(
                reviewer,
                "worker-1",
                "uid-node",
                &NodeDrainOptions::default(),
            )
            .await
        },
    )
    .await
}

fn list(kind: &str, api_version: &str, items: Vec<Value>, token: &str) -> Value {
    json!({
        "kind": kind, "apiVersion": api_version,
        "metadata": { "resourceVersion": "11", "continue": token }, "items": items
    })
}

fn budget_list(items: Vec<Value>, token: &str) -> Value {
    list("PodDisruptionBudgetList", "policy/v1", items, token)
}

#[tokio::test]
async fn a_drain_cordons_first_and_never_deletes() {
    let pods = vec![pod("b", |_| {}), pod("a", |_| {})];
    let (result, seen) = drain(false, pods, |_| {
        (200, budget_list(vec![budget("api", 1, |_| {})], ""))
    })
    .await;
    let preview = result.unwrap();
    assert!(preview.review_id.is_some(), "{:?}", preview.blocked_reason);
    let steps: Vec<_> = preview
        .items
        .iter()
        .map(|item| (item.operation, item.target.name.as_str(), item.review))
        .collect();
    assert_eq!(
        steps,
        [
            (
                PlanOperation::Cordon,
                "worker-1",
                PlanItemReviewState::Ready
            ),
            (PlanOperation::Evict, "a", PlanItemReviewState::Ready),
            (PlanOperation::Evict, "b", PlanItemReviewState::Ready),
        ]
    );
    // One allowed eviction, two Pods: the preview must not promise that both go at once.
    assert!(
        preview
            .notices
            .iter()
            .any(|notice| notice.contains("allows 1 now") && notice.contains("evicts 2"))
    );
    assert!(!seen.iter().any(|request| request.method == Method::DELETE));
}

#[tokio::test]
async fn an_already_cordoned_node_is_unchanged_and_still_drains() {
    let (result, seen) = drain(true, vec![pod("a", |_| {})], |_| {
        (200, budget_list(vec![], ""))
    })
    .await;
    let preview = result.unwrap();
    assert!(preview.review_id.is_some());
    assert_eq!(preview.items[0].operation, PlanOperation::Cordon);
    assert_eq!(preview.items[0].review, PlanItemReviewState::Unchanged);
    assert!(!seen.iter().any(|request| request.method == Method::PATCH));
}

#[test]
fn an_uncordoned_or_replaced_node_stops_the_start() {
    let node = |uid: &str, spec: Value| -> DynamicObject {
        serde_json::from_value(json!({
            "apiVersion": "v1", "kind": "Node",
            "metadata": { "name": "worker-1", "uid": uid }, "spec": spec
        }))
        .unwrap()
    };
    let cordoned = json!({ "unschedulable": true });
    assert!(still_cordoned(&node("uid-node", cordoned.clone()), Some("uid-node")).is_ok());
    assert!(still_cordoned(&node("uid-node", json!({})), Some("uid-node")).is_err());
    assert!(still_cordoned(&node("uid-new", cordoned), Some("uid-node")).is_err());
}

#[tokio::test]
async fn unknown_budgets_make_the_drain_not_confirmable() {
    for truncated in [false, true] {
        let (result, seen) = drain(false, vec![pod("a", |_| {})], |_| {
            if truncated {
                (200, budget_list(vec![], "more"))
            } else {
                failure(403, "Forbidden")
            }
        })
        .await;
        let preview = result.unwrap();
        assert_eq!(preview.review_id, None);
        let reason = preview.blocked_reason.unwrap();
        assert!(reason.contains("PodDisruptionBudgets"), "{reason}");
        let budget_reads: Vec<_> = seen
            .iter()
            .filter(|request| request.path.contains("/poddisruptionbudgets"))
            .collect();
        assert!(
            budget_reads
                .iter()
                .all(|request| !request.path.contains("/namespaces/"))
        );
        assert_eq!(budget_reads.len(), if truncated { MAX_PAGES } else { 1 });
    }
}

#[tokio::test]
async fn a_replaced_node_or_a_forced_grace_period_is_refused() {
    let force = NodeDrainOptions {
        grace_period_seconds: Some(0),
        ..Default::default()
    };
    for (uid, options) in [
        ("uid-old", NodeDrainOptions::default()),
        ("uid-node", force),
    ] {
        let (result, seen) = preview(
            PlanKind::NodeDrain,
            |_| {
                let node = json!({
                    "apiVersion": "v1", "kind": "Node",
                    "metadata": { "name": "worker-1", "uid": "uid-node", "resourceVersion": "9" }
                });
                (200, node)
            },
            async |reviewer: &mut PlanReviewer| review(reviewer, "worker-1", uid, &options).await,
        )
        .await;
        assert_eq!(result.unwrap_err().kind, AppErrorKind::Validation);
        assert!(seen.iter().all(|request| request.method == Method::GET));
    }
}
