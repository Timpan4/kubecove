//! What a confirmed operation writes, in which order, and how it ends.
use super::*;
use crate::models::{
    HelmReleaseCondition as Status, PlanItemOutcomeState as Outcome, PlanRunState,
};

const CONFIG_MAPS: &str = "/api/v1/namespaces/apps/configmaps";
const RECORD_1: &str = "/api/v1/namespaces/apps/secrets/sh.helm.release.v1.web.v1";
const RECORD_2: &str = "/api/v1/namespaces/apps/secrets/sh.helm.release.v1.web.v2";

fn states(run: &HelmOperationRun) -> Vec<Outcome> {
    run.items.iter().map(|item| item.state).collect()
}

#[tokio::test]
async fn an_upgrade_records_first_then_changes_the_objects_and_supersedes_last() {
    let mut lab = Lab::deployed("ssa");
    lab.renderer.hooks = vec![migration("pre-upgrade", &["hook-succeeded"])];
    let preview = lab.reviewed(upgrade()).await;
    let calls = lab.renderer.calls();
    let run = lab.run(&preview).await;

    assert_eq!(
        lab.writes(),
        [
            format!("POST {SECRETS}"),
            format!("POST {JOBS}"),
            format!("DELETE {JOBS}/migrate"),
            format!("PATCH {SETTINGS}"),
            format!("DELETE {RETIRED}"),
            format!("PUT {RECORD_2}"),
            format!("PUT {RECORD_1}"),
        ]
    );
    assert_eq!(run.state, PlanRunState::Completed);
    assert_eq!(
        states(&run),
        [Outcome::Applied, Outcome::Unchanged, Outcome::Applied]
    );
    assert_eq!(run.record.status, Status::Deployed);
    assert_eq!(run.record.revision, Some(2));
    assert_eq!(lab.status(2).as_deref(), Some("deployed"));
    assert_eq!(lab.status(1).as_deref(), Some("superseded"));
    let release = lab.stored(2).unwrap();
    assert_eq!(release["hooks"][0]["last_run"]["phase"], "Succeeded");
    assert_eq!(release["apply_method"], "ssa");
    assert_eq!(lab.renderer.calls(), calls, "nothing is rendered again");
    let settings = lab.api().objects[SETTINGS].clone();
    assert_eq!(settings["data"]["mode"], "new");

    // A used review never runs again.
    let writes = lab.writes().len();
    let error = lab.start(&preview).await.unwrap_err();
    assert_eq!(error.kind, AppErrorKind::ConfirmationRequired);
    assert!(!error.message.starts_with("Nothing was written."));
    assert_eq!(lab.writes().len(), writes);
}

#[tokio::test]
async fn an_install_creates_its_namespace_before_the_record() {
    let lab = Lab::empty();
    lab.api().objects.clear();
    let preview = lab
        .reviewed(HelmOperationIntent::Install {
            chart_digest: DIGEST.into(),
            values_yaml: String::new(),
            create_namespace: true,
        })
        .await;
    let run = lab.run(&preview).await;
    assert_eq!(run.state, PlanRunState::Completed, "{run:?}");
    assert_eq!(
        lab.writes(),
        [
            "POST /api/v1/namespaces".to_owned(),
            format!("POST {SECRETS}"),
            format!("POST {CONFIG_MAPS}"),
            format!("POST {SECRETS}"),
            format!("PUT {RECORD_1}"),
        ]
    );
    assert!(lab.api().objects.contains_key(CREDENTIALS));
    assert_eq!(lab.status(1).as_deref(), Some("deployed"));
}

#[tokio::test]
async fn an_install_records_three_way_patches_for_the_next_upgrade() {
    let mut lab = Lab::empty();
    let preview = lab.reviewed(install()).await;
    assert_eq!(lab.run(&preview).await.state, PlanRunState::Completed);
    assert_eq!(lab.stored(1).unwrap()["apply_method"], "csa");

    lab.renderer.objects[0] = settings("changed");
    let installed = lab.writes();
    let preview = lab.preview(upgrade()).await.unwrap();
    assert_eq!(preview.blocked_reason, None);
    assert_eq!(lab.writes(), installed, "upgrade review writes nothing");
    assert_eq!(lab.renderer.calls().last(), Some(&"patch"));
    assert_eq!(lab.run(&preview).await.state, PlanRunState::Completed);
    assert_eq!(lab.api().objects[SETTINGS]["data"]["mode"], "changed");
}

