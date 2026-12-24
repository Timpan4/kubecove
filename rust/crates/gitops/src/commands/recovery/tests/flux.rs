//! What a Flux object proves about one request, without a cluster.
use super::*;
use crate::commands::delivery::flux::object::FluxObject;

const TITLE: &str = "Kustomization flux-system/shop";

/// Generation 2, Ready, with revision `B` applied. `T1` was written and handled.
fn kustomization() -> Value {
    json!({
        "metadata": {
            "name": "shop", "namespace": "flux-system", "uid": "controller-uid", "generation": 2,
            "annotations": { "reconcile.fluxcd.io/requestedAt": T1 },
        },
        "spec": {},
        "status": {
            "observedGeneration": 2,
            "lastHandledReconcileAt": T1,
            "lastAppliedRevision": format!("main@sha1:{B}"),
            "lastAttemptedRevision": format!("main@sha1:{B}"),
            "conditions": [ready("True", "ReconciliationSucceeded", "Applied")],
        },
    })
}

fn ready(status: &str, reason: &str, message: &str) -> Value {
    json!({
        "type": "Ready", "status": status, "reason": reason, "message": message,
        "observedGeneration": 2, "lastTransitionTime": T0,
    })
}

fn judge(action: RecoveryAction, kind: &str, object: Value) -> [RecoveryStage; 4] {
    let request = request(action, kind);
    let reference = controller::reference(CLUSTER, &request.target);
    let object = FluxObject::new(&reference, dynamic(object));
    judged(&Controller::Flux(object), &request)
}

fn reconcile(change: impl FnOnce(&mut Value)) -> [RecoveryStage; 4] {
    let mut object = kustomization();
    change(&mut object);
    judge(RecoveryAction::FluxReconcile, "Kustomization", object)
}

#[test]
fn a_handled_token_with_a_current_ready_condition_is_finished() {
    let stages = reconcile(|_| {});
    assert_eq!(states(&stages), [Stage::Confirmed; 4]);
    assert_eq!(
        stages[3].message,
        format!("{TITLE} reports main@sha1:bbbbbbbbbbbb applied.")
    );
}

// The exit test of the roadmap: an offline controller leaves its old Ready condition in place.
#[test]
fn an_old_ready_condition_is_no_result_while_the_controller_is_offline() {
    let stages = reconcile(|object| object["status"]["lastHandledReconcileAt"] = json!(T0));
    assert_eq!(
        states(&stages),
        [
            Stage::Confirmed,
            Stage::Waiting,
            Stage::Waiting,
            Stage::Waiting
        ]
    );
}

#[test]
fn a_handled_request_that_failed_shows_why_without_credentials() {
    let stages = reconcile(|object| {
        object["status"]["conditions"] = json!([ready(
            "False",
            "BuildFailed",
            "clone https://user:hunter2@git.example/shop failed"
        )]);
        object["status"]["lastAppliedRevision"] = json!(format!("main@sha1:{A}"));
    });
    assert_eq!(
        states(&stages),
        [
            Stage::Confirmed,
            Stage::Confirmed,
            Stage::Failed,
            Stage::Failed
        ]
    );
    assert_eq!(
        stages[2].message,
        format!("{TITLE} failed: BuildFailed: clone https://git.example/shop failed.")
    );
}

#[test]
fn a_ready_condition_that_is_not_a_result_keeps_waiting() {
    let changes: [fn(&mut Value); 5] = [
        // The condition is of the spec before.
        |object| object["metadata"]["generation"] = json!(3),
        |object| object["status"]["conditions"] = json!([ready("Unknown", "Progressing", "")]),
        |object| object["status"]["conditions"] = json!([]),
        |object| {
            object["status"]["conditions"] =
                json!([ready("False", "DependencyNotReady", "infra is not ready")]);
        },
        |object| {
            object["status"]["conditions"] = json!([
                ready("True", "ReconciliationSucceeded", ""),
                { "type": "Reconciling", "status": "True", "observedGeneration": 2 },
            ]);
        },
    ];
    for (index, change) in changes.into_iter().enumerate() {
        let stages = reconcile(change);
        assert_eq!(stages[1].state, Stage::Confirmed, "{index}");
        assert_eq!(stages[2].state, Stage::Waiting, "{index}");
        assert_eq!(stages[3].state, Stage::Waiting, "{index}");
    }
}

