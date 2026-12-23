//! Failure modes covered: an intentional hold shown as a failure or the reverse, a wait shown as
//! a failure, green workloads shown as delivery, a report on an older spec shown as current, a
//! list that claims to know about a sync window, one fact derived from another, and a token shown.
use super::*;
use crate::models::DeliveryProblem::{
    self, Blocked, Failed, Held, InProgress, NoneReported, Unverified,
};
use serde_json::{Value, json};

fn object(value: Value) -> DynamicObject {
    serde_json::from_value(value).expect("object")
}

fn app(sync: &str, health: &str, automated: bool, status: Value) -> DeliveryListFacts {
    let mut value = json!({
        "metadata": { "name": "shop", "namespace": "argocd" },
        "spec": {
            "project": "payments",
            "source": { "repoURL": "https://git.example/shop.git", "path": "prod", "targetRevision": "main" },
            "syncPolicy": if automated { json!({ "automated": {} }) } else { json!({}) },
        },
        "status": {
            "reconciledAt": "2026-12-22T08:59:00Z",
            "sync": { "status": sync, "revision": "bbb" },
            "health": { "status": health },
            "operationState": { "phase": "Succeeded", "syncResult": { "revision": "bbb" } },
            "history": [{ "id": 1, "revision": "bbb" }],
        },
    });
    for (key, field) in status.as_object().expect("status") {
        value["status"][key] = field.clone();
    }
    application("dev", &object(value)).0
}

fn flux(spec: Value, generations: (i64, i64), conditions: Value) -> DeliveryListFacts {
    flux_with(spec, generations, conditions, |_| {})
}

fn flux_with(
    spec: Value,
    generations: (i64, i64),
    conditions: Value,
    change: impl FnOnce(&mut Value),
) -> DeliveryListFacts {
    let kind = crate::commands::flux::flux_kinds()
        .into_iter()
        .find(|kind| kind.kind == "Kustomization")
        .expect("kind");
    let mut value = json!({
        "metadata": {
            "name": "shop", "namespace": "apps", "generation": generations.0,
            "labels": {
                "kustomize.toolkit.fluxcd.io/name": "platform",
                "kustomize.toolkit.fluxcd.io/namespace": "flux-system",
            },
        },
        "spec": spec,
        "status": {
            "observedGeneration": generations.1,
            "lastAppliedRevision": "main@sha1:aaaa",
            "lastAttemptedRevision": "main@sha1:aaaa",
            "conditions": conditions,
        },
    });
    change(&mut value);
    let reference = DeliveryObjectRef {
        cluster: "dev".into(),
        api_version: Some(kind.api_version),
        kind: kind.kind,
        namespace: Some("apps".into()),
        name: "shop".into(),
        uid: None,
    };
    flux_object(reference, &object(value)).0.expect("facts")
}

fn ready(status: &str, reason: &str, message: &str) -> Value {
    json!([{ "type": "Ready", "status": status, "reason": reason, "message": message }])
}

#[test]
fn application_problems_follow_the_report() {
    let none = json!({});
    let failed = json!({ "operationState": {
        "phase": "Failed", "message": "cannot reach https://bot:hunter2@git.example/shop",
        "syncResult": { "revision": "bbb" },
    }});
    let window = json!({ "operationState": {
        "phase": "Running", "message": "Sync operation blocked by sync window",
    }});
    let running = json!({ "operationState": { "phase": "Running" } });
    let invalid =
        json!({ "conditions": [{ "type": "ComparisonError", "message": "no such path" }] });
    let stale = json!({
        "conditions": [{ "type": "ComparisonError", "message": "no such path" }],
        "sync": { "status": "Unknown", "comparedTo": { "source": { "path": "old" } } },
    });
    let cases: [(&str, &str, bool, &Value, DeliveryProblem); 14] = [
        ("Synced", "Healthy", true, &none, NoneReported),
        // Green workloads on an older revision are not delivery.
        ("OutOfSync", "Healthy", true, &none, Unverified),
        ("OutOfSync", "Healthy", false, &none, Held),
        ("OutOfSync", "Healthy", true, &failed, Failed),
        ("OutOfSync", "Healthy", true, &window, Held),
        ("OutOfSync", "Healthy", true, &running, InProgress),
        ("Unknown", "Healthy", true, &invalid, Failed),
        // The path was corrected since.
        ("Unknown", "Healthy", true, &stale, Unverified),
        ("Unknown", "Healthy", true, &none, Unverified),
        ("Synced", "Degraded", true, &none, Failed),
        ("Synced", "Progressing", true, &none, InProgress),
        ("Synced", "Suspended", true, &none, Held),
        ("Synced", "Missing", true, &none, Unverified),
        ("Synced", "Unknown", true, &none, Unverified),
    ];
    for (sync, health, automated, status, problem) in cases {
        let facts = app(sync, health, automated, status.clone());
        // The row has them, so the facts do not repeat them.
        assert_eq!(
            (facts.sync, facts.workload_health, facts.owner),
            (None, None, None)
        );
        assert_eq!(facts.problem, problem, "{sync} {health} {status}");
        assert!(!facts.reason.contains("hunter2"), "{}", facts.reason);
    }
}

