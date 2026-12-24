use super::*;
use crate::models::{FluxQueuedState, RecoveryAction};
use FluxOperationKind::{Reconcile, Resume, Suspend};

const REQUESTED_AT: &str = "reconcile.fluxcd.io/requestedAt";

/// The one dry run a preview sent, and no write.
fn reviewed_patch(cluster: &Cluster) -> Value {
    assert_eq!(cluster.writes(), Vec::<Value>::new());
    let mut patches = cluster.server(|server| server.dry_runs.clone());
    assert_eq!(patches.len(), 1);
    patches.remove(0)
}

#[tokio::test]
async fn each_operation_writes_only_its_own_fields() {
    for (operation, suspend, annotations, action) in [
        (
            Reconcile,
            None,
            vec![REQUESTED_AT],
            RecoveryAction::FluxReconcile,
        ),
        (Suspend, Some(true), vec![], RecoveryAction::FluxSuspend),
        (
            Resume,
            Some(false),
            vec![REQUESTED_AT],
            RecoveryAction::FluxResume,
        ),
    ] {
        let cluster = Cluster::with_release(json!({ "suspend": operation == Resume }), json!({}));
        let preview = cluster
            .preview(release(), operation)
            .await
            .expect("preview");
        let token = preview.observation.request_token.clone();
        assert_eq!(token.is_some(), !annotations.is_empty());
        assert_eq!(preview.observation.action, action);
        assert_eq!(preview.observation.target.uid, "uid-HelmRelease");

        let mut expected =
            json!({ "metadata": { "uid": "uid-HelmRelease", "resourceVersion": "41" } });
        for key in &annotations {
            expected["metadata"]["annotations"][*key] = json!(token);
        }
        if let Some(suspend) = suspend {
            expected["spec"]["suspend"] = json!(suspend);
        }
        assert_eq!(reviewed_patch(&cluster), expected);
        assert_eq!(
            preview.changes.len(),
            annotations.len() + usize::from(suspend.is_some())
        );
    }
}

#[tokio::test]
async fn resume_shows_the_revision_that_waits_and_who_can_undo_it() {
    let cluster = Cluster::with_apps(true, "main@sha1:b", "main@sha1:a");
    cluster.server(|server| {
        server.object("Kustomization", "flux-system/apps")["metadata"]["labels"] = json!({
            "kustomize.toolkit.fluxcd.io/name": "root",
            "kustomize.toolkit.fluxcd.io/namespace": "flux-system",
        });
    });
    let preview = cluster.preview(apps(), Resume).await.expect("preview");

    let queued = preview.queued_change.expect("queued change");
    assert_eq!(queued.state, FluxQueuedState::Waiting);
    assert_eq!(
        queued.message,
        "Revision main@sha1:b waits. The last applied revision is main@sha1:a."
    );
    assert_eq!(preview.observation.intended_revisions, ["main@sha1:b"]);
    assert_eq!(
        (
            preview.changes[0].before.as_deref(),
            preview.changes[0].after.as_deref()
        ),
        (Some("true"), Some("false"))
    );
    let dependencies: Vec<_> = preview
        .dependencies
        .iter()
        .map(|object| (object.namespace.as_deref(), object.name.as_str()))
        .collect();
    assert_eq!(
        dependencies,
        [(Some("flux-system"), "infra"), (Some("base"), "crds")]
    );
    assert_eq!(preview.owners.len(), 1);
    assert!(
        preview.warnings[0].starts_with("Flux Kustomization flux-system/root manages this object."),
        "{:?}",
        preview.warnings
    );
    // The suspension is what this operation lifts, not something else in the way.
    assert!(
        preview
            .blockers
            .iter()
            .all(|blocker| blocker.inspect.name != "apps"),
        "{:?}",
        preview.blockers
    );
}

#[tokio::test]
async fn an_applied_revision_is_not_reported_as_waiting() {
    let cluster = Cluster::with_apps(true, "main@sha1:a", "main@sha1:a");
    let preview = cluster.preview(apps(), Resume).await.expect("preview");
    assert_eq!(
        preview.queued_change.expect("queued change").state,
        FluxQueuedState::None
    );
}

#[tokio::test]
async fn an_applied_release_of_an_earlier_attempt_is_named_as_such() {
    for (offered, state, message) in [
        (
            "2.0.0",
            FluxQueuedState::Waiting,
            "Revision 2.0.0 waits. The last applied revision is 1.0.0, which may come from an earlier source or attempt.",
        ),
        (
            "1.0.0",
            FluxQueuedState::Unknown,
            "The source offers 1.0.0, which is also the last applied revision. That one may come from an earlier source or attempt, so it is unknown whether a change waits.",
        ),
    ] {
        let cluster = Cluster::with_failed_upgrade(offered);
        let preview = cluster.preview(release(), Resume).await.expect("preview");
        let queued = preview.queued_change.expect("queued change");
        assert_eq!((queued.state, queued.message.as_str()), (state, message));
    }
}

