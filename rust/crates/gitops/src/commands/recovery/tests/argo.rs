//! What an Application proves about one operation, without a cluster.
use super::*;
use crate::commands::delivery::argo::report::Report;

/// An operation that started at `T1` and applied `B`.
fn application() -> Value {
    json!({
        "metadata": { "name": "shop", "namespace": "argocd", "uid": "controller-uid" },
        "spec": {
            "source": { "repoURL": "https://git.example/shop.git" },
            "destination": { "server": "https://kubernetes.default.svc", "namespace": "prod" },
        },
        "status": {
            "reconciledAt": "2026-12-23T10:00:30Z",
            "sync": { "status": "Synced", "revision": B },
            "operationState": {
                "phase": "Succeeded",
                "startedAt": T1,
                "finishedAt": "2026-12-23T10:00:20Z",
                "operation": { "sync": { "revision": B } },
                "syncResult": { "revision": B },
            },
        },
    })
}

fn controller(app: Value) -> Controller {
    let app = dynamic(app);
    let object = Report::new(CLUSTER, &app).object;
    Controller::Argo { object, app }
}

pub(super) fn judge(
    action: RecoveryAction,
    ask: impl FnOnce(&mut RecoveryRequest),
    change: impl FnOnce(&mut Value),
) -> [RecoveryStage; 4] {
    let mut app = application();
    change(&mut app);
    let mut request = request(action, "Application");
    ask(&mut request);
    judged(&controller(app), &request)
}

fn sync(change: impl FnOnce(&mut Value)) -> [RecoveryStage; 4] {
    judge(RecoveryAction::ArgoSync, |_| {}, change)
}

#[test]
fn each_phase_of_a_new_operation_is_a_different_claim() {
    use Stage::{Confirmed, Failed, Unknown, Waiting};
    for (phase, finished, revision) in [
        ("Running", Waiting, Waiting),
        ("Terminating", Waiting, Waiting),
        ("Succeeded", Confirmed, Confirmed),
        ("Failed", Failed, Failed),
        ("Error", Failed, Failed),
        ("Paused", Unknown, Unknown),
    ] {
        let stages = sync(|app| app["status"]["operationState"]["phase"] = json!(phase));
        assert_eq!(
            states(&stages),
            [Confirmed, Confirmed, finished, revision],
            "{phase}"
        );
    }
}

#[test]
fn a_failure_shows_its_message_without_credentials() {
    let stages = sync(|app| {
        app["status"]["operationState"]["phase"] = json!("Error");
        app["status"]["operationState"]["message"] =
            json!("fetch https://user:hunter2@git.example/shop.git denied.");
    });
    assert_eq!(
        stages[2].message,
        "The operation ended as Error: fetch https://git.example/shop.git denied."
    );
}

// The operation in the status is the one from the snapshot. Its success is no result.
#[test]
fn an_offline_controller_leaves_the_operation_pending() {
    let earlier = |app: &mut Value| app["status"]["operationState"]["startedAt"] = json!(T0);
    let stages = sync(|app| {
        earlier(app);
        app["operation"] = json!({ "sync": { "revision": B } });
    });
    assert_eq!(
        states(&stages),
        [
            Stage::Confirmed,
            Stage::Waiting,
            Stage::Waiting,
            Stage::Waiting
        ]
    );
    // Argo CD accepted it, and only a lost answer leaves that open.
    let accepted = sync(earlier);
    assert_eq!(
        states(&accepted),
        [
            Stage::Confirmed,
            Stage::Unknown,
            Stage::Unknown,
            Stage::Unknown
        ]
    );
    let lost = judge(
        RecoveryAction::ArgoSync,
        |request| request.submission_unconfirmed = true,
        earlier,
    );
    assert_eq!(states(&lost), [Stage::Unknown; 4]);
    // The stage that decides the summary says what the Application shows, and the first one keeps
    // the evidence that ends the wait of a client.
    assert_eq!(accepted[1].message, lost[0].message);
    assert_eq!(accepted[0].evidence, lost[0].evidence);
    assert_ne!(accepted[0].evidence, []);
}

