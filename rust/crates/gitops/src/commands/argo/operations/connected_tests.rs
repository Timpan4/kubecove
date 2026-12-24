//! Reviews and executions of operations that depend on what Argo CD reports.
use super::fake_argo::{self, FakeArgo, Fixture, NO_ANSWER};
use super::*;
use crate::models::ArgoManagedResource;
use std::sync::atomic::Ordering;

const IN_PROGRESS: &str = "an Argo CD operation is still in progress; wait for it to finish";

impl FakeArgo {
    fn set_operation(&self, state: Value) {
        self.application.lock().unwrap()["status"]["operationState"] = state;
    }
}

impl Fixture {
    /// Executing `review` must refuse with `message`, write nothing and use the review up.
    async fn assert_refused(&self, review: &ArgoOperationPreflight, message: &str) {
        let error = self.execute(review).await.unwrap_err();
        assert_eq!(error.message, message);
        assert_eq!(error.kind, AppErrorKind::ArgoOperationUnavailable);
        assert!(self.argo.writes().is_empty(), "{message}");
        let replay = self.execute(review).await.unwrap_err();
        assert_eq!(replay.kind, AppErrorKind::Transport);
        assert!(replay.message.contains("already submitted"));
    }
}

async fn shop(operation_state: Value) -> Fixture {
    Fixture::new(json!({
        "metadata": {
            "name": "shop",
            "namespace": "argocd",
            "uid": "uid-shop",
            "resourceVersion": "42"
        },
        "spec": { "project": "default" },
        "status": { "operationState": operation_state }
    }))
    .await
}

fn request(action: &str) -> ArgoOperationRequest {
    fake_argo::request(action, "argocd")
}

fn running(started_at: &str) -> Value {
    json!({
        "phase": "Running",
        "startedAt": started_at,
        "operation": {
            "sync": { "revision": "main" },
            "initiatedBy": { "username": "alex" }
        },
        "syncResult": { "revision": "9b7e4d2" }
    })
}

fn recorded(started_at: &str, prune: bool) -> Value {
    json!({
        "phase": "Failed",
        "startedAt": started_at,
        "message": "fetch https://robot:hunter2@git.example/shop failed",
        "operation": {
            "sync": {
                "revision": "9b7e4d2",
                "prune": prune,
                "syncOptions": ["CreateNamespace=true"],
                "syncStrategy": { "apply": { "force": false } },
                "resources": [
                    { "group": "apps", "kind": "Deployment", "namespace": "shop", "name": "web" }
                ]
            },
            "initiatedBy": { "automated": true }
        }
    })
}

fn scale(parameters: Value) -> ArgoOperationRequest {
    ArgoOperationRequest {
        resource_action: Some("scale".into()),
        resource_action_parameters: Some(parameters),
        resources: vec![ArgoManagedResource {
            group: Some("apps".into()),
            version: Some("v1".into()),
            kind: Some("Deployment".into()),
            namespace: Some("shop".into()),
            name: Some("web".into()),
            ..Default::default()
        }],
        ..request("resourceAction")
    }
}

fn scale_action(default: &str) -> Value {
    json!([{
        "name": "scale",
        "params": [{ "name": "replicas", "type": "integer", "default": default }]
    }])
}

#[tokio::test]
async fn terminate_ends_the_reviewed_operation_while_its_application_keeps_changing() {
    let fixture = shop(running("2026-12-23T08:00:00Z")).await;
    let review = fixture
        .review(ArgoOperationRequest {
            expected_operation_started_at: Some("client value".into()),
            ..request("terminate")
        })
        .await
        .unwrap();
    let active = review.active_operation.clone().expect("active operation");
    assert_eq!(active.started_at, "2026-12-23T08:00:00Z");
    assert_eq!(active.revision.as_deref(), Some("9b7e4d2"));
    assert_eq!(active.initiated_by.as_deref(), Some("alex"));
    assert_eq!(
        review
            .reviewed_request
            .as_ref()
            .and_then(|request| request.expected_operation_started_at.as_deref()),
        Some("2026-12-23T08:00:00Z")
    );

    fixture.argo.application.lock().unwrap()["metadata"]["resourceVersion"] = json!("43");
    assert!(fixture.execute(&review).await.unwrap().accepted);
    let writes = fixture.argo.writes();
    assert_eq!(writes.len(), 1);
    assert!(
        writes[0]
            .0
            .starts_with("DELETE /api/v1/applications/shop/operation?")
    );
}

