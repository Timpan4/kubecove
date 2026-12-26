use super::*;
use crate::commands::operations::tests::{json_response, mock_cluster};
use crate::models::{PlanFailurePolicy, PlanItem, PlanKind, PlanPreview, YamlEncoding};
use http::Method;
use kubecove_kube::commands::plan::PlanReviewStore;
use serde_json::json;
use std::time::Duration;

pub(in crate::commands::plan_targets) struct Seen {
    pub method: Method,
    pub path: String,
    pub body: Value,
}

/// Runs one builder through the real engine. Permission reviews are allowed, and `answer` serves
/// everything else by method and path, so a test does not depend on the engine's request order.
/// It fails on any write that is not a dry run.
pub(in crate::commands::plan_targets) async fn preview(
    kind: PlanKind,
    answer: impl Fn(&Seen) -> (u16, Value),
    review: impl AsyncFnOnce(&mut PlanReviewer) -> Result<(), AppError>,
) -> (Result<PlanPreview, AppError>, Vec<Seen>) {
    let (cluster, mut handle) = mock_cluster();
    let reviews = PlanReviewStore::default();
    let mut seen = Vec::new();
    let result = {
        let operation = Box::pin(cluster.scope().run(async {
            let mut reviewer = PlanReviewer::begin(
                &reviews,
                "kind-dev",
                None,
                kind,
                PlanFailurePolicy::Stop,
                YamlEncoding::Yaml,
            )
            .await?;
            review(&mut reviewer).await?;
            reviewer.complete(&reviews, b"input")
        }));
        let server = async {
            while let Some((request, send)) = handle.next_request().await {
                let method = request.method().clone();
                let path = request.uri().to_string();
                let bytes = request.into_body().collect_bytes().await.unwrap();
                let mut body: Value = serde_json::from_slice(&bytes).unwrap_or_default();
                if path.contains("/selfsubjectaccessreviews") {
                    body["status"] = json!({ "allowed": true });
                    send.send_response(json_response(201, body));
                    continue;
                }
                assert!(
                    method == Method::GET
                        || path.contains("dryRun=All")
                        || body.to_string().contains(r#""dryRun":["All"]"#),
                    "a preview sent a real write: {method} {path}"
                );
                let request = Seen { method, path, body };
                let (status, response) = answer(&request);
                seen.push(request);
                send.send_response(json_response(status, response));
            }
        };
        tokio::time::timeout(Duration::from_secs(5), async {
            tokio::select! {
                result = operation => result,
                () = server => panic!("the client went away"),
            }
        })
        .await
        .expect("the preview did not finish")
    };
    (result, seen)
}

pub(in crate::commands::plan_targets) fn failure(code: u16, reason: &str) -> (u16, Value) {
    let status = json!({
        "kind": "Status", "apiVersion": "v1", "status": "Failure",
        "code": code, "reason": reason, "message": reason
    });
    (code, status)
}

pub(in crate::commands::plan_targets) fn merged(mut target: Value, patch: &Value) -> Value {
    if let (Some(target), Some(patch)) = (target.as_object_mut(), patch.as_object()) {
        for (key, value) in patch {
            let old = target.remove(key).unwrap_or_default();
            target.insert(key.clone(), merged(old, value));
        }
        return Value::Object(target.clone());
    }
    patch.clone()
}

fn deployment(name: &str, uid: &str) -> Value {
    json!({
        "apiVersion": "apps/v1", "kind": "Deployment",
        "metadata": { "name": name, "namespace": "shop", "uid": uid, "resourceVersion": "7" },
        "spec": { "replicas": 2, "template": { "metadata": {}, "spec": { "containers": [] } } }
    })
}

fn selected(api_version: &str, kind: &str, name: &str, uid: &str) -> PlanSelectedObject {
    PlanSelectedObject {
        object: PlanObjectRef {
            api_version: api_version.into(),
            kind: kind.into(),
            namespace: Some("shop".into()),
            name: name.into(),
        },
        uid: uid.into(),
    }
}

/// Serves one object for reads, merge-patch dry runs and delete dry runs.
fn serve(object: Value, request: &Seen) -> (u16, Value) {
    if request.method == Method::PATCH {
        (200, merged(object, &request.body))
    } else {
        (200, object)
    }
}

fn item<'a>(preview: &'a PlanPreview, name: &str) -> &'a PlanItem {
    preview
        .items
        .iter()
        .find(|item| item.target.name == name)
        .expect("every selected object has an item")
}

