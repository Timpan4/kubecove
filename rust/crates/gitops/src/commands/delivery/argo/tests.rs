use super::super::ControllerQuery;
use super::*;
use crate::models::{DeliveryBlockerKind, DeliveryController, DeliveryRevisionRole, DeliveryState};
use kubecove_kube::commands::discovery_fixture::{self, FixtureKind};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const NOW: &str = "2026-12-22T09:00:00Z";
const APPS: &str = "/apis/argoproj.io/v1alpha1/applications";
const SHOP: &str = "/apis/argoproj.io/v1alpha1/namespaces/argocd/applications/shop";
const PROJECT: &str = "/apis/argoproj.io/v1alpha1/namespaces/argocd/appprojects/payments";

/// A healthy Application that serves A while B is available, with automated sync on.
fn shop(patch: &Value) -> Value {
    let mut app = json!({
        "apiVersion": "argoproj.io/v1alpha1",
        "kind": "Application",
        "metadata": { "name": "shop", "namespace": "argocd", "uid": "app-uid" },
        "spec": {
            "project": "payments",
            "source": {
                "repoURL": "https://bot:hunter2@git.example/shop.git?token=abc",
                "path": "prod",
                "targetRevision": "main",
            },
            "destination": { "server": "https://kubernetes.default.svc", "namespace": "prod" },
            "syncPolicy": { "automated": {} },
        },
        "status": {
            "controllerNamespace": "argocd",
            "reconciledAt": "2026-12-22T08:59:00Z",
            "sync": { "status": "OutOfSync", "revision": "bbb" },
            "health": { "status": "Healthy" },
            "operationState": {
                "phase": "Succeeded",
                "startedAt": "2026-12-20T10:00:00Z",
                "finishedAt": "2026-12-20T10:01:00Z",
                "operation": { "initiatedBy": { "automated": true } },
                "syncResult": { "revision": "aaa" },
            },
            "history": [
                { "id": 1, "revision": "000", "deployedAt": "2026-12-19T10:00:00Z" },
                { "id": 2, "revision": "aaa", "deployedAt": "2026-12-20T10:01:00Z" },
            ],
            "resources": [
                { "group": "apps", "version": "v1", "kind": "Deployment",
                  "namespace": "prod", "name": "api", "status": "OutOfSync" },
                { "version": "v1", "kind": "Service", "namespace": "prod", "name": "api" },
            ],
        },
    });
    merge(&mut app, patch);
    app
}

/// JSON merge patch: `null` removes a field.
fn merge(target: &mut Value, patch: &Value) {
    let (Some(target), Some(patch)) = (target.as_object_mut(), patch.as_object()) else {
        *target = patch.clone();
        return;
    };
    for (key, value) in patch {
        if value.is_null() {
            target.remove(key);
        } else {
            merge(target.entry(key).or_insert(Value::Null), value);
        }
    }
}

fn project(windows: &Value) -> Value {
    json!({
        "apiVersion": "argoproj.io/v1alpha1",
        "kind": "AppProject",
        "metadata": { "name": "payments", "namespace": "argocd", "uid": "project-uid" },
        "spec": { "syncWindows": windows },
    })
}

fn deny() -> Value {
    json!([
        { "kind": "deny", "schedule": "0 1 * * *", "duration": "1h", "applications": ["other"] },
        { "kind": "deny", "schedule": "0 8 * * *", "duration": "10h", "applications": ["*"] },
    ])
}

fn assembled(app: &Value, windows: &Value) -> DeliveryController {
    let app: DynamicObject = serde_json::from_value(app.clone()).unwrap();
    let project: DynamicObject = serde_json::from_value(project(windows)).unwrap();
    let project = Project {
        object: report::object_ref("prod", "AppProject", &project),
        read: Ok(project),
    };
    let report = Report::new("prod", &app);
    assemble(&report, Some(&project), None, NOW.parse().unwrap()).controller
}

fn revisions(controller: &DeliveryController, role: DeliveryRevisionRole) -> Vec<&str> {
    controller
        .revisions
        .iter()
        .filter(|revision| revision.role == role)
        .map(|revision| revision.value.as_str())
        .collect()
}

fn fields(controller: &DeliveryController, blocker: usize) -> Vec<&str> {
    controller.blockers[blocker]
        .evidence
        .iter()
        .map(|evidence| evidence.field.as_str())
        .collect()
}