#[test]
fn a_later_operation_is_not_taken_for_this_one() {
    let superseded = |stages: [RecoveryStage; 4]| {
        // Argo CD answered that it accepted the operation, whatever the Application shows now.
        assert_eq!(stages[0].state, Stage::Confirmed, "{stages:?}");
        assert_eq!(stages[1].state, Stage::Superseded, "{stages:?}");
        assert_eq!(stages[2].state, Stage::Unknown);
    };
    superseded(sync(|app| {
        app["status"]["operationState"]["operation"]["initiatedBy"] = json!({ "automated": true });
    }));
    let lost = judge(
        RecoveryAction::ArgoSync,
        |request| request.submission_unconfirmed = true,
        |app| {
            app["status"]["operationState"]["operation"]["initiatedBy"] =
                json!({ "automated": true });
        },
    );
    assert_eq!(lost[0].state, Stage::Unknown);
    // An operation between the snapshot and the latest one is in the history.
    superseded(sync(|app| {
        app["status"]["operationState"]["startedAt"] = json!(T2);
        app["status"]["history"] = json!([
            { "id": 1, "deployStartedAt": T0 },
            { "id": 2, "deployStartedAt": T1 },
            { "id": 3, "deployStartedAt": T2 },
        ]);
    }));
    // An earlier report acknowledged another start.
    superseded(judge(
        RecoveryAction::ArgoSync,
        |request| request.request_token = Some(T1.into()),
        |app| app["status"]["operationState"]["startedAt"] = json!(T2),
    ));
    let same = judge(
        RecoveryAction::ArgoSync,
        |request| request.request_token = Some(T1.into()),
        |app| app["status"]["history"] = json!([{ "id": 2, "deployStartedAt": T1 }]),
    );
    assert_eq!(states(&same), [Stage::Confirmed; 4]);
}

#[test]
fn several_sources_keep_their_order() {
    let several = |applied: [&str; 2]| {
        judge(
            RecoveryAction::ArgoSync,
            |request| request.intended_revisions = vec![A.into(), B.into()],
            |app| app["status"]["operationState"]["syncResult"] = json!({ "revisions": applied }),
        )
    };
    assert_eq!(several([A, B])[3].state, Stage::Confirmed);
    let swapped = several([B, A]);
    assert_eq!(swapped[2].state, Stage::Confirmed);
    assert_ne!(swapped[3].state, Stage::Confirmed);
}

#[test]
fn a_dry_run_delivers_nothing() {
    let mut app = application();
    app["status"]["operationState"]["operation"]["sync"]["dryRun"] = json!(true);
    let request = request(RecoveryAction::ArgoSync, "Application");
    let controller = controller(app);
    assert_eq!(judged(&controller, &request)[3].state, Stage::NotApplicable);
    let basis = controller.operation(&request).basis;
    assert!(matches!(basis, Basis::NoWorkload(_)));
}

#[test]
fn a_termination_ends_the_operation_that_ran_before_it() {
    let submit = |phase: &str, started: &str, before: &str, unconfirmed: bool| {
        judge(
            RecoveryAction::ArgoTerminate,
            |request| {
                request.submission_unconfirmed = unconfirmed;
                request.snapshot.operation = RecoveryOperationMark {
                    id: Some(T1.into()),
                    phase: Some(before.into()),
                };
            },
            |app| {
                app["status"]["operationState"]["phase"] = json!(phase);
                app["status"]["operationState"]["startedAt"] = json!(started);
            },
        )
    };
    let terminate =
        |phase: &str, started: &str, before: &str| submit(phase, started, before, false);
    let ended = terminate("Failed", T1, "Running");
    assert_eq!(ended[2].state, Stage::Confirmed);
    assert_eq!(
        ended[2].message,
        "The operation ended as Failed, and resources it already applied may remain."
    );
    assert_eq!(
        terminate("Terminating", T1, "Running")[2].state,
        Stage::Waiting
    );
    // Nothing shows the termination, although Argo CD accepted it.
    for (phase, before) in [("Running", "Running"), ("Succeeded", "Succeeded")] {
        let accepted = states(&terminate(phase, T1, before));
        assert_eq!(accepted[..2], [Stage::Confirmed, Stage::Unknown], "{phase}");
        let lost = states(&submit(phase, T1, before, true));
        assert_eq!(lost[..2], [Stage::Unknown; 2], "{phase}");
    }
    // A new operation runs, so the old one does not.
    assert_eq!(
        terminate("Running", T2, "Running")[2].state,
        Stage::Confirmed
    );
}