#[tokio::test]
async fn recreating_an_object_changes_the_next_revisions_method() {
    let lab = Lab::deployed("ssa");
    lab.api().objects.remove(SETTINGS);
    let preview = lab.reviewed(upgrade()).await;
    assert_eq!(lab.run(&preview).await.state, PlanRunState::Completed);
    assert!(lab.writes().contains(&format!("POST {CONFIG_MAPS}")));
    assert_eq!(lab.stored(2).unwrap()["apply_method"], "csa");
}

#[tokio::test]
async fn a_missing_object_is_created_only_if_its_name_is_still_free() {
    let rollback_lab = Lab::deployed("ssa");
    rollback_lab.record(&stored_release(1, "superseded", "ssa", &[settings("old")]));
    rollback_lab.record(&stored_release(
        2,
        "deployed",
        "ssa",
        &[credentials(MARKER)],
    ));
    for (lab, intent) in [
        (Lab::empty(), install()),
        (Lab::deployed("ssa"), upgrade()),
        (rollback_lab, rollback(1, 2)),
    ] {
        lab.api().objects.remove(SETTINGS);
        lab.api().denied.push("patch configmaps");
        let preview = lab.reviewed(intent).await;
        let api = Arc::clone(&lab.api);
        lab.reply(
            &format!("POST {SECRETS}"),
            Reply::Meanwhile(Box::new(move || {
                api.lock().unwrap().insert(owned(settings("concurrent")));
            })),
        );
        let run = lab.run(&preview).await;
        assert_eq!(run.items[0].state, Outcome::Failed);
        assert_eq!(lab.writes()[1], format!("POST {CONFIG_MAPS}"));
        assert_eq!(lab.api().objects[SETTINGS]["data"]["mode"], "concurrent");
    }
}

#[tokio::test]
async fn losing_the_cleanup_answer_stops_successful_and_failed_hooks() {
    for (policy, condition) in [("hook-succeeded", None), ("hook-failed", Some("Failed"))] {
        let mut lab = Lab::deployed("ssa");
        lab.renderer.hooks = vec![migration("pre-upgrade", &[policy])];
        lab.api().job_ends = condition;
        let preview = lab.reviewed(upgrade()).await;
        lab.reply(&format!("DELETE {JOBS}/migrate"), Reply::StoredThenLost);
        let run = lab.run(&preview).await;
        assert_eq!(run.hooks[0].state, Outcome::Unconfirmed);
        assert!(run.message.contains("One change is unconfirmed"));
        assert_eq!(run.record.status, Status::Failed);
        assert_eq!(
            lab.writes(),
            [
                format!("POST {SECRETS}"),
                format!("POST {JOBS}"),
                format!("DELETE {JOBS}/migrate"),
                format!("PUT {RECORD_2}"),
            ]
        );
    }
}

#[tokio::test]
async fn a_record_that_someone_else_created_first_means_no_object_write() {
    let lab = Lab::deployed("ssa");
    let preview = lab.reviewed(upgrade()).await;
    lab.reply(
        &format!("POST {SECRETS}"),
        Reply::Status(409, "it already exists".into()),
    );
    let run = lab.run(&preview).await;
    assert_eq!(lab.writes(), [format!("POST {SECRETS}")]);
    assert_eq!(run.state, PlanRunState::Partial);
    assert_eq!(run.record.state, Outcome::Failed);
    assert_eq!(
        states(&run),
        [Outcome::NotStarted, Outcome::Unchanged, Outcome::NotStarted]
    );
}

#[tokio::test]
async fn an_ambiguous_record_is_not_sent_again_and_nothing_follows() {
    let lab = Lab::deployed("ssa");
    let preview = lab.reviewed(upgrade()).await;
    lab.reply(&format!("POST {SECRETS}"), Reply::StoredThenLost);
    let run = lab.run(&preview).await;
    assert_eq!(lab.writes(), [format!("POST {SECRETS}")]);
    assert_eq!(run.record.state, Outcome::Unconfirmed);
}