#[test]
fn an_active_window_holds_a_healthy_out_of_sync_application() {
    let controller = assembled(&shop(&json!({})), &deny());
    assert_eq!(controller.state, DeliveryState::Held);
    assert_eq!(controller.blockers.len(), 1);
    let blocker = &controller.blockers[0];
    assert_eq!(blocker.kind, DeliveryBlockerKind::SyncWindow);
    assert!(blocker.intentional);
    assert_eq!(fields(&controller, 0), ["spec.syncWindows[1]"]);
    assert_eq!(blocker.inspect.kind, "AppProject");
    assert_eq!(blocker.inspect.uid.as_deref(), Some("project-uid"));
    assert_eq!(
        blocker.next_eligible_at.as_deref(),
        Some("2026-12-22T18:00:00Z")
    );
    let role = |role| revisions(&controller, role);
    assert_eq!(role(DeliveryRevisionRole::Configured), ["main"]);
    assert_eq!(role(DeliveryRevisionRole::Available), ["bbb"]);
    assert_eq!(role(DeliveryRevisionRole::Attempted), ["aaa"]);
    assert_eq!(role(DeliveryRevisionRole::Applied), ["aaa"]);
    // The credentials in the repository URL never leave the backend.
    assert_eq!(controller.sources[0].label, "https://git.example/shop.git");
    let workloads: Vec<_> = controller
        .managed_workloads
        .iter()
        .map(|workload| (workload.kind.as_str(), workload.name.as_str()))
        .collect();
    assert_eq!(workloads, [("Deployment", "api")]);
}

#[test]
fn a_window_for_another_application_holds_nothing() {
    let windows = json!([
        { "kind": "deny", "schedule": "0 8 * * *", "duration": "10h", "applications": ["other"] },
    ]);
    let controller = assembled(&shop(&json!({})), &windows);
    assert_eq!(controller.blockers, []);
    // Nothing explains the wait, and that is said instead of assumed away.
    assert_eq!(controller.state, DeliveryState::Unverified);
    assert_eq!(controller.gaps.len(), 1);
}

#[test]
fn automated_sync_that_is_off_waits_for_a_person() {
    for (policy, field) in [
        (
            json!({ "automated": { "enabled": false } }),
            "spec.syncPolicy.automated.enabled",
        ),
        (Value::Null, "spec.syncPolicy.automated"),
    ] {
        let app = shop(&json!({ "spec": { "syncPolicy": policy } }));
        let controller = assembled(&app, &json!([]));
        assert_eq!(controller.state, DeliveryState::Held);
        assert_eq!(controller.blockers[0].kind, DeliveryBlockerKind::ManualSync);
        assert_eq!(fields(&controller, 0), [field]);
        // A window that also denies a manual sync comes first.
        let kinds: Vec<_> = assembled(&app, &deny())
            .blockers
            .iter()
            .map(|blocker| blocker.kind)
            .collect();
        assert_eq!(
            kinds,
            [
                DeliveryBlockerKind::SyncWindow,
                DeliveryBlockerKind::ManualSync
            ]
        );
    }
}

#[test]
fn delivered_needs_a_completed_sync_and_the_available_revision_synced() {
    let synced = json!({ "status": { "sync": { "status": "Synced", "revision": "aaa" } } });
    let state = |patch: &Value| {
        let mut app = shop(&synced);
        merge(&mut app, patch);
        assembled(&app, &deny()).state
    };
    assert_eq!(state(&json!({})), DeliveryState::Delivered);
    for (patch, expected) in [
        // A later commit that changes nothing here starts no sync, so the history stays at `aaa`.
        (
            json!({ "status": { "sync": { "revision": "bbb" } } }),
            DeliveryState::Delivered,
        ),
        (
            json!({ "status": { "sync": { "status": "Unknown" } } }),
            DeliveryState::Unverified,
        ),
        (
            json!({ "status": { "history": null } }),
            DeliveryState::Unverified,
        ),
        (
            json!({ "status": { "operationState": { "phase": "Failed" } } }),
            DeliveryState::Failed,
        ),
        // The spec moved to another branch after the last comparison.
        (
            json!({ "status": { "sync": { "comparedTo": { "source": {
                "repoURL": "https://bot:hunter2@git.example/shop.git?token=abc",
                "path": "prod",
                "targetRevision": "v1",
            } } } } }),
            DeliveryState::Unverified,
        ),
    ] {
        assert_eq!(state(&patch), expected, "{patch}");
    }
}