// Flux records the token of a suspended object and reconciles nothing.
#[test]
fn a_token_handled_while_suspended_is_no_result() {
    let stages = reconcile(|object| object["spec"]["suspend"] = json!(true));
    assert_eq!(stages[1].state, Stage::Confirmed);
    assert_eq!(stages[2].state, Stage::Unknown);
    assert_ne!(stages[3].state, Stage::Confirmed);
}

#[test]
fn only_a_later_token_supersedes_a_request() {
    let token = |written: Option<&str>, handled: &str| {
        reconcile(|object| {
            object["metadata"]["annotations"] = written.map_or(
                json!({}),
                |written| json!({ "reconcile.fluxcd.io/requestedAt": written }),
            );
            object["status"]["lastHandledReconcileAt"] = json!(handled);
        })[1]
            .state
    };
    assert_eq!(token(Some(T2), T0), Stage::Superseded);
    assert_eq!(token(Some(T2), T2), Stage::Superseded);
    assert_eq!(token(None, "another-client"), Stage::Superseded);
    // Pending when this request was sent, and handled just before it.
    assert_eq!(token(Some(T1), "2026-12-23T09:30:00Z"), Stage::Waiting);
    // Nothing shows that the request was ever stored.
    assert_eq!(token(None, T0), Stage::Unknown);
    assert_eq!(token(Some(T0), T0), Stage::Unknown);
    // Kubernetes answered that it stored the request, whatever the object shows now.
    let accepted = |unconfirmed| {
        let mut object = kustomization();
        object["metadata"]["annotations"] = json!({ "reconcile.fluxcd.io/requestedAt": T2 });
        object["status"]["lastHandledReconcileAt"] = json!(T2);
        let mut request = request(RecoveryAction::FluxReconcile, "Kustomization");
        request.submission_unconfirmed = unconfirmed;
        let reference = controller::reference(CLUSTER, &request.target);
        let object = FluxObject::new(&reference, dynamic(object));
        judged(&Controller::Flux(object), &request)[0].state
    };
    assert_eq!(accepted(false), Stage::Confirmed);
    assert_eq!(accepted(true), Stage::Unknown);
    // Still ours, although another one waits.
    assert_eq!(token(Some(T2), T1), Stage::Confirmed);
}

#[test]
fn a_suspend_completes_when_the_spec_holds_it() {
    let suspend = |change: fn(&mut Value)| {
        let mut object = kustomization();
        object["metadata"]["generation"] = json!(3);
        object["spec"]["suspend"] = json!(true);
        object["status"]["observedGeneration"] = json!(3);
        change(&mut object);
        states(&judge(RecoveryAction::FluxSuspend, "Kustomization", object))
    };
    let done = |acknowledged| {
        [
            Stage::Confirmed,
            acknowledged,
            Stage::Confirmed,
            Stage::NotApplicable,
        ]
    };
    assert_eq!(suspend(|_| {}), done(Stage::Confirmed));
    let unobserved = |object: &mut Value| object["status"]["observedGeneration"] = json!(2);
    assert_eq!(suspend(unobserved), done(Stage::Waiting));
    // Flux never observes the generation of a suspended Kustomization that is not Ready.
    assert_eq!(
        suspend(|object| {
            object["status"]["observedGeneration"] = json!(2);
            object["status"]["conditions"] = json!([ready("False", "BuildFailed", "")]);
        }),
        done(Stage::NotApplicable)
    );
    assert_eq!(
        suspend(|object| object["spec"]["suspend"] = json!(false))[..2],
        [Stage::Confirmed, Stage::Superseded]
    );
    assert_eq!(
        suspend(|object| object["metadata"]["generation"] = json!(2))[..2],
        [Stage::Confirmed, Stage::Unknown]
    );
}