#[tokio::test]
async fn an_ambiguous_write_ends_the_run_and_is_never_sent_again() {
    let lab = Lab::deployed("ssa");
    let preview = lab.reviewed(upgrade()).await;
    lab.reply(&format!("PATCH {SETTINGS}"), Reply::StoredThenLost);
    let run = lab.run(&preview).await;
    assert_eq!(
        lab.writes(),
        [
            format!("POST {SECRETS}"),
            format!("PATCH {SETTINGS}"),
            format!("PUT {RECORD_2}"),
        ]
    );
    assert_eq!(run.state, PlanRunState::Partial);
    assert_eq!(
        states(&run),
        [
            Outcome::Unconfirmed,
            Outcome::Unchanged,
            Outcome::NotStarted
        ]
    );
    assert_eq!(lab.status(2).as_deref(), Some("failed"));
    // The revision that ran before stays the deployed one.
    assert_eq!(lab.status(1).as_deref(), Some("deployed"));
}

#[tokio::test]
async fn a_failed_hook_stops_the_run_and_rolls_nothing_back() {
    let mut lab = Lab::deployed("ssa");
    lab.renderer.hooks = vec![migration("pre-upgrade", &[])];
    lab.api().job_ends = Some("Failed");
    let preview = lab.reviewed(upgrade()).await;
    let run = lab.run(&preview).await;
    assert_eq!(
        lab.writes(),
        [
            format!("POST {SECRETS}"),
            format!("POST {JOBS}"),
            format!("PUT {RECORD_2}"),
        ]
    );
    assert_eq!(run.state, PlanRunState::Partial);
    assert_eq!(run.hooks[0].state, Outcome::Failed);
    assert_eq!(
        run.hooks[0].message.as_deref(),
        Some("Job failed: BackoffLimitExceeded. The objects were not changed.")
    );
    assert_eq!(
        run.message,
        "A hook failed, so the later steps were not started. The release is recorded as failed."
    );
    assert_eq!(run.record.status, Status::Failed);
    assert_eq!(
        lab.stored(2).unwrap()["hooks"][0]["last_run"]["phase"],
        "Failed"
    );
}

#[tokio::test]
async fn a_hook_replaces_the_object_that_its_earlier_run_left() {
    let mut lab = Lab::deployed("ssa");
    lab.renderer.hooks = vec![migration("pre-upgrade", &[])];
    lab.api().insert(earlier_migration());
    let preview = lab.reviewed(upgrade()).await;
    assert_eq!(
        preview.hooks[0].cleanup,
        "Deletes the existing Job apps/migrate of this release first. The new object is deleted before the next run."
    );
    let run = lab.run(&preview).await;
    assert_eq!(run.state, PlanRunState::Completed, "{run:?}");
    assert_eq!(
        lab.writes()[1..3],
        [format!("DELETE {JOBS}/migrate"), format!("POST {JOBS}")]
    );
}

#[tokio::test]
async fn an_unlabeled_hook_of_the_previous_revision_is_replaced() {
    let mut lab = Lab::deployed("ssa");
    lab.renderer.hooks = vec![migration("pre-upgrade", &[])];
    lab.left_behind(json!({}));
    let preview = lab.reviewed(upgrade()).await;
    assert!(
        preview.hooks[0]
            .cleanup
            .starts_with("Deletes the existing Job apps/migrate of this release first."),
        "{}",
        preview.hooks[0].cleanup
    );
    let run = lab.run(&preview).await;
    assert_eq!(run.state, PlanRunState::Completed, "{run:?}");
    assert_eq!(
        lab.writes()[1..3],
        [format!("DELETE {JOBS}/migrate"), format!("POST {JOBS}")]
    );
}

#[tokio::test]
async fn a_hook_object_that_changes_hands_during_the_run_is_not_deleted() {
    let mut lab = Lab::deployed("ssa");
    lab.renderer.hooks = vec![migration("pre-upgrade", &[])];
    lab.api().insert(earlier_migration());
    let preview = lab.reviewed(upgrade()).await;
    let api = Arc::clone(&lab.api);
    lab.reply(
        &format!("POST {SECRETS}"),
        Reply::Meanwhile(Box::new(move || {
            let job = format!("{JOBS}/migrate");
            api.lock().unwrap().edit(&job, |object| {
                object["metadata"]["labels"] = json!({});
            });
        })),
    );
    let run = lab.run(&preview).await;
    assert_eq!(run.hooks[0].state, Outcome::Failed);
    assert_eq!(
        lab.writes(),
        [format!("POST {SECRETS}"), format!("PUT {RECORD_2}")]
    );
}

