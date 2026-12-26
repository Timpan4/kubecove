use super::super::bulk::tests::{Seen, failure, preview};
use super::*;
use crate::models::{PlanKind, PlanPreview};
use http::Method;
use serde_json::json;

async fn plan(text: &str, answer: impl Fn(&Seen) -> (u16, Value)) -> (PlanPreview, Vec<Seen>) {
    let files = [PlanInputFile {
        path: "app.yaml".into(),
        content: text.into(),
    }];
    let (result, seen) = preview(PlanKind::Manifests, answer, async |reviewer| {
        review(reviewer, &files, None, Some("shop")).await
    })
    .await;
    (result.unwrap(), seen)
}

/// Nothing exists, and every create is accepted.
fn empty_cluster(request: &Seen) -> (u16, Value) {
    if request.method == Method::POST {
        (201, request.body.clone())
    } else {
        failure(404, "NotFound")
    }
}

#[tokio::test]
async fn a_file_error_blocks_the_plan_before_any_request() {
    let text = "apiVersion: v1\nkind: ConfigMap\nmetadata: {name: a}\n---\na: b: c\n";
    let (preview, seen) = plan(text, empty_cluster).await;
    assert!(seen.is_empty());
    assert!(preview.review_id.is_none() && preview.items.is_empty());
    assert!(preview.blocked_reason.unwrap().starts_with("app.yaml:5: "));
}

fn object(api_version: &str, kind: &str) -> String {
    json!({ "apiVersion": api_version, "kind": kind, "metadata": { "name": "a" } }).to_string()
}

#[tokio::test]
async fn kinds_outside_the_lists_are_blocked_before_any_request() {
    for (api_version, kind) in [
        ("rbac.authorization.k8s.io/v1", "ClusterRoleBinding"),
        (
            "admissionregistration.k8s.io/v1",
            "ValidatingWebhookConfiguration",
        ),
        ("apiextensions.k8s.io/v1", "CustomResourceDefinition"),
        ("example.com/v1", "Widget"),
        // A custom resource that borrows the name of an allowed kind.
        ("example.com/v1", "Deployment"),
    ] {
        let text = object(api_version, kind);
        // The cluster serves and accepts everything, so only the lists can refuse it.
        let (preview, seen) = plan(&text, |request| (200, request.body.clone())).await;
        assert!(seen.is_empty(), "{api_version} {kind}");
        assert_eq!(preview.items[0].review, PlanItemReviewState::Blocked);
        assert!(preview.items[0].reason.as_ref().unwrap().contains(kind));
        assert!(preview.review_id.is_none(), "{api_version} {kind}");
    }
}

#[tokio::test]
async fn creating_and_applying_have_their_own_lists() {
    for (api_version, kind, creates, applies) in [
        ("v1", "ConfigMap", true, true),
        ("storage.k8s.io/v1", "StorageClass", false, true),
    ] {
        let text = object(api_version, kind);
        let (created, _) = plan(&text, empty_cluster).await;
        assert_eq!(created.items[0].target.kind, kind);
        let (applied, seen) = plan(&text, |request| {
            let mut live: Value = serde_json::from_str(&text).unwrap();
            live["metadata"]["uid"] = json!("uid-a");
            live["metadata"]["resourceVersion"] = json!("7");
            if request.method == Method::PATCH {
                live["metadata"]["labels"] = json!({ "team": "web" });
            }
            (200, live)
        })
        .await;
        for (preview, allowed) in [(created, creates), (applied, applies)] {
            let expected = if allowed {
                PlanItemReviewState::Ready
            } else {
                PlanItemReviewState::Blocked
            };
            assert_eq!(preview.items[0].review, expected, "{kind}");
            assert_eq!(preview.review_id.is_some(), allowed, "{kind}");
        }
        let patched = seen.iter().any(|request| request.method == Method::PATCH);
        assert_eq!(patched, applies, "{kind}");
    }
}

/// A Namespace that already exists, beside a `ConfigMap` that the file changes.
async fn plan_with_namespace(namespace: Value) -> (PlanPreview, Vec<Seen>) {
    let config = json!({
        "apiVersion": "v1", "kind": "ConfigMap",
        "metadata": { "name": "settings", "namespace": "shop" }, "data": { "mode": "new" }
    });
    plan(&format!("{namespace}\n---\n{config}\n"), |request| {
        let mut live = if request.path.contains("/configmaps/") {
            let mut live = config.clone();
            live["metadata"]["resourceVersion"] = json!("7");
            live["metadata"]["uid"] = json!("uid-settings");
            live["data"]["mode"] = json!("old");
            live
        } else {
            json!({
                "apiVersion": "v1", "kind": "Namespace",
                "metadata": {
                    "name": "shop", "uid": "uid-shop", "resourceVersion": "3",
                    "labels": { "kubernetes.io/metadata.name": "shop", "team": "web" }
                },
                "spec": { "finalizers": ["kubernetes"] }, "status": { "phase": "Active" }
            })
        };
        if request.method == Method::PATCH {
            live["data"] = request.body["data"].clone();
        }
        (200, live)
    })
    .await
}

#[tokio::test]
async fn an_existing_namespace_is_left_alone_and_does_not_stop_the_plan() {
    let namespace =
        |metadata: Value| json!({ "apiVersion": "v1", "kind": "Namespace", "metadata": metadata });
    for (file, state) in [
        (
            namespace(json!({ "name": "shop" })),
            PlanItemReviewState::Unchanged,
        ),
        (
            namespace(json!({
                "name": "shop", "labels": { "team": "web" }, "annotations": {},
                "creationTimestamp": null
            })),
            PlanItemReviewState::Unchanged,
        ),
        (
            namespace(json!({ "name": "shop", "labels": { "team": "ops" } })),
            PlanItemReviewState::Excluded,
        ),
        (
            namespace(json!({ "name": "shop", "annotations": { "owner": "ops" } })),
            PlanItemReviewState::Excluded,
        ),
    ] {
        let (preview, seen) = plan_with_namespace(file).await;
        let states: Vec<_> = preview.items.iter().map(|item| item.review).collect();
        assert_eq!(states, [state, PlanItemReviewState::Ready]);
        assert!(preview.review_id.is_some(), "{:?}", preview.blocked_reason);
        if state == PlanItemReviewState::Excluded {
            assert_eq!(preview.items[0].reason.as_deref(), Some(NAMESPACE_KEPT));
        }
        assert!(seen.iter().all(|request| request.method == Method::GET
            || request.path.contains("/configmaps/settings")));
    }
}

#[tokio::test]
async fn a_secret_is_listed_but_never_sent_and_an_unknown_kind_blocks() {
    let text = "apiVersion: v1\nkind: Secret\nmetadata: {name: s}\nstringData: {token: hunter2}\n---\napiVersion: example.com/v1\nkind: Gone\nmetadata: {name: g}\n";
    let (preview, seen) = plan(text, empty_cluster).await;
    assert!(seen.iter().all(|request| !request.path.contains("secrets")));
    assert!(!serde_json::to_string(&preview).unwrap().contains("hunter2"));
    let state = |kind: &str| {
        preview
            .items
            .iter()
            .find(|item| item.target.kind == kind)
            .unwrap()
            .review
    };
    assert_eq!(state("Secret"), PlanItemReviewState::Excluded);
    assert_eq!(state("Gone"), PlanItemReviewState::Blocked);
    assert!(preview.review_id.is_none());
}
