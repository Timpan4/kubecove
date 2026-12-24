//! Whose operation an Application shows. A colleague can sync while our answer is lost, and Argo CD
//! rewrites a genuine sync of ours before it stores it.
use super::argo::judge;
use super::*;

/// The sync of a Kubernetes review, which names every option.
fn kubernetes() -> Value {
    json!({
        "revision": null, "resources": [], "prune": true, "dryRun": null,
        "syncOptions": { "items": ["CreateNamespace=true"] },
    })
}

/// The sync of a connected review, which leaves the options to the server.
fn connected() -> Value {
    json!({ "revision": "release", "resources": [], "prune": true, "dryRun": false })
}

/// The Application after `ran` with `reviewed`, submitted at `T1` like the operation started.
fn after(
    reviewed: Value,
    ran: Value,
    ask: impl FnOnce(&mut RecoveryRequest),
    change: impl FnOnce(&mut Value),
) -> [RecoveryStage; 4] {
    judge(
        RecoveryAction::ArgoSync,
        |request| {
            request.reviewed_sync = Some(reviewed);
            ask(request);
        },
        |app| {
            app["spec"]["syncPolicy"] = json!({ "syncOptions": ["CreateNamespace=true"] });
            app["status"]["operationState"]["operation"]["sync"] = ran;
            change(app);
        },
    )
}

fn lost(request: &mut RecoveryRequest) {
    request.submission_unconfirmed = true;
}

#[test]
fn a_genuine_sync_is_confirmed_in_the_form_argo_cd_stores() {
    let options = json!(["CreateNamespace=true"]);
    // Kubernetes keeps what was patched, without the defaults.
    let patched = json!({ "prune": true, "syncOptions": options });
    let stages = after(kubernetes(), patched, |_| {}, |_| {});
    assert_eq!(states(&stages), [Stage::Confirmed; 4], "{stages:?}");

    // The server resolves the branch and adds the source and the Application's options.
    let stored = json!({
        "revision": B, "prune": true, "syncOptions": options,
        "source": { "repoURL": "https://git.example/shop.git" },
    });
    let stages = after(connected(), stored, |_| {}, |_| {});
    assert_eq!(states(&stages), [Stage::Confirmed; 4], "{stages:?}");
}

#[test]
fn a_sync_with_other_settings_is_not_ours() {
    let selected = json!([{ "group": "apps", "kind": "Deployment", "name": "api" }]);
    for ran in [
        json!({ "syncOptions": ["CreateNamespace=true"] }),
        json!({ "prune": true }),
        json!({ "prune": true, "syncOptions": ["CreateNamespace=true"], "dryRun": true }),
        json!({ "prune": true, "syncOptions": ["CreateNamespace=true"], "resources": selected }),
        json!({
            "prune": true, "syncOptions": ["CreateNamespace=true"], "syncStrategy": { "apply": {} },
        }),
        json!({
            "prune": true, "syncOptions": ["CreateNamespace=true"],
            "syncStrategy": { "hook": { "force": true } },
        }),
    ] {
        // Argo CD stored an accepted sync, also when another one ran since.
        for (unconfirmed, accepted) in [(true, Stage::Unknown), (false, Stage::Confirmed)] {
            let stages = after(
                kubernetes(),
                ran.clone(),
                |request| request.submission_unconfirmed = unconfirmed,
                |_| {},
            );
            assert_eq!(
                states(&stages),
                [accepted, Stage::Superseded, Stage::Unknown, Stage::Unknown],
                "{ran}"
            );
        }
    }
    // A commit is never resolved to another one.
    let stages = after(
        json!({ "revision": A }),
        json!({ "revision": B, "syncOptions": ["CreateNamespace=true"] }),
        lost,
        |_| {},
    );
    assert_eq!(stages[1].state, Stage::Superseded);
}

#[test]
fn an_identical_sync_after_a_lost_answer_is_not_claimed() {
    let ran = json!({ "prune": true, "syncOptions": ["CreateNamespace=true"] });
    let stages = after(kubernetes(), ran.clone(), lost, |_| {});
    assert_eq!(states(&stages), [Stage::Unknown; 4]);
    assert_eq!(
        stages[0].message,
        "An operation with the same settings ran. KubeCove cannot tell whether it is this request."
    );
    assert_eq!(stages[2].message, "That operation ended as Succeeded.");

    // While it runs or waits, a client keeps its block.
    let running = after(kubernetes(), ran.clone(), lost, |app| {
        app["status"]["operationState"]["phase"] = json!("Running");
    });
    let waiting = after(kubernetes(), ran.clone(), lost, |app| {
        app["status"]["operationState"]["startedAt"] = json!(T0);
        app["operation"] = json!({ "sync": ran });
    });
    for stages in [running, waiting] {
        assert_eq!(stages[0].state, Stage::Unknown, "{stages:?}");
        assert_eq!(stages[2].state, Stage::Waiting, "{stages:?}");
    }
}

#[test]
fn an_accepted_sync_with_unexplained_settings_stays_accepted() {
    // The review left the options to the server, and the Application explains none like these.
    let ran = json!({ "revision": B, "prune": true, "syncOptions": ["Replace=true"] });
    let accepted = after(connected(), ran.clone(), |_| {}, |_| {});
    assert_eq!(
        states(&accepted),
        [
            Stage::Confirmed,
            Stage::Unknown,
            Stage::Unknown,
            Stage::Unknown
        ]
    );
    let lost = after(connected(), ran, lost, |_| {});
    assert_eq!(states(&lost), [Stage::Unknown; 4]);
    assert_eq!(accepted[1].message, lost[0].message);
    assert_eq!(accepted[0].evidence, lost[0].evidence);
}

#[test]
fn two_new_operations_are_noticed_without_an_earlier_one() {
    let ran = json!({ "prune": true, "syncOptions": ["CreateNamespace=true"] });
    let two = |unconfirmed: bool| {
        after(
            kubernetes(),
            ran.clone(),
            |request| {
                request.submission_unconfirmed = unconfirmed;
                request.snapshot.operation.id = None;
            },
            |app| {
                app["status"]["operationState"]["startedAt"] = json!(T2);
                app["status"]["history"] = json!([
                    { "id": 1, "deployStartedAt": T1 },
                    { "id": 2, "deployStartedAt": T2 },
                ]);
            },
        )
    };
    let unconfirmed = two(true);
    assert_eq!(states(&unconfirmed), [Stage::Unknown; 4]);
    assert_eq!(
        unconfirmed[0].message,
        "More than one operation started since this request was sent, so KubeCove cannot tell which one is this request."
    );
    assert_eq!(two(false)[1].state, Stage::Superseded);
}

#[test]
fn an_operation_from_before_the_submission_is_not_ours() {
    let ran = json!({ "prune": true, "syncOptions": ["CreateNamespace=true"] });
    for (submitted, acknowledged) in [
        ("2026-12-23T10:02:01Z", Stage::Unknown),
        // The clocks of the client and Argo CD can differ by this much.
        ("2026-12-23T10:02:00Z", Stage::Confirmed),
    ] {
        let stages = after(
            kubernetes(),
            ran.clone(),
            |request| request.submitted_at = submitted.into(),
            |_| {},
        );
        assert_eq!(stages[0].state, Stage::Confirmed, "{submitted}");
        assert_eq!(stages[1].state, acknowledged, "{submitted}");
    }
}