#[test]
fn a_failed_sync_names_the_first_failing_phase_and_wave() {
    let result = |kind: &str, name: &str, extra: Value| {
        let mut result =
            json!({ "version": "v1", "kind": kind, "namespace": "prod", "name": name });
        merge(&mut result, &extra);
        result
    };
    let app = shop(&json!({ "status": {
        "resources": [
            { "version": "v1", "kind": "ConfigMap", "namespace": "prod", "name": "late", "syncWave": 5 },
            { "version": "v1", "kind": "ConfigMap", "namespace": "prod", "name": "early", "syncWave": -1 },
            { "group": "batch", "version": "v1", "kind": "Job", "namespace": "prod",
              "name": "migrate", "hook": true, "syncWave": 2 },
        ],
        "operationState": {
            "phase": "Failed",
            "message": "one or more synchronization tasks completed unsuccessfully",
            "syncResult": { "revision": "bbb", "resources": [
                result("ConfigMap", "late", json!({ "syncPhase": "Sync", "status": "SyncFailed" })),
                result("ConfigMap", "early", json!({ "syncPhase": "Sync", "status": "SyncFailed" })),
                result("Job", "migrate", json!({
                    "group": "batch", "syncPhase": "PreSync", "hookType": "PreSync",
                    "hookPhase": "Failed",
                    "message": "clone https://bot:hunter2@git.example/db?token=abc failed",
                })),
            ] },
        },
    } }));
    let controller = assembled(&app, &json!([]));
    assert_eq!(controller.state, DeliveryState::Failed);
    let blocker = &controller.blockers[0];
    assert!(!blocker.intentional);
    assert_eq!(
        blocker.message,
        "The sync failed in PreSync wave 2 at hook Job migrate: clone https://git.example/db failed"
    );
    assert_eq!(
        fields(&controller, 0),
        [
            "status.operationState.phase",
            "status.operationState.syncResult.resources[2].hookPhase",
            "status.resources[2].syncWave",
            "status.operationState.syncResult.resources[2].message",
        ]
    );
    assert_eq!(blocker.inspect.api_version.as_deref(), Some("batch/v1"));

    // Without the hook, the lower wave of the same phase comes first.
    let mut app = app;
    app["status"]["operationState"]["syncResult"]["resources"]
        .as_array_mut()
        .unwrap()
        .pop();
    let controller = assembled(&app, &json!([]));
    assert_eq!(controller.blockers[0].inspect.name, "early");
    // The next revision is not held by the failure of an earlier one.
    app["status"]["sync"]["revision"] = json!("ccc");
    assert_eq!(assembled(&app, &json!([])).blockers, []);
}