#[test]
fn a_resume_needs_a_result_of_the_resumed_spec() {
    let resume = |generation: i64, observed: i64, condition: i64| {
        let mut object = kustomization();
        object["metadata"]["generation"] = json!(generation);
        object["status"]["observedGeneration"] = json!(observed);
        object["status"]["conditions"][0]["observedGeneration"] = json!(condition);
        states(&judge(RecoveryAction::FluxResume, "Kustomization", object))
    };
    assert_eq!(resume(3, 3, 3), [Stage::Confirmed; 4]);
    // Ready is still the one from before the suspend.
    assert_eq!(resume(3, 2, 1)[1], Stage::Waiting);
    assert_eq!(resume(2, 2, 2)[..2], [Stage::Confirmed, Stage::Unknown]);
}

// Someone else's suspend, resume or edit looks the same, so only a token proves a lost request.
#[test]
fn a_lost_suspend_or_resume_is_never_proven_by_a_change_alone() {
    let lost_at = |generation: i64, action, suspend: bool, written: &str, handled: &str| {
        let mut object = kustomization();
        object["metadata"]["generation"] = json!(generation);
        object["metadata"]["annotations"] = json!({ "reconcile.fluxcd.io/requestedAt": written });
        object["spec"]["suspend"] = json!(suspend);
        object["status"]["observedGeneration"] = json!(3);
        object["status"]["lastHandledReconcileAt"] = json!(handled);
        object["status"]["conditions"][0]["observedGeneration"] = json!(3);
        let mut request = request(action, "Kustomization");
        request.submission_unconfirmed = true;
        if action == RecoveryAction::FluxSuspend {
            request.request_token = None;
        }
        let reference = controller::reference(CLUSTER, &request.target);
        let object = FluxObject::new(&reference, dynamic(object));
        judged(&Controller::Flux(object), &request)
    };
    let lost = |action, suspend, written, handled| lost_at(3, action, suspend, written, handled);
    let (suspend, resume) = (RecoveryAction::FluxSuspend, RecoveryAction::FluxResume);
    for stages in [
        lost(suspend, true, T0, T0),
        // An unrelated edit, or a suspend that was undone.
        lost(suspend, false, T0, T0),
        lost(resume, false, T2, T2),
        lost(resume, true, T0, T0),
        // The spec is still the one from the snapshot.
        lost_at(2, suspend, false, T0, T0),
    ] {
        assert_eq!(states(&stages)[..3], [Stage::Unknown; 3]);
        // The evidence shows that the object was read, which ends the wait for the request.
        assert_ne!(stages[0].evidence, []);
    }
    assert_eq!(states(&lost(resume, false, T1, T1)), [Stage::Confirmed; 4]);
    assert_eq!(lost(resume, false, T2, T1)[0].state, Stage::Confirmed);
    // Its token shows that it was stored, and the spec that it was undone.
    assert_eq!(lost(resume, true, T1, T0)[1].state, Stage::Superseded);
}

#[test]
fn a_source_delivers_an_artifact_and_no_workload() {
    let mut object = kustomization();
    object["status"]["artifact"] = json!({ "revision": format!("main@sha1:{B}") });
    let request = request(RecoveryAction::FluxReconcile, "GitRepository");
    let reference = controller::reference(CLUSTER, &request.target);
    let source = Controller::Flux(FluxObject::new(&reference, dynamic(object)));
    assert_eq!(states(&judged(&source, &request)), [Stage::Confirmed; 4]);
    assert!(matches!(
        source.operation(&request).basis,
        Basis::NoWorkload(_)
    ));
}