fn replicas(count: i32) -> ResourceActionEdits {
    ResourceActionEdits {
        replicas: Some(count),
        ..Default::default()
    }
}

#[tokio::test]
async fn a_malformed_selection_is_refused_before_any_request() {
    let api = selected("apps/v1", "Deployment", "api", "uid-api");
    let mut copied_uid = selected("apps/v1", "Deployment", "worker", "uid-api");
    let too_many: Vec<_> = (0..=MAX_TARGETS)
        .map(|index| {
            let name = format!("api-{index}");
            selected("apps/v1", "Deployment", &name, &format!("uid-{index}"))
        })
        .collect();
    let mut cases = vec![
        vec![],
        vec![api.clone(), api.clone()],
        vec![api.clone(), copied_uid.clone()],
        too_many,
    ];
    // The same name with another UID, as a selection from two contexts would send.
    copied_uid.object.name = "api".into();
    copied_uid.uid = "uid-other-cluster".into();
    cases.push(vec![api, copied_uid]);
    for targets in cases {
        let (result, seen) = preview(
            PlanKind::BulkAction,
            |_| failure(500, "InternalError"),
            async |reviewer: &mut PlanReviewer| {
                review(reviewer, ResourceActionKind::Restart, &targets, None).await
            },
        )
        .await;
        assert_eq!(result.unwrap_err().kind, AppErrorKind::Validation);
        assert!(seen.is_empty());
    }
}

#[tokio::test]
async fn only_replica_edits_and_repeatable_actions_are_accepted() {
    let labels = ResourceActionEdits {
        replicas: Some(1),
        labels: [("team".to_string(), None)].into(),
        ..Default::default()
    };
    let one = replicas(1);
    let negative = replicas(-1);
    for (action, edits) in [
        (ResourceActionKind::Edit, None),
        (ResourceActionKind::Edit, Some(&labels)),
        (ResourceActionKind::Edit, Some(&negative)),
        (ResourceActionKind::Restart, Some(&one)),
        (ResourceActionKind::Rollback, None),
    ] {
        let targets = [selected("apps/v1", "Deployment", "api", "uid-api")];
        let (result, seen) = preview(
            PlanKind::BulkAction,
            |_| failure(500, "InternalError"),
            async |reviewer: &mut PlanReviewer| review(reviewer, action, &targets, edits).await,
        )
        .await;
        assert!(result.is_err(), "{action:?}");
        assert!(seen.is_empty());
    }
}

#[tokio::test]
async fn objects_that_cannot_run_are_explained_and_the_rest_stay_ready() {
    let targets = [
        selected("apps/v1", "Deployment", "api", "uid-api"),
        selected("apps/v1", "Deployment", "replaced", "uid-old"),
        selected("apps/v1", "Deployment", "gone", "uid-gone"),
        selected("apps/v1", "Deployment", "hidden", "uid-hidden"),
        selected("v1", "Secret", "token", "uid-token"),
        selected("example.org/v1", "Deployment", "custom", "uid-custom"),
        selected("v1", "Pod", "single", "uid-single"),
    ];
    let (result, seen) = preview(
        PlanKind::BulkAction,
        |request| {
            if request.path.contains("/api?") || request.path.ends_with("/api") {
                serve(deployment("api", "uid-api"), request)
            } else if request.path.contains("/replaced") {
                serve(deployment("replaced", "uid-new"), request)
            } else if request.path.contains("/hidden") {
                failure(403, "Forbidden")
            } else {
                failure(404, "NotFound")
            }
        },
        async |reviewer: &mut PlanReviewer| {
            review(reviewer, ResourceActionKind::Restart, &targets, None).await
        },
    )
    .await;
    let preview = result.unwrap();
    assert!(preview.review_id.is_some(), "the ready item can run");
    for (name, state) in [
        ("api", PlanItemReviewState::Ready),
        ("replaced", PlanItemReviewState::Blocked),
        ("gone", PlanItemReviewState::Blocked),
        ("hidden", PlanItemReviewState::Denied),
        ("token", PlanItemReviewState::Excluded),
        ("custom", PlanItemReviewState::Excluded),
        ("single", PlanItemReviewState::Excluded),
    ] {
        let item = item(&preview, name);
        assert_eq!(item.review, state, "{name}");
        assert_eq!(
            item.reason.is_some(),
            state != PlanItemReviewState::Ready,
            "{name}"
        );
    }
    assert!(!seen.iter().any(|request| request.path.contains("secrets")));
    let patched: Vec<_> = seen
        .iter()
        .filter(|request| request.method == Method::PATCH)
        .collect();
    assert!(!patched.is_empty());
    assert!(
        patched
            .iter()
            .all(|request| request.path.contains("/deployments/api?"))
    );
}

