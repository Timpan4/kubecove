//! Failure modes covered: a revision credited to a source that did not produce it, and a source
//! that Argo CD never compared, or a failed sync before an unrelated commit, shown as delivered.
use super::*;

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
fn a_revision_of_another_source_is_not_credited_to_the_current_one() {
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
        // Argo CD compared the current charts and found nothing to sync.
        assert_eq!(controller.state, DeliveryState::Delivered, "{deployed:?}");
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
fn a_replaced_source_is_delivered_only_when_argo_cd_compared_the_new_one() {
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
        (DeliveryState::Delivered, None)
    );
    let compared = app["status"]["sync"]
        .as_object_mut()
        .expect("sync")
        .remove("comparedTo")
        .expect("comparedTo");
    assert_eq!(assembled(&app, &json!([])).state, DeliveryState::Unverified);
    // The comparison is of the old source, so it says nothing about the new one.
    app["status"]["sync"]["comparedTo"] = compared;
    app["status"]["sync"]["comparedTo"]["source"]["repoURL"] = json!("https://git.example/old.git");
    assert_eq!(assembled(&app, &json!([])).state, DeliveryState::Unverified);
}

#[test]
fn a_failed_sync_is_not_hidden_by_a_later_commit_that_changes_nothing() {
    // `bbb` applied its objects and a hook failed, so Argo CD wrote no history for it.
    let read = |phase: &str, compared: &str| {
        let app = shop(&json!({ "status": {
            "sync": { "status": "Synced", "revision": compared },
            "operationState": { "phase": phase, "syncResult": { "revision": "bbb" } },
        } }));
        assembled(&app, &json!([]))
    };
    assert_eq!(read("Failed", "bbb").state, DeliveryState::Failed);
    for phase in ["Failed", "Error"] {
        let later = read(phase, "ccc");
        assert_eq!(later.state, DeliveryState::Unverified, "{phase}");
        assert!(
            later.gaps[0]
                .message
                .contains("last sync, of another one, failed")
        );
    }
    assert_eq!(read("Succeeded", "ccc").state, DeliveryState::Delivered);
    // The completed sync of `aaa` is what Argo CD compares again.
    assert_eq!(read("Failed", "aaa").state, DeliveryState::Delivered);

    let mut app = compared(&json!({ "status": { "operationState": { "phase": "Failed" } } }));
    for report in ["/status/history/1", "/status/operationState/syncResult"] {
        app.pointer_mut(report).expect("report")["source"] =
            json!({ "repoURL": "https://git.example/old.git", "path": "prod" });
    }
    assert_eq!(assembled(&app, &json!([])).state, DeliveryState::Unverified);
}

#[test]
fn a_changed_number_of_sources_is_delivered_once_argo_cd_compared_them() {
    let one = json!({ "repoURL": "https://git.example/a.git", "path": "." });
    let two = json!([one, { "repoURL": "https://git.example/b.git", "path": "." }]);
    let grown = shop(&json!({
        "spec": { "source": null, "sources": two },
        "status": {
            "sync": { "status": "Synced", "revision": null, "revisions": ["abc", "def"],
                      "comparedTo": { "sources": two } },
            "history": [{ "id": 3, "revision": "aaa", "source": one }],
        },
    }));
    let mut shrunk = shop(&json!({
        "spec": { "source": one },
        "status": {
            "sync": { "status": "Synced", "revision": "abc" },
            "history": [{ "id": 3, "revisions": ["abc", "def"], "sources": two }],
        },
    }));
    shrunk["status"]["sync"]["comparedTo"] = json!({ "source": shrunk["spec"]["source"] });
    for app in [grown, shrunk] {
        assert_eq!(assembled(&app, &json!([])).state, DeliveryState::Delivered);
    }
}