#[tokio::test]
async fn a_rollback_from_an_unfinished_upgrade_says_so_and_records_a_new_revision() {
    let lab = Lab::deployed("ssa");
    let age = Some(Duration::from_hours(3));
    let newer = [settings("newer")];
    lab.record_since(&stored_release(2, "pending-upgrade", "ssa", &newer), age);
    let preview = lab.reviewed(rollback(1, 2)).await;
    assert_eq!(
        preview.notices[0],
        "Revision 2 is an unfinished upgrade. Another Helm client can still be working on it. Roll back only when you know that none is."
    );
    let runs = Arc::clone(&lab.runs);
    lab.reply(
        &format!("POST {SECRETS}"),
        Reply::Meanwhile(Box::new(move || assert!(runs.works_on(&target())))),
    );
    let run = lab.run(&preview).await;
    assert_eq!(run.state, PlanRunState::Completed, "{run:?}");
    assert!(!lab.runs.works_on(&target()));
    assert_eq!(lab.status(3).as_deref(), Some("deployed"));
    assert_eq!(lab.status(1).as_deref(), Some("superseded"));
}

#[tokio::test]
async fn a_stop_lets_the_step_in_flight_finish_and_starts_no_other() {
    let lab = Lab::deployed("ssa");
    let preview = lab.reviewed(upgrade()).await;
    let runs = Arc::clone(&lab.runs);
    lab.reply(
        &format!("PATCH {SETTINGS}"),
        Reply::Meanwhile(Box::new(move || {
            let run = runs.list().remove(0);
            assert_eq!(
                runs.stop(&run.run_id).unwrap().state,
                PlanRunState::Stopping
            );
        })),
    );
    let run = lab.run(&preview).await;
    assert_eq!(run.state, PlanRunState::Stopped);
    assert_eq!(
        states(&run),
        [Outcome::Applied, Outcome::Unchanged, Outcome::NotStarted]
    );
    assert_eq!(lab.status(2).as_deref(), Some("failed"));
    assert!(lab.api().objects.contains_key(RETIRED));
}

#[tokio::test]
async fn a_session_that_ends_sends_nothing_more() {
    let lab = Lab::deployed("ssa");
    let preview = lab.reviewed(upgrade()).await;
    let runs = Arc::clone(&lab.runs);
    lab.reply(
        &format!("PATCH {SETTINGS}"),
        Reply::Meanwhile(Box::new(move || runs.close())),
    );
    let run = lab.run(&preview).await;
    assert_eq!(
        lab.writes(),
        [format!("POST {SECRETS}"), format!("PATCH {SETTINGS}")]
    );
    assert_eq!(run.state, PlanRunState::Partial);
    assert_eq!(run.record.status, Status::PendingUpgrade);
    assert_eq!(run.record.state, Outcome::NotStarted);
    assert_eq!(lab.status(2).as_deref(), Some("pending-upgrade"));
}

#[tokio::test]
async fn an_object_that_changes_during_the_run_is_left_alone() {
    let lab = Lab::deployed("ssa");
    let preview = lab.reviewed(upgrade()).await;
    let api = Arc::clone(&lab.api);
    lab.reply(
        &format!("POST {SECRETS}"),
        Reply::Meanwhile(Box::new(move || {
            api.lock()
                .unwrap()
                .edit(SETTINGS, |object| object["data"]["mode"] = json!("theirs"));
        })),
    );
    let run = lab.run(&preview).await;
    assert_eq!(run.items[0].state, Outcome::Failed);
    assert_eq!(lab.api().objects[SETTINGS]["data"]["mode"], json!("theirs"));
    assert!(lab.api().objects.contains_key(RETIRED));
}