#[tokio::test]
async fn scaling_writes_only_replicas_and_names_the_durable_source() {
    let mut live = deployment("api", "uid-api");
    live["metadata"]["labels"] = json!({
        "kustomize.toolkit.fluxcd.io/name": "apps",
        "kustomize.toolkit.fluxcd.io/namespace": "flux-system"
    });
    live["metadata"]["ownerReferences"] = json!([{
        "apiVersion": "example.org/v1", "kind": "Shop", "name": "main", "uid": "uid-shop",
        "controller": true
    }]);
    let targets = [selected("apps/v1", "Deployment", "api", "uid-api")];
    let edits = replicas(5);
    let (result, seen) = preview(
        PlanKind::BulkAction,
        |request| serve(live.clone(), request),
        async |reviewer: &mut PlanReviewer| {
            review(reviewer, ResourceActionKind::Edit, &targets, Some(&edits)).await
        },
    )
    .await;
    let preview = result.unwrap();
    let item = &preview.items[0];
    assert_eq!(item.review, PlanItemReviewState::Ready);
    assert_eq!(item.operation, PlanOperation::Edit);
    let manager = item.managed_by.as_ref().unwrap();
    assert_eq!(
        (manager.kind.as_str(), manager.name.as_str()),
        ("Kustomization", "apps")
    );
    let notices = item.notices.join(" ");
    assert!(notices.contains("Shop main"), "{notices}");
    assert!(notices.contains("Kustomization apps"), "{notices}");
    let patch = &seen
        .iter()
        .find(|request| request.method == Method::PATCH)
        .unwrap()
        .body;
    assert_eq!(patch["spec"], json!({ "replicas": 5 }));
    assert_eq!(patch["metadata"]["uid"], "uid-api");
    assert_eq!(patch["metadata"]["resourceVersion"], "7");
}

#[tokio::test]
async fn deleting_pods_binds_the_uid_and_skips_terminating_ones() {
    let pod = |name: &str| {
        json!({
            "apiVersion": "v1", "kind": "Pod",
            "metadata": {
                "name": name, "namespace": "shop", "uid": format!("uid-{name}"),
                "resourceVersion": "3",
                "ownerReferences": [{
                    "apiVersion": "apps/v1", "kind": "ReplicaSet", "name": "api-1", "uid": "uid-rs",
                    "controller": true
                }]
            },
            "spec": { "containers": [] }
        })
    };
    let targets = [
        selected("v1", "Pod", "stuck", "uid-stuck"),
        selected("v1", "Pod", "evicted", "uid-evicted"),
    ];
    let (result, seen) = preview(
        PlanKind::BulkAction,
        |request| {
            if request.path.contains("/stuck") {
                let mut stuck = pod("stuck");
                stuck["metadata"]["deletionTimestamp"] = json!("2026-12-24T10:00:00Z");
                (200, stuck)
            } else {
                (200, pod("evicted"))
            }
        },
        async |reviewer: &mut PlanReviewer| {
            review(reviewer, ResourceActionKind::Delete, &targets, None).await
        },
    )
    .await;
    let preview = result.unwrap();
    assert_eq!(
        item(&preview, "stuck").review,
        PlanItemReviewState::Excluded
    );
    let ready = item(&preview, "evicted");
    assert_eq!(ready.review, PlanItemReviewState::Ready);
    assert_eq!(ready.managed_by.as_ref().unwrap().name, "api-1");
    assert!(
        preview
            .notices
            .iter()
            .any(|notice| notice.contains("PodDisruptionBudgets"))
    );
    let deletes: Vec<_> = seen
        .iter()
        .filter(|request| request.method == Method::DELETE)
        .collect();
    assert!(!deletes.is_empty());
    for delete in deletes {
        assert!(delete.path.contains("/pods/evicted"));
        assert_eq!(delete.body["preconditions"]["uid"], "uid-evicted");
    }
}