#[test]
fn a_sync_runs_only_in_the_running_phase() {
    let facts = |phase: &str, requested: bool| {
        let mut value = json!({
            "metadata": { "name": "shop", "namespace": "argocd" },
            "spec": { "source": { "repoURL": "https://git.example/shop.git" } },
            "status": { "sync": { "status": "OutOfSync" }, "operationState": {
                "phase": phase, "message": "Sync operation blocked by sync window",
            }},
        });
        if requested {
            value["operation"] = json!({ "sync": {} });
        }
        application("dev", &object(value)).0
    };
    let running = facts("Running", true);
    assert_eq!((running.problem, &*running.readiness), (Held, "Running"));
    // Argo CD keeps `operation` until the sync it stops has ended.
    for (phase, readiness) in [("Succeeded", "Requested"), ("Terminating", "Terminating")] {
        let facts = facts(phase, true);
        assert_eq!((facts.problem, &*facts.readiness), (InProgress, readiness));
        assert_ne!(facts.reason, "A sync is running");
    }
}

#[test]
fn an_application_list_does_not_claim_to_know_the_sync_windows() {
    let facts = app("OutOfSync", "Healthy", true, json!({}));
    assert!(facts.reason.contains("does not show whether a sync window"));
    assert!(!facts.reason.contains("no window"), "{}", facts.reason);
}

#[test]
fn a_comparison_with_an_earlier_source_is_not_current() {
    let compared = json!({ "sync": {
        "status": "Synced", "revision": "bbb",
        "comparedTo": { "source": { "repoURL": "https://git.example/shop.git", "path": "old", "targetRevision": "main" } },
    }});
    let facts = app("Synced", "Healthy", true, compared);
    assert_eq!(facts.problem, Unverified);
    assert_eq!(facts.freshness, "Compared an earlier spec");
}

#[test]
fn flux_problems_follow_the_report() {
    let cases = [
        (
            json!({}),
            ready("True", "ReconciliationSucceeded", ""),
            NoneReported,
        ),
        (
            json!({}),
            ready(
                "False",
                "DependencyNotReady",
                "dependency 'apps/db' is not ready",
            ),
            Blocked,
        ),
        (
            json!({}),
            ready("False", "ArtifactFailed", "no artifact"),
            Blocked,
        ),
        (
            json!({}),
            ready(
                "False",
                "BuildFailed",
                "bad https://x:hunter2@git.example/a",
            ),
            Failed,
        ),
        (json!({}), ready("Unknown", "Progressing", ""), InProgress),
        (json!({}), json!([]), Unverified),
        // A hold stays a hold when the last report was a failure, which the facts still show.
        (
            json!({ "suspend": true }),
            ready("False", "BuildFailed", "bad"),
            Held,
        ),
        (
            json!({}),
            json!([
                { "type": "Ready", "status": "True" },
                { "type": "Healthy", "status": "False", "reason": "HealthCheckFailed" },
            ]),
            Failed,
        ),
    ];
    for (spec, conditions, problem) in cases {
        let facts = flux(spec, (2, 2), conditions.clone());
        assert_eq!(facts.problem, problem, "{conditions}");
        assert!(!facts.reason.contains("hunter2"), "{}", facts.reason);
    }
    let held = flux(
        json!({ "suspend": true }),
        (2, 2),
        ready("False", "BuildFailed", "bad"),
    );
    assert_eq!(held.suspension, "Suspended");
    assert_eq!(held.readiness, "Not ready: BuildFailed");
    assert_eq!(
        held.reason,
        "Kustomization apps/shop is suspended. Last attempted revision: main@sha1:aaaa. Its last report: BuildFailed: bad"
    );
    // A last success is a last report too, and says which revision it was about.
    let applied = flux(
        json!({ "suspend": true }),
        (2, 2),
        ready("True", "ReconciliationSucceeded", ""),
    );
    assert_eq!(applied.problem, Held);
    assert_eq!(
        applied.reason,
        "Kustomization apps/shop is suspended. Last attempted revision: main@sha1:aaaa. Its last report: ReconciliationSucceeded"
    );
}

