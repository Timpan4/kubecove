//! Verdicts the shared scenarios do not reach: digests, unproven order and unread Pods.
use super::*;
use serde_json::{Value, json};

const OLD: &str = "3f2a9c1be07d45f6a8c1d2e3f4a5b6c7d8e9f0a1";
const NEW: &str = "9b7e4d2c81f05a3e6d9c2b1a0f8e7d6c5b4a3921";

fn object(cluster: &str, kind: &str, name: &str) -> Value {
    json!({ "cluster": cluster, "apiVersion": "apps/v1", "kind": kind, "namespace": "shop", "name": name })
}

/// A Deployment owned by one Argo CD Application that follows `main` of one repository.
fn trace(cluster: &str, applied: &str, available: &str) -> Value {
    let app = object(cluster, "Application", "shop");
    let fact = json!({ "basis": "controllerReport", "object": app, "field": "status" });
    let revision = |role: &str, value: &str| json!({ "role": role, "value": value, "sourceIndex": 0, "evidence": fact });
    let state = if applied == available {
        "delivered"
    } else {
        "held"
    };
    let web = object(cluster, "Deployment", "web");
    let pod = |name: &str| {
        json!({ "object": object(cluster, "Pod", name), "ready": true, "containers": [
            { "name": "app", "image": "example/web:1", "imageId": "example/web@sha256:aa", "ready": true }
        ] })
    };
    json!({
        "cluster": cluster, "readAt": "2026-06-29T08:00:00Z", "target": web, "identity": "nameOnly",
        "ownerChain": [], "state": "delivered", "summary": "", "claimsConflict": false, "gaps": [],
        "claims": [{ "provider": "argo", "kind": "Application", "name": "shop", "namespace": "shop", "evidence": fact, "confirmation": "confirmed" }],
        "controllers": [{
            "provider": "argo", "object": app, "state": state, "statuses": [],
            "destination": { "state": "sameCluster", "label": "in-cluster", "evidence": fact },
            "sources": [{ "label": "https://git.example.test/shop.git" }],
            "revisions": [revision("configured", "main"), revision("available", available), revision("applied", applied)],
            "blockers": [], "managedBy": [], "managedWorkloads": [], "gaps": []
        }],
        "workloads": [{ "object": web, "templateImages": ["example/web:1"], "pods": [pod("web-1"), pod("web-2")], "podsTruncated": false, "rollout": "complete" }]
    })
}

fn compare(left: Value, right: Value) -> (Statement, Statement) {
    let traces = [left, right].map(|trace| serde_json::from_value::<DeliveryTrace>(trace).unwrap());
    let [a, b] = &traces;
    let side = |name, trace| Named {
        name,
        read: SideRead::Read(trace),
    };
    (
        images::compare(side("production", a), side("staging", b)),
        sources::compare(side("production", a), side("staging", b)),
    )
}

#[test]
fn an_image_name_alone_does_not_make_two_images_the_same() {
    let same = trace("staging", NEW, NEW);
    let headline = |right: Value| compare(trace("production", NEW, NEW), right).0.headline;
    assert_eq!(
        headline(same.clone()),
        "production and staging run the same images."
    );
    let with_id = |id: Value| {
        let mut other = same.clone();
        for pod in other["workloads"][0]["pods"].as_array_mut().unwrap() {
            pod["containers"][0]["imageId"] = id.clone();
        }
        headline(other)
    };
    assert!(with_id(json!("example/web@sha256:bb")).contains("different digests"));
    assert!(with_id(json!("sha256:aa")).contains("could not be compared"));
    assert!(with_id(json!("docker-pullable://example/web@sha256:aa")).contains("the same images"));
    assert!(with_id(json!("example/web@latest")).contains("could not be compared"));
    assert!(with_id(Value::Null).contains("could not be compared"));
    let mut truncated = same;
    truncated["workloads"][0]["podsTruncated"] = json!(true);
    assert!(headline(truncated).starts_with("It is not verified whether"));
}

#[test]
fn one_stored_image_is_the_same_whatever_the_runtime_calls_it() {
    let with_id = |cluster: &str, id: &str| {
        let mut trace = trace(cluster, NEW, NEW);
        for pod in trace["workloads"][0]["pods"].as_array_mut().unwrap() {
            pod["containers"][0]["imageId"] = json!(id);
        }
        trace
    };
    let headline = |left: &str, right: &str| {
        compare(with_id("production", left), with_id("staging", right))
            .0
            .headline
    };
    let hex = "4e1f9ac2".repeat(8);
    let bare = format!("sha256:{hex}");
    for same in [format!("docker://sha256:{hex}"), hex.clone()] {
        assert!(headline(&bare, &same).contains("the same images"), "{same}");
    }
    let other = format!("docker://sha256:{}", "f".repeat(64));
    assert!(headline(&bare, &other).contains("different digests"));
    assert!(headline("other://aa", "other://bb").contains("could not be compared"));
}