#[tokio::test]
async fn suspending_a_self_managed_kustomization_warns_that_git_cannot_resume_it() {
    let cluster = Cluster::with_apps(false, "main@sha1:a", "main@sha1:a");
    cluster.server(|server| {
        server.object("Kustomization", "flux-system/apps")["metadata"]["labels"] = json!({
            "kustomize.toolkit.fluxcd.io/name": "apps",
            "kustomize.toolkit.fluxcd.io/namespace": "flux-system",
        });
    });
    let preview = cluster.preview(apps(), Suspend).await.expect("preview");
    assert_eq!(
        preview.warnings,
        [
            "Kustomization flux-system/apps manages itself. While it is suspended, a change in Git cannot resume it.",
            "If Kustomization flux-system/apps is deleted while it is suspended, Flux leaves what it applied in the cluster.",
        ]
    );
    assert_eq!(preview.observation.intended_revisions, Vec::<String>::new());
}

#[tokio::test]
async fn a_release_shows_its_remediation_and_what_a_resume_does_to_the_failures() {
    let spec = json!({
        "install": { "remediation": { "retries": 3 } },
        "upgrade": { "remediation": { "retries": 2 }, "strategy": { "name": "RemediateOnFailure" } },
        "driftDetection": { "mode": "enabled" },
    });
    let cluster = Cluster::with_release(spec, json!({ "upgradeFailures": 3 }));
    let preview = cluster
        .preview(release(), Reconcile)
        .await
        .expect("preview");
    let settings = preview.release.expect("release settings");
    assert_eq!(
        (
            settings.install.retries,
            settings.install.remediation.as_str(),
            settings.install.remediate_last_failure
        ),
        (3, "uninstall", false)
    );
    assert_eq!(
        (
            settings.upgrade.retries,
            settings.upgrade.remediation.as_str(),
            settings.upgrade.remediate_last_failure
        ),
        (2, "rollback", true)
    );
    assert_eq!(settings.drift_detection, "enabled");
    assert_eq!(settings.upgrade_failures, 3);

    let suspended =
        Cluster::with_release(json!({ "suspend": true }), json!({ "installFailures": 1 }));
    let preview = suspended.preview(release(), Resume).await.expect("preview");
    assert_eq!(
        preview.warnings,
        ["Resuming also clears the failure counts, so Flux retries the release."]
    );
}

#[tokio::test]
async fn a_source_names_its_consumers_and_leaves_newer_revisions_unknown() {
    let cluster = Cluster::with_apps(false, "main@sha1:a", "main@sha1:a");
    cluster.server(|server| {
        server.object("GitRepository", "flux-system/apps")["spec"]["suspend"] = json!(true);
    });
    let preview = cluster
        .preview(
            target("GitRepository", "source.toolkit.fluxcd.io/v1"),
            Resume,
        )
        .await
        .expect("preview");
    let consumers = preview.consumers.expect("consumers");
    assert_eq!(consumers.total, 1);
    assert_eq!(consumers.objects[0].kind, "Kustomization");
    assert_eq!(
        preview.queued_change.expect("queued change").state,
        FluxQueuedState::Unknown
    );
    assert_eq!(preview.release, None);
}

#[tokio::test]
async fn admission_changes_and_an_unhandled_request_are_disclosed() {
    let cluster = Cluster::with_apps(false, "main@sha1:a", "main@sha1:a");
    cluster.server(|server| {
        server.admission = json!({ "metadata": { "labels": { "team": "platform" } } });
        server.object("Kustomization", "flux-system/apps")["metadata"]["annotations"] =
            json!({ REQUESTED_AT: "earlier" });
    });
    let preview = cluster.preview(apps(), Reconcile).await.expect("preview");
    assert_eq!(
        preview.warnings,
        [
            "Flux has not handled an earlier request yet. This one replaces it.",
            "The cluster also changes metadata.labels when this is written.",
        ]
    );
    assert_eq!(preview.changes[0].before.as_deref(), Some("earlier"));

    cluster.server(|server| {
        server.admission = json!({ "metadata": { "annotations": { REQUESTED_AT: "rewritten" } } });
    });
    let error = cluster
        .preview(apps(), Reconcile)
        .await
        .expect_err("the cluster replaces the token");
    assert_eq!(error.kind, AppErrorKind::AdmissionDenied);
}

#[tokio::test]
async fn a_refused_preview_sends_no_patch_and_leaves_no_review() {
    // A suspended object would record the token as handled without reconciling.
    let suspended = Cluster::with_release(json!({ "suspend": true }), json!({}));
    for operation in [Reconcile, Suspend] {
        let error = suspended
            .preview(release(), operation)
            .await
            .expect_err("suspended");
        assert_eq!(error.kind, AppErrorKind::Validation);
    }
    assert!(suspended.server(|server| server.dry_runs.is_empty()));

    let cluster = Cluster::with_apps(false, "main@sha1:a", "main@sha1:a");
    cluster.server(|server| server.permission = json!({ "allowed": false }));
    let error = cluster
        .preview(apps(), Reconcile)
        .await
        .expect_err("denied");
    assert_eq!(error.kind, AppErrorKind::Forbidden);

    let replaced = FluxOperationTarget {
        uid: "uid-0".into(),
        ..apps()
    };
    let error = cluster
        .preview(replaced, Reconcile)
        .await
        .expect_err("another object");
    assert!(error.message.contains("was replaced"), "{}", error.message);
    assert!(cluster.server(|server| server.dry_runs.is_empty()));
}