#[tokio::test]
async fn a_rollback_applies_the_stored_manifest_as_a_new_revision() {
    let lab = Lab::deployed("ssa");
    let current = [settings("newer"), credentials(MARKER)];
    lab.record(&stored_release(1, "superseded", "ssa", &[settings("old")]));
    lab.record(&stored_release(2, "deployed", "ssa", &current));
    lab.api()
        .edit(SETTINGS, |object| object["data"]["mode"] = json!("newer"));
    let preview = lab.reviewed(rollback(1, 2)).await;
    assert!(preview.notices[0].contains("does not restore data"));
    assert!(preview.notices[1].contains("CRDs"));
    let run = lab.run(&preview).await;
    assert_eq!(run.state, PlanRunState::Completed);
    assert_eq!(lab.api().objects[SETTINGS]["data"]["mode"], json!("old"));
    let release = lab.stored(3).unwrap();
    assert_eq!(release["info"]["status"], "deployed");
    assert_eq!(release["info"]["rollback_revision"], 1);
    assert_eq!(lab.status(2).as_deref(), Some("superseded"));
    assert_eq!(
        lab.renderer.calls(),
        ["decode"],
        "a rollback renders nothing"
    );
}

#[tokio::test]
async fn an_uninstall_keeps_what_the_policy_protects_and_removes_the_history() {
    let mut lab = Lab::empty();
    lab.renderer.available = false;
    let mut kept = config_map("kept", "old");
    kept["metadata"]["annotations"]["helm.sh/resource-policy"] = json!("keep");
    let objects = [settings("old"), kept];
    let mut release = stored_release(1, "deployed", "ssa", &objects);
    release["hooks"] = json!([migration("pre-delete", &["hook-succeeded"])]);
    lab.record(&release);
    for object in objects {
        lab.api().insert(owned(object));
    }
    let preview = lab.reviewed(uninstall()).await;
    let run = lab.run(&preview).await;
    assert_eq!(
        lab.writes(),
        [
            format!("PUT {RECORD_1}"),
            format!("POST {JOBS}"),
            format!("DELETE {JOBS}/migrate"),
            format!("DELETE {SETTINGS}"),
            format!("DELETE {RECORD_1}"),
        ]
    );
    assert_eq!(run.state, PlanRunState::Completed);
    assert_eq!(states(&run), [Outcome::Applied, Outcome::Excluded]);
    assert_eq!(
        (run.record.revision, run.record.status),
        (None, Status::NotInstalled)
    );
    let kept = path_of(&owned(config_map("kept", "old")));
    assert!(lab.api().objects.contains_key(&kept));
}

#[tokio::test]
async fn an_object_that_gets_the_keep_policy_later_is_not_deleted() {
    let lab = Lab::deployed("ssa");
    let preview = lab.reviewed(uninstall()).await;
    let api = Arc::clone(&lab.api);
    lab.reply(
        &format!("PUT {RECORD_1}"),
        Reply::Meanwhile(Box::new(move || {
            api.lock().unwrap().edit(RETIRED, |object| {
                object["metadata"]["annotations"]["helm.sh/resource-policy"] = json!("keep");
            });
        })),
    );
    lab.run(&preview).await;
    assert!(lab.api().objects.contains_key(RETIRED));
    assert!(!lab.api().objects.contains_key(SETTINGS));
}

#[tokio::test]
async fn no_answer_to_a_client_holds_a_secret() {
    let mut lab = Lab::deployed("ssa");
    lab.renderer.hooks = vec![migration("pre-upgrade", &[])];
    // The value also stands in an object that is no Secret.
    lab.renderer.objects.push(config_map("leaky", MARKER));
    assert_hidden("the state", &lab.state().await);
    let preview = lab.reviewed(upgrade()).await;
    assert_hidden("the preview", &preview);
    lab.reply(
        &format!("PATCH {SETTINGS}"),
        Reply::Status(422, format!("invalid value {MARKER}")),
    );
    assert_hidden("the start", &lab.start(&preview).await.unwrap());
    for _ in 0..5_000 {
        if lab.runs.list()[0].finished_at.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    let runs = list_helm_operation_runs(State::new(&lab.runs)).unwrap();
    assert_eq!(runs[0].items[0].state, Outcome::Failed);
    assert_hidden("the runs", &runs);
    assert_hidden("the state after the run", &lab.state().await);
}