#[test]
fn keeps_each_revision_with_its_source() {
    let controller = assembled(
        &shop(&json!({
            "spec": { "source": null, "sources": [
                { "repoURL": "https://charts.example", "chart": "redis", "targetRevision": "7.*" },
                { "repoURL": "git@git.example:values.git", "ref": "values" },
            ] },
            "status": {
                "sync": { "revision": null, "revisions": ["7.4.0", "bbb"] },
                "history": [
                    { "id": 9, "revisions": ["7.2.0", "aaa"], "deployedAt": "2026-12-20T10:01:00Z" },
                ],
                "operationState": { "syncResult": { "revision": "", "revisions": ["7.2.0", "aaa"] } },
            },
        })),
        &json!([]),
    );
    let of = |role| {
        controller
            .revisions
            .iter()
            .filter(|revision| revision.role == role)
            .map(|revision| {
                (
                    revision.source_index,
                    revision.value.as_str(),
                    revision.evidence.field.as_str(),
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        of(DeliveryRevisionRole::Configured),
        [
            (Some(0), "7.*", "spec.sources[0].targetRevision"),
            (Some(1), "HEAD", "spec.sources[1].targetRevision"),
        ]
    );
    assert_eq!(
        of(DeliveryRevisionRole::Available),
        [
            (Some(0), "7.4.0", "status.sync.revisions[0]"),
            (Some(1), "bbb", "status.sync.revisions[1]"),
        ]
    );
    assert_eq!(
        of(DeliveryRevisionRole::Applied),
        [
            (Some(0), "7.2.0", "status.history[0].revisions[0]"),
            (Some(1), "aaa", "status.history[0].revisions[1]"),
        ]
    );
    let labels: Vec<_> = controller
        .sources
        .iter()
        .map(|source| &source.label)
        .collect();
    assert_eq!(
        labels,
        [
            "https://charts.example (chart redis)",
            "git@git.example:values.git (values only)"
        ]
    );
}

#[test]
fn a_running_sync_progresses_until_a_window_stops_it() {
    let running = |started: &str| {
        shop(&json!({ "status": { "operationState": {
            "phase": "Running", "startedAt": started, "finishedAt": null,
            "message": "Sync operation blocked by sync window",
            "syncResult": { "revision": "bbb" },
        } } }))
    };
    let app = running("2026-12-22T08:30:00Z");
    assert_eq!(
        assembled(&app, &json!([])).state,
        DeliveryState::Progressing
    );
    assert_eq!(assembled(&app, &deny()).state, DeliveryState::Held);
    // KubeCove cannot place this window, but the controller says that it holds the sync.
    let mut elsewhere = deny();
    elsewhere[1]["timeZone"] = json!("Local");
    let controller = assembled(&app, &elsewhere);
    assert_eq!(controller.state, DeliveryState::Held);
    assert_eq!(fields(&controller, 0), ["status.operationState.message"]);
    assert!(
        controller.gaps[0]
            .message
            .contains("controller's own time zone")
    );
    // Without that report the hold stays unverified.
    let controller = assembled(&shop(&json!({})), &elsewhere);
    assert_eq!(controller.blockers, []);
    assert_eq!(controller.state, DeliveryState::Unverified);
}

fn served(answers: &[(&str, Value)]) -> kube::Client {
    let kind = |kind, plural| FixtureKind {
        group: "argoproj.io",
        version: "v1alpha1",
        kind,
        plural,
        namespaced: true,
    };
    discovery_fixture::client_with_lists(
        &[
            kind("Application", "applications"),
            kind("AppProject", "appprojects"),
        ],
        answers
            .iter()
            .map(|(path, answer)| ((*path).to_string(), answer.clone()))
            .collect::<BTreeMap<_, _>>(),
    )
}

fn applications(items: &[Value]) -> Value {
    json!({
        "apiVersion": "argoproj.io/v1alpha1", "kind": "ApplicationList",
        "metadata": {}, "items": items,
    })
}

fn denied() -> Value {
    json!({
        "kind": "Status", "apiVersion": "v1", "metadata": {}, "status": "Failure",
        "message": "forbidden", "reason": "Forbidden", "code": 403,
    })
}

fn deployment(name: &str) -> DeliveryObjectRef {
    DeliveryObjectRef {
        cluster: "prod".into(),
        api_version: Some("apps/v1".into()),
        kind: "Deployment".into(),
        namespace: Some("prod".into()),
        name: name.into(),
        uid: Some("deployment-uid".into()),
    }
}

/// Reads the Application that a claim on `managed` names as `name`.
async fn claimed(
    client: &kube::Client,
    name: &str,
    managed: &DeliveryObjectRef,
) -> Result<ControllerRead, Box<DeliveryGap>> {
    read(&ControllerQuery {
        client,
        cluster: "prod",
        kind: "Application",
        name,
        namespace: None,
        uid: None,
        managed: Some(managed),
    })
    .await
    .unwrap()
    .map_err(Box::new)
}

#[tokio::test]
async fn a_claim_finds_its_application_by_name_and_is_checked_against_it() {
    let client = served(&[
        (APPS, applications(&[shop(&json!({}))])),
        (SHOP, shop(&json!({}))),
        (PROJECT, project(&json!([]))),
    ]);
    for (claim, managed, confirmation) in [
        ("shop", "api", DeliveryClaimConfirmation::Confirmed),
        // A tracking ID outside the control-plane namespace carries the namespace.
        ("argocd_shop", "api", DeliveryClaimConfirmation::Confirmed),
        ("shop", "worker", DeliveryClaimConfirmation::NotReported),
    ] {
        let read = claimed(&client, claim, &deployment(managed))
            .await
            .ok()
            .unwrap();
        assert_eq!(read.confirmation, confirmation, "{claim} {managed}");
        assert_eq!(read.controller.object.uid.as_deref(), Some("app-uid"));
    }
}

#[tokio::test]
async fn an_ambiguous_missing_or_denied_application_is_a_gap() {
    let twin = shop(&json!({ "metadata": { "namespace": "team-a", "uid": "twin-uid" } }));
    for (answer, reason, text) in [
        (
            applications(&[shop(&json!({})), twin]),
            DeliveryGapReason::NotReported,
            "argocd, team-a",
        ),
        (
            applications(&[]),
            DeliveryGapReason::Missing,
            "another management cluster",
        ),
        (denied(), DeliveryGapReason::Denied, "could not be listed"),
    ] {
        let client = served(&[(APPS, answer)]);
        let gap = claimed(&client, "shop", &deployment("api"))
            .await
            .err()
            .unwrap();
        assert_eq!(gap.reason, reason);
        assert!(gap.message.contains(text), "{}", gap.message);
    }
}

#[tokio::test]
async fn a_remote_destination_confirms_no_local_object() {
    for destination in [
        json!({ "server": "https://prod.example:6443" }),
        json!({ "server": null, "name": "prod" }),
        // Argo CD rejects a destination with both, so neither is trusted.
        json!({ "name": "prod" }),
    ] {
        let app = shop(&json!({ "spec": { "destination": destination } }));
        let client = served(&[(APPS, applications(&[app])), (PROJECT, project(&json!([])))]);
        let read = claimed(&client, "shop", &deployment("api"))
            .await
            .ok()
            .unwrap();
        assert_eq!(read.confirmation, DeliveryClaimConfirmation::Unknown);
        assert_eq!(
            read.controller.destination.state,
            DeliveryDestinationState::Unverified
        );
    }
}

#[tokio::test]
async fn a_denied_project_never_reads_as_no_window() {
    let client = served(&[
        (APPS, applications(&[shop(&json!({}))])),
        (PROJECT, denied()),
    ]);
    let read = claimed(&client, "shop", &deployment("api"))
        .await
        .ok()
        .unwrap();
    assert_eq!(read.controller.state, DeliveryState::Unverified);
    assert_eq!(read.controller.blockers, []);
    let gap = &read.controller.gaps[0];
    assert_eq!(gap.reason, DeliveryGapReason::Denied);
    assert_eq!(gap.object.as_ref().unwrap().kind, "AppProject");
    assert!(gap.message.contains("sync windows are unknown"));
}

/// `shop`, synced at the applied revision, with what Argo CD writes to `comparedTo`.
fn compared(patch: &Value) -> Value {
    let mut app = shop(&json!({ "status": { "sync": { "status": "Synced", "revision": "aaa" } } }));
    merge(&mut app, patch);
    app["status"]["sync"]["comparedTo"] = json!({
        "source": app["spec"]["source"], "destination": app["spec"]["destination"],
    });
    app
}

#[test]
fn an_edit_that_argo_cd_has_not_compared_is_not_delivered() {
    let helm = json!({ "spec": { "source": { "helm": {
        "values": "replicas: 1", "valuesObject": { "debug": false },
    } } } });
    let read = |app: &Value| assembled(app, &json!([]));
    let current = read(&compared(&helm));
    assert_eq!(current.state, DeliveryState::Delivered);
    assert_eq!(current.managed_workloads.len(), 1);

    for edit in [
        json!({ "source": { "helm": { "values": "replicas: 2" } } }),
        json!({ "source": { "helm": { "valuesObject": { "debug": null } } } }),
        json!({ "source": { "kustomize": { "images": ["shop/api:b"] } } }),
        json!({ "destination": { "namespace": "staging" } }),
        json!({ "destination": { "server": null, "name": "in-cluster" } }),
    ] {
        let mut app = compared(&helm);
        merge(&mut app, &json!({ "spec": edit }));
        let controller = read(&app);
        assert_eq!(controller.state, DeliveryState::Unverified, "{edit}");
        // The list was made for the earlier spec, so it names nothing here.
        assert_eq!(controller.managed_workloads, [], "{edit}");
    }

    // Argo CD leaves out empty fields when it writes the same configuration back.
    let mut same = compared(&helm);
    merge(
        &mut same,
        &json!({ "spec": { "source": {
            "ref": "", "kustomize": {}, "helm": { "skipCrds": false, "parameters": [] },
        } } }),
    );
    assert_eq!(read(&same).state, DeliveryState::Delivered);
}

#[test]
fn a_failure_and_a_wait_from_an_earlier_spec_are_not_blamed_on_the_new_one() {
    for (phase, automated) in [("Failed", json!({})), ("Succeeded", Value::Null)] {
        let mut app = compared(&json!({ "status": {
            "sync": { "status": "OutOfSync" }, "operationState": { "phase": phase },
        } }));
        app["spec"]["syncPolicy"]["automated"] = automated;
        let current = assembled(&app, &json!([]));
        assert_ne!(current.state, DeliveryState::Unverified, "{phase}");
        merge(
            &mut app,
            &json!({ "spec": { "source": { "targetRevision": "v2" } } }),
        );
        let edited = assembled(&app, &json!([deny()]));
        assert_eq!(edited.state, DeliveryState::Unverified, "{phase}");
        assert_eq!(edited.blockers, [], "{phase}");
    }
}

#[test]
fn an_application_that_is_being_deleted_waits_for_no_sync() {
    let mut app = compared(&json!({ "status": { "sync": { "status": "OutOfSync" } } }));
    app["spec"]["syncPolicy"]["automated"] = Value::Null;
    assert_eq!(assembled(&app, &json!([deny()])).state, DeliveryState::Held);
    app["metadata"]["deletionTimestamp"] = json!("2026-07-24T10:00:00Z");
    let controller = assembled(&app, &json!([deny()]));
    assert_eq!(controller.state, DeliveryState::Unverified);
    assert_eq!(controller.blockers, []);
    assert!(controller.gaps[0].message.contains("being deleted"));
}

#[test]
fn removed_ignore_rules_make_a_comparison_stale() {
    let rules = json!([{ "group": "apps", "kind": "Deployment", "jsonPointers": ["/spec"] }]);
    let mut app = compared(&json!({ "spec": { "ignoreDifferences": rules } }));
    app["status"]["sync"]["comparedTo"]["ignoreDifferences"] = rules;
    assert_eq!(assembled(&app, &json!([])).state, DeliveryState::Delivered);
    merge(&mut app, &json!({ "spec": { "ignoreDifferences": null } }));
    assert_eq!(assembled(&app, &json!([])).state, DeliveryState::Unverified);
}

#[tokio::test]
async fn an_inventory_from_an_earlier_destination_confirms_nothing_here() {
    let mut app = compared(&json!({}));
    app["status"]["sync"]["comparedTo"]["destination"]["server"] =
        json!("https://prod.example:6443");
    let client = served(&[(APPS, applications(&[app]))]);
    let read = claimed(&client, "shop", &deployment("api"))
        .await
        .ok()
        .unwrap();
    assert_eq!(
        read.controller.destination.state,
        DeliveryDestinationState::SameCluster
    );
    assert_eq!(read.confirmation, DeliveryClaimConfirmation::Unknown);
    assert_eq!(read.controller.managed_workloads, []);
}

#[test]
fn delivered_needs_a_revision_for_every_source() {
    let state = |available: &Value, applied: &Value| {
        let app = shop(&json!({
            "spec": { "source": null, "sources": [
                { "repoURL": "https://git.example/a.git", "path": "." },
                { "repoURL": "https://git.example/b.git", "path": "." },
            ] },
            "status": {
                "sync": { "status": "Synced", "revision": null, "revisions": available },
                "history": [{ "id": 3, "revisions": applied }],
            },
        }));
        assembled(&app, &json!([])).state
    };
    let both = json!(["abc", "def"]);
    assert_eq!(state(&both, &both), DeliveryState::Delivered);
    // Nothing to sync at a later commit of both sources.
    let earlier = json!(["123", "456"]);
    assert_eq!(state(&both, &earlier), DeliveryState::Delivered);
    for (available, applied) in [
        (json!(["abc", ""]), json!(["", "abc"])),
        (json!(["abc", ""]), json!(["abc", ""])),
        (json!(["abc"]), json!(["abc"])),
    ] {
        assert_eq!(
            state(&available, &applied),
            DeliveryState::Unverified,
            "{available} {applied}"
        );
    }
}

#[test]
fn self_heal_explains_only_a_revision_that_was_synced() {
    let message = |patch: &Value| {
        let mut app = shop(&json!({ "status": { "sync": { "revision": "aaa" } } }));
        merge(&mut app, patch);
        assembled(&app, &json!([])).gaps[0].message.clone()
    };
    assert!(message(&json!({})).contains("self-heal"));
    for patch in [
        json!({ "status": { "sync": { "revision": null }, "operationState": null } }),
        json!({ "status": { "operationState": null } }),
        json!({ "status": { "sync": { "revision": null } } }),
    ] {
        let message = message(&patch);
        assert!(message.contains("does not report both"), "{message}");
    }
}

#[test]
fn a_revision_of_another_source_shows_nothing_about_the_current_one() {
    let charts = |names: [&str; 2]| {
        names.map(|name| json!({ "repoURL": "https://charts.example", "chart": name, "targetRevision": "1.0.0" }))
    };
    let read = |deployed: [&str; 2], phase: &str, sync: &str| {
        let revisions = json!(["1.0.0", "1.0.0"]);
        let app = shop(&json!({
            "spec": { "source": null, "sources": charts(["web", "db"]) },
            "status": {
                "sync": { "status": sync, "revision": null, "revisions": revisions,
                          "comparedTo": { "sources": charts(["web", "db"]) } },
                "operationState": { "phase": phase, "syncResult": {
                    "revision": null, "revisions": revisions, "sources": charts(deployed),
                } },
                // Argo CD writes an empty `source` next to several.
                "history": [{ "id": 3, "revisions": revisions, "sources": charts(deployed),
                              "source": { "repoURL": "" } }],
            },
        }));
        assembled(&app, &json!([]))
    };
    let indexes = |controller: &DeliveryController, role| {
        controller
            .revisions
            .iter()
            .filter(|revision| revision.role == role)
            .map(|revision| revision.source_index)
            .collect::<Vec<_>>()
    };
    let same = read(["web", "db"], "Succeeded", "Synced");
    assert_eq!(same.state, DeliveryState::Delivered);
    assert_eq!(
        indexes(&same, DeliveryRevisionRole::Applied),
        [Some(0), Some(1)]
    );
    // Another chart at the same version, and the same charts in another order.
    for deployed in [["old", "db"], ["db", "web"]] {
        let controller = read(deployed, "Succeeded", "Synced");
        assert_eq!(controller.state, DeliveryState::Unverified, "{deployed:?}");
        for role in [
            DeliveryRevisionRole::Applied,
            DeliveryRevisionRole::Attempted,
        ] {
            assert_eq!(indexes(&controller, role), [None, None]);
        }
        assert_eq!(
            indexes(&controller, DeliveryRevisionRole::Available),
            [Some(0), Some(1)]
        );
    }
    // A failed sync of the old chart does not stop the new one.
    let failed = |deployed| read(deployed, "Failed", "OutOfSync").state;
    assert_eq!(failed(["web", "db"]), DeliveryState::Failed);
    assert_eq!(failed(["old", "db"]), DeliveryState::Unverified);
}

#[test]
fn a_single_source_that_was_replaced_is_not_delivered() {
    let mut app = compared(&json!({}));
    app["status"]["history"][1]["source"] = app["spec"]["source"].clone();
    let applied = |controller: &DeliveryController| {
        let mut revisions = controller.revisions.iter();
        revisions
            .find(|revision| revision.role == DeliveryRevisionRole::Applied)
            .expect("applied")
            .source_index
    };
    let same = assembled(&app, &json!([]));
    assert_eq!(
        (same.state, applied(&same)),
        (DeliveryState::Delivered, Some(0))
    );
    app["status"]["history"][1]["source"]["repoURL"] = json!("https://git.example/old.git");
    let replaced = assembled(&app, &json!([]));
    assert_eq!(
        (replaced.state, applied(&replaced)),
        (DeliveryState::Unverified, None)
    );
}

#[test]
fn a_repository_shows_no_part_of_a_password_that_holds_a_separator() {
    for (url, shown) in [
        ("bot:hun#ter@shared.example:org/r", "shared.example:org/r"),
        ("bot:hun?a=b@git.example:org/r#x", "git.example:org/r"),
        (
            "git@git.example:org/r#token=hunter2",
            "git@git.example:org/r",
        ),
        ("https://bot:x@git.example/r?t=1#x", "https://git.example/r"),
    ] {
        assert_eq!(super::source::repository(url), shown);
    }
}