#[tokio::test]
async fn terminate_refuses_a_replaced_ended_or_already_terminating_operation() {
    for (state, message) in [
        (
            running("2026-12-23T08:05:00Z"),
            "another Argo CD operation replaced the one you reviewed",
        ),
        (
            json!({ "phase": "Succeeded", "startedAt": "2026-12-23T08:00:00Z" }),
            "no Argo CD operation is running",
        ),
        (
            json!({ "phase": "Terminating", "startedAt": "2026-12-23T08:00:00Z" }),
            "Argo CD is already terminating the running operation",
        ),
    ] {
        let fixture = shop(running("2026-12-23T08:00:00Z")).await;
        let review = fixture.review(request("terminate")).await.unwrap();
        fixture.argo.set_operation(state);
        fixture.assert_refused(&review, message).await;
    }
}

#[tokio::test]
async fn terminate_refuses_an_application_recreated_with_the_same_operation_time() {
    let fixture = shop(running("2026-12-23T08:00:00Z")).await;
    let review = fixture.review(request("terminate")).await.unwrap();
    fixture.argo.application.lock().unwrap()["metadata"]["uid"] = json!("uid-recreated");
    fixture
        .assert_refused(&review, "Application changed since operation review")
        .await;
}

#[tokio::test]
async fn terminate_review_needs_a_running_operation() {
    let fixture = shop(recorded("2026-12-23T08:00:00Z", false)).await;
    let error = fixture.review(request("terminate")).await.unwrap_err();
    assert_eq!(error.message, "no Argo CD operation is running");

    fixture.argo.application.lock().unwrap()["operation"] = json!({ "sync": {} });
    let error = fixture.review(request("terminate")).await.unwrap_err();
    assert_eq!(
        error.message,
        "Argo CD has not started the requested operation yet"
    );
}

#[tokio::test]
async fn retry_shows_the_recorded_settings_and_replays_only_them() {
    let fixture = shop(recorded("2026-12-23T08:00:00Z", true)).await;
    let review = fixture
        .review(ArgoOperationRequest {
            revision: Some("client revision".into()),
            ..request("retry")
        })
        .await
        .unwrap();
    let sync = review.recorded_sync.clone().expect("recorded sync");
    assert_eq!(sync.phase, "Failed");
    assert_eq!(sync.revision.as_deref(), Some("9b7e4d2"));
    assert_eq!(sync.initiated_by.as_deref(), Some("automated sync"));
    assert!(sync.prune && !sync.force && !sync.dry_run && sync.skips_hooks);
    assert_eq!(sync.sync_options, ["CreateNamespace=true"]);
    assert_eq!(
        review
            .reviewed_request
            .as_ref()
            .and_then(|request| request.replace),
        Some(false)
    );
    assert_eq!(sync.resources[0].name.as_deref(), Some("web"));
    assert!(!sync.message.expect("message").contains("hunter2"));

    assert!(fixture.execute(&review).await.unwrap().accepted);
    let writes = fixture.argo.writes();
    assert_eq!(writes.len(), 1);
    assert!(
        writes[0]
            .0
            .starts_with("POST /api/v1/applications/shop/sync?")
    );
    assert_eq!(writes[0].1["revision"], "9b7e4d2");
    assert_eq!(writes[0].1["prune"], true);
    assert_eq!(
        writes[0].1["strategy"],
        json!({ "apply": { "force": false } })
    );
}

#[tokio::test]
async fn retry_refuses_a_forced_sync_unless_it_was_a_dry_run() {
    let mut state = recorded("2026-12-23T08:00:00Z", false);
    state["operation"]["sync"]["syncStrategy"] = json!({ "hook": { "force": true } });
    let forced = shop(state.clone()).await;
    let error = forced.review(request("retry")).await.unwrap_err();
    assert!(
        error.message.contains("the recorded sync was forced"),
        "{}",
        error.message
    );
    let writes = forced.argo.writes();
    assert!(writes.is_empty(), "{writes:?}");

    state["operation"]["sync"]["dryRun"] = json!(true);
    let review = shop(state).await.review(request("retry")).await.unwrap();
    assert!(review.recorded_sync.expect("recorded sync").force);
}

#[tokio::test]
async fn an_inert_force_option_is_not_shown_as_a_forced_sync() {
    let mut state = recorded("2026-12-23T08:00:00Z", false);
    state["operation"]["sync"]["syncOptions"] = json!(["Force=true"]);
    state["operation"]["sync"]["syncStrategy"] = Value::Null;
    state["operation"]["sync"]["resources"] = Value::Null;
    let review = shop(state).await.review(request("retry")).await.unwrap();
    let sync = review.recorded_sync.expect("recorded sync");
    assert!(!sync.force && !sync.skips_hooks);
    assert_eq!(sync.sync_options, ["Force=true"]);
}