#[test]
fn revisions_are_ordered_only_for_one_target_and_the_sources_they_name() {
    let flux = |cluster: &str, applied: &str, field: &str| {
        let mut trace = trace(cluster, applied, NEW);
        let controller = &mut trace["controllers"][0];
        controller["provider"] = json!("flux");
        controller["revisions"][0]["evidence"]["field"] = json!(field);
        trace
    };
    let source = |left, right| compare(left, right).1;
    let ours = || flux("production", OLD, "spec.ref.branch");
    let found = source(ours(), flux("staging", NEW, "spec.ref.tag"));
    assert!(found.headline.contains("different targets"), "{found:?}");
    assert_eq!(
        found.lines[0],
        "The target is a branch in production and a tag in staging."
    );
    // Without a ref, Flux follows its default branch.
    let found = source(ours(), flux("staging", NEW, "spec.ref"));
    assert_eq!(found.headline, "production is behind staging.");

    let several = |cluster: &str, indexed: bool| {
        let mut trace = trace(cluster, NEW, NEW);
        let controller = &mut trace["controllers"][0];
        controller["sources"] = json!([{ "label": "https://git.example.test/a" }, { "label": "https://git.example.test/b" }]);
        let one = controller["revisions"].as_array().unwrap().clone();
        let mut revisions = Vec::new();
        for index in 0..2 {
            for revision in &one {
                let mut revision = revision.clone();
                let known = indexed || revision["role"] != "applied";
                revision["sourceIndex"] = if known { json!(index) } else { Value::Null };
                revisions.push(revision);
            }
        }
        controller["revisions"] = json!(revisions);
        trace
    };
    let found = source(several("production", true), several("staging", true));
    assert!(found.headline.starts_with("Both last applied"), "{found:?}");
    let found = source(several("production", false), several("staging", true));
    assert_eq!(
        found.lines[0],
        "The applied revision of production may be from an earlier source."
    );
}

#[test]
fn a_revision_of_an_earlier_source_is_not_compared() {
    // The backend gives no index to a report that names another repository than the spec.
    let mut switched = trace("production", NEW, NEW);
    switched["controllers"][0]["revisions"][2]["sourceIndex"] = Value::Null;
    let mut missing = trace("staging", NEW, NEW);
    let revisions = missing["controllers"][0]["revisions"]
        .as_array_mut()
        .unwrap();
    revisions.retain(|revision| revision["role"] != "applied");
    let found = compare(switched.clone(), missing).1;
    assert_eq!(
        found.lines[..2],
        [
            "No complete applied revision is reported for staging.",
            "The applied revision of production may be from an earlier source."
        ]
    );
    let found = compare(switched, trace("staging", NEW, NEW)).1;
    assert_eq!(found.headline, "Neither side can be called behind.");
    assert_eq!(
        found.lines[0],
        "The applied revision of production may be from an earlier source."
    );
}

#[test]
fn a_no_op_sync_cannot_order_crossed_revisions() {
    for delivered in [true, false] {
        let mut left = trace("production", OLD, NEW);
        let mut right = trace("staging", NEW, OLD);
        let settled = if delivered { &mut left } else { &mut right };
        settled["controllers"][0]["state"] = json!("delivered");
        let found = compare(left, right).1;
        assert_eq!(found.headline, "Neither side can be called behind.");
        assert!(found.lines[0].contains("does not show which is newer"));
    }
}

#[test]
fn only_an_available_revision_the_other_side_applied_proves_a_lag() {
    let source = |left, right| compare(left, right).1;
    assert_eq!(
        source(trace("production", OLD, NEW), trace("staging", NEW, NEW)).headline,
        "production is behind staging."
    );
    let unproven = source(trace("production", OLD, OLD), trace("staging", NEW, NEW));
    assert_eq!(unproven.headline, "Neither side can be called behind.");
    assert!(unproven.lines[0].contains("does not show which is newer"));

    // Argo CD found nothing to sync at the revision that the other side applied.
    let mut in_sync = trace("production", OLD, NEW);
    in_sync["controllers"][0]["state"] = json!("delivered");
    let applied = || trace("staging", NEW, NEW);
    // `compare` names the left side production and the right side staging.
    for (found, line) in [
        (
            source(in_sync.clone(), applied()),
            "staging applied 9b7e4d2c. Argo CD found nothing to sync at it in production.",
        ),
        (
            source(applied(), in_sync),
            "production applied 9b7e4d2c. Argo CD found nothing to sync at it in staging.",
        ),
    ] {
        assert_eq!(found.headline, "Neither side can be called behind.");
        assert_eq!(found.lines[0], line);
    }

    let mut unconfirmed = trace("production", OLD, NEW);
    unconfirmed["claims"][0]["confirmation"] = json!("unknown");
    let mut release = trace("production", OLD, NEW);
    release["controllers"][0]["revisions"][0]["value"] = json!("release");
    // One repository over another transport is likely, but not proven, to be the same source.
    let mut ssh = trace("production", OLD, NEW);
    ssh["controllers"][0]["sources"][0]["label"] = json!("ssh://git@git.example.test/shop");
    for left in [unconfirmed, release, ssh] {
        let found = source(left, trace("staging", NEW, NEW));
        assert!(!found.headline.contains("is behind"), "{found:?}");
    }
}