#[test]
fn a_flux_report_on_an_older_spec_is_unverified() {
    let facts = flux(
        json!({}),
        (3, 2),
        ready("True", "ReconciliationSucceeded", ""),
    );
    assert_eq!(facts.problem, Unverified);
    assert_eq!(facts.freshness, "Latest spec not reconciled");
}

#[test]
fn a_ready_flux_object_is_unverified_until_the_attempted_revision_and_spec_are_applied() {
    let problem = |observed, change: fn(&mut Value)| {
        let conditions = json!([{ "type": "Ready", "status": "True", "observedGeneration": 3 }]);
        flux_with(json!({}), (3, observed), conditions, change).problem
    };
    assert_eq!(problem(3, |_| {}), NoneReported);
    assert_eq!(problem(2, |_| {}), Unverified);
    let attempted = |value: &mut Value| {
        value["status"]["lastAttemptedRevision"] = json!("main@sha1:bbbb");
    };
    assert_eq!(problem(3, attempted), Unverified);
    let nothing_applied = |value: &mut Value| {
        value["status"]["lastAppliedRevision"] = Value::Null;
    };
    assert_eq!(problem(3, nothing_applied), Unverified);
    let deleted = |value: &mut Value| {
        value["metadata"]["deletionTimestamp"] = json!("2026-12-22T09:00:00Z");
    };
    assert_eq!(problem(3, deleted), Unverified);
}

#[test]
fn a_flux_report_counts_only_for_the_generation_it_names() {
    let dated = |kind: &str, status: &str, reason: &str, generation: i64| json!({ "type": kind, "status": status, "reason": reason, "observedGeneration": generation });
    // A failed attempt at the current spec leaves the object's own generation behind.
    let failing = flux(
        json!({}),
        (3, 2),
        json!([dated("Ready", "False", "BuildFailed", 3)]),
    );
    assert_eq!(failing.problem, Failed);
    assert_eq!(failing.freshness, "Latest spec not reconciled");
    let earlier = flux(
        json!({}),
        (3, 2),
        json!([dated("Ready", "False", "BuildFailed", 2)]),
    );
    assert_eq!(earlier.problem, Unverified);

    let suspended = |conditions| flux(json!({ "suspend": true }), (3, 2), conditions).freshness;
    assert_eq!(suspended(ready("True", "", "")), "Not reported");
    assert_eq!(
        suspended(json!([dated("Ready", "True", "", 3)])),
        "Latest spec reconciled"
    );

    let health = |generation| {
        let conditions = json!([
            dated("Ready", "True", "", generation),
            dated("Healthy", "True", "", generation)
        ]);
        flux(json!({ "suspend": true }), (3, 3), conditions)
            .workload_health
            .expect("workload health")
    };
    assert_eq!(health(2), "Not reported for the latest spec");
    assert_eq!(health(3), "Healthy");

    let healed = flux(
        json!({}),
        (3, 3),
        json!([
            dated("Ready", "True", "", 3),
            dated("Healthy", "False", "HealthCheckFailed", 2)
        ]),
    );
    assert_eq!(healed.problem, NoneReported);
    assert_eq!(
        healed.workload_health.as_deref(),
        Some("Not reported for the latest spec")
    );
}

#[test]
fn flux_owner_is_the_kustomization_that_applies_it() {
    let owner = flux(json!({}), (1, 1), json!([])).owner.expect("owner");
    assert_eq!(
        (
            &*owner.kind,
            owner.namespace.as_deref(),
            owner.name.as_str()
        ),
        ("Kustomization", Some("flux-system"), "platform")
    );
}