#[tokio::test]
async fn retry_refuses_a_recorded_sync_that_changed_after_review() {
    // The resource version stays, so only the recorded operation can tell.
    for changed in [
        recorded("2026-12-23T09:00:00Z", false),
        recorded("2026-12-23T08:00:00Z", true),
    ] {
        let fixture = shop(recorded("2026-12-23T08:00:00Z", false)).await;
        let review = fixture.review(request("retry")).await.unwrap();
        fixture.argo.set_operation(changed);
        fixture
            .assert_refused(&review, "the recorded sync changed since operation review")
            .await;
    }
}

#[tokio::test]
async fn retry_waits_for_the_recorded_operation_to_finish() {
    let fixture = shop(running("2026-12-23T08:00:00Z")).await;
    let error = fixture.review(request("retry")).await.unwrap_err();
    assert_eq!(error.message, IN_PROGRESS);
}

fn sync_and_rollback() -> [ArgoOperationRequest; 2] {
    [
        request("sync"),
        ArgoOperationRequest {
            history_id: Some(4),
            ..request("rollback")
        },
    ]
}

#[tokio::test]
async fn a_rollback_review_names_the_applications_own_options() {
    let fixture = shop(Value::Null).await;
    fixture.argo.application.lock().unwrap()["spec"]["syncPolicy"] =
        json!({ "syncOptions": ["Replace=true"] });
    let [_, rollback] = sync_and_rollback();
    let review = fixture.review(rollback).await.unwrap();
    assert_eq!(review.sync_options.expect("options"), ["Replace=true"]);
}

#[tokio::test]
async fn sync_and_rollback_wait_for_a_requested_or_running_operation() {
    let terminating = json!({ "phase": "Terminating", "startedAt": "2026-12-23T08:00:00Z" });
    for asked in sync_and_rollback() {
        for state in [running("2026-12-23T08:00:00Z"), terminating.clone()] {
            let refused = shop(state.clone()).await;
            let error = refused.review(asked.clone()).await.unwrap_err();
            assert_eq!(error.message, IN_PROGRESS);

            // The resource version stays, so only the operation itself can tell.
            let fixture = shop(Value::Null).await;
            let review = fixture.review(asked.clone()).await.unwrap();
            fixture.argo.set_operation(state);
            fixture.assert_refused(&review, IN_PROGRESS).await;
        }
        let fixture = shop(Value::Null).await;
        let review = fixture.review(asked.clone()).await.unwrap();
        fixture.argo.application.lock().unwrap()["operation"] = json!({ "sync": {} });
        let error = fixture.review(asked).await.unwrap_err();
        assert_eq!(error.message, IN_PROGRESS);
        fixture.assert_refused(&review, IN_PROGRESS).await;
    }
}

#[tokio::test]
async fn an_operation_that_starts_during_the_wait_for_the_connection_stops_the_write() {
    let fixture = shop(Value::Null).await;
    let review = fixture.review(request("sync")).await.unwrap();
    let held = fixture.hold_connection().await;
    let ((), ()) = tokio::join!(fixture.assert_refused(&review, IN_PROGRESS), async {
        // Long enough for a check made before the wait to pass.
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        fixture.argo.set_operation(running("2026-12-23T08:00:00Z"));
        drop(held);
    });
}

#[tokio::test]
async fn resource_action_sends_the_reviewed_parameters_once() {
    let fixture = shop(Value::Null).await;
    fixture.argo.set_actions(scale_action("2"));
    let review = fixture.review(scale(json!({}))).await.unwrap();
    assert_eq!(
        review
            .reviewed_request
            .as_ref()
            .and_then(|request| request.resource_action_parameters.clone()),
        Some(json!({ "replicas": "2" })),
        "the review names the default it will send"
    );
    assert!(fixture.execute(&review).await.unwrap().accepted);
    let writes = fixture.argo.writes();
    assert_eq!(writes.len(), 1);
    assert_eq!(
        writes[0].1["resourceActionParameters"],
        json!([{ "name": "replicas", "value": "2" }])
    );
}

#[tokio::test]
async fn resource_action_refuses_a_withdrawn_disabled_or_redefined_action() {
    let mut disabled = scale_action("2");
    disabled[0]["disabled"] = json!(true);
    for (actions, message) in [
        (json!([]), "resource action is not reported by Argo CD"),
        (disabled, "resource action is disabled by Argo CD"),
        (
            scale_action("5"),
            "resource action changed since operation review",
        ),
    ] {
        let fixture = shop(Value::Null).await;
        fixture.argo.set_actions(scale_action("2"));
        let review = fixture
            .review(scale(json!({ "replicas": "3" })))
            .await
            .unwrap();
        fixture.argo.set_actions(actions);
        fixture.assert_refused(&review, message).await;
    }
}

#[tokio::test]
async fn resource_action_review_checks_parameters_against_the_reported_definition() {
    let fixture = shop(Value::Null).await;
    fixture.argo.set_actions(scale_action(""));
    for (parameters, message) in [
        (
            json!({ "replicas": "3", "force": "true" }),
            "resource action parameter is not reported by Argo CD",
        ),
        (json!({}), "required resource action parameters missing"),
        (
            json!({ "replicas": "many" }),
            "resource action parameter replicas does not match its reported type",
        ),
        (
            json!({ "replicas": 3 }),
            "resource action parameters must be string values",
        ),
    ] {
        let error = fixture.review(scale(parameters)).await.unwrap_err();
        assert_eq!(error.message, message);
    }
}

#[tokio::test]
async fn a_lost_answer_is_unconfirmed_and_uses_up_the_review() {
    for status in [NO_ANSWER, 408, 500, 504] {
        let fixture = shop(running("2026-12-23T08:00:00Z")).await;
        let review = fixture.review(request("terminate")).await.unwrap();
        fixture.argo.write_status.store(status, Ordering::SeqCst);
        let error = fixture.execute(&review).await.unwrap_err();
        assert_eq!(error.kind, AppErrorKind::Transport);
        assert!(error.message.contains("unconfirmed"), "{}", error.message);
        let replay = fixture.execute(&review).await.unwrap_err();
        assert_eq!(replay.kind, AppErrorKind::Transport);
        assert!(replay.message.contains("already submitted"));
        assert_eq!(fixture.argo.writes().len(), 1);
    }
}

// Argo CD stores the refresh and then waits for its controller, so a timeout is no refusal.
#[tokio::test]
async fn a_refresh_without_an_answer_is_unconfirmed() {
    for (status, kind) in [
        (NO_ANSWER, AppErrorKind::Transport),
        (504, AppErrorKind::Transport),
        (403, AppErrorKind::ArgoApi),
    ] {
        let fixture = shop(recorded("2026-12-23T08:00:00Z", false)).await;
        let review = fixture.review(request("refresh")).await.unwrap();
        fixture.argo.write_status.store(status, Ordering::SeqCst);
        let error = fixture.execute(&review).await.unwrap_err();
        assert_eq!(error.kind, kind, "{status}");
        assert_eq!(fixture.argo.writes().len(), 1);
    }
}

#[tokio::test]
async fn a_denied_write_is_a_definite_refusal_without_credentials() {
    let fixture = shop(running("2026-12-23T08:00:00Z")).await;
    let review = fixture.review(request("terminate")).await.unwrap();
    fixture.argo.write_status.store(403, Ordering::SeqCst);
    *fixture.argo.write_message.lock().unwrap() =
        "fetch https://robot:hunter2@git.example/shop failed";
    let error = fixture.execute(&review).await.unwrap_err();
    assert_eq!(error.kind, AppErrorKind::ArgoApi);
    assert!(!error.message.contains("hunter2"), "{}", error.message);
}

#[tokio::test]
async fn a_failed_resource_action_is_refused_only_when_argo_cd_never_ran_it() {
    for (status, message, kind) in [
        (
            401,
            "invalid session: token is expired",
            AppErrorKind::ArgoApi,
        ),
        (403, "permission denied", AppErrorKind::ArgoApi),
        // An earlier object of the same action may already be changed.
        (
            401,
            "error patching resource: Unauthorized",
            AppErrorKind::Transport,
        ),
        (
            403,
            "error patching resource: deployments.apps \"web\" is forbidden",
            AppErrorKind::Transport,
        ),
        (
            409,
            "error creating resource: jobs.batch \"web\" already exists",
            AppErrorKind::Transport,
        ),
        (500, "permission denied", AppErrorKind::Transport),
    ] {
        let fixture = shop(Value::Null).await;
        fixture.argo.set_actions(scale_action("2"));
        let review = fixture.review(scale(json!({}))).await.unwrap();
        fixture.argo.write_status.store(status, Ordering::SeqCst);
        *fixture.argo.write_message.lock().unwrap() = message;
        let error = fixture.execute(&review).await.unwrap_err();
        assert_eq!(error.kind, kind, "{status} {message}");
        assert_eq!(fixture.argo.writes().len(), 1);
    }
}
