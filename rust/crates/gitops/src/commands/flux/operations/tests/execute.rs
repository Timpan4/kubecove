use super::*;
use FluxOperationKind::{Reconcile, Suspend};

async fn reviewed(operation: FluxOperationKind) -> (Cluster, FluxOperationPreview) {
    let cluster = Cluster::with_apps(false, "main@sha1:a", "main@sha1:a");
    let preview = cluster.preview(apps(), operation).await.expect("preview");
    (cluster, preview)
}

/// Confirms a review after `change` and expects that nothing is written.
async fn refused_after(change: impl FnOnce(&Cluster), kind: AppErrorKind, message: &str) {
    let (cluster, preview) = reviewed(Reconcile).await;
    change(&cluster);
    let error = cluster
        .execute(&preview.review_id)
        .await
        .expect_err("refused");
    assert_eq!(error.kind, kind, "{}", error.message);
    assert!(
        error.message.starts_with("Nothing was written. "),
        "{}",
        error.message
    );
    assert!(error.message.contains(message), "{}", error.message);
    assert_eq!(cluster.writes(), Vec::<Value>::new());
    // The review is spent, also when it was refused.
    let again = cluster.execute(&preview.review_id).await;
    assert_eq!(
        again.expect_err("spent").kind,
        AppErrorKind::ConfirmationRequired
    );
}

fn edit(cluster: &Cluster, change: impl FnOnce(&mut Value)) {
    cluster.server(|server| change(server.object("Kustomization", "flux-system/apps")));
}

#[tokio::test]
async fn writes_the_reviewed_patch_once_and_hands_over_the_observation() {
    let (cluster, preview) = reviewed(Reconcile).await;
    let result = cluster.execute(&preview.review_id).await.expect("result");
    assert_eq!(result.submission, FluxSubmission::Accepted);
    assert_eq!(result.observation, preview.observation);
    let writes = cluster.writes();
    assert_eq!(writes.len(), 1);
    assert!(cluster.server(|server| server.dry_runs.iter().all(|patch| *patch == writes[0])));
    assert_eq!(cluster.server(|server| server.dry_runs.len()), 2);

    let error = cluster
        .execute(&preview.review_id)
        .await
        .expect_err("replayed");
    assert_eq!(error.kind, AppErrorKind::ConfirmationRequired);
    assert_eq!(cluster.writes().len(), 1);
}

#[tokio::test]
async fn a_changed_object_connection_or_permission_means_no_write() {
    refused_after(
        |cluster| {
            edit(cluster, |object| {
                object["metadata"]["resourceVersion"] = json!("42");
            });
        },
        AppErrorKind::Validation,
        "changed since the review",
    )
    .await;
    refused_after(
        |cluster| edit(cluster, |object| object["metadata"]["uid"] = json!("uid-2")),
        AppErrorKind::Validation,
        "was replaced",
    )
    .await;
    refused_after(
        |cluster| cluster.access.set_connection_tag("another endpoint"),
        AppErrorKind::Validation,
        "connection changed",
    )
    .await;
    refused_after(
        |cluster| cluster.server(|server| server.permission = json!({ "allowed": false })),
        AppErrorKind::Forbidden,
        "Kubernetes denied patch kustomizations.kustomize.toolkit.fluxcd.io.",
    )
    .await;
    refused_after(
        |cluster| {
            cluster.server(|server| server.admission = json!({ "spec": { "interval": "1h" } }));
        },
        AppErrorKind::Validation,
        "dry run changed",
    )
    .await;
}

fn edit_source(cluster: &Cluster, change: impl FnOnce(&mut Value)) {
    cluster.server(|server| change(server.object("GitRepository", "flux-system/apps")));
}

#[tokio::test]
async fn another_artifact_than_the_reviewed_one_means_no_write() {
    let message = "GitRepository flux-system/apps no longer offers the artifact you reviewed.";
    let changes: [fn(&mut Value); 4] = [
        |source| source["status"]["artifact"]["revision"] = json!("main@sha1:b"),
        |source| source["status"]["artifact"]["digest"] = json!("sha256:other"),
        |source| source["metadata"]["uid"] = json!("uid-2"),
        |source| source["status"]["artifact"] = Value::Null,
    ];
    for change in changes {
        refused_after(
            |cluster| edit_source(cluster, change),
            AppErrorKind::Validation,
            message,
        )
        .await;
    }
}

#[tokio::test]
async fn a_status_update_without_another_artifact_does_not_end_the_review() {
    let (cluster, preview) = reviewed(Reconcile).await;
    edit_source(&cluster, |source| {
        source["metadata"]["resourceVersion"] = json!("42");
    });
    cluster.execute(&preview.review_id).await.expect("result");
    assert_eq!(cluster.writes().len(), 1);
}

#[tokio::test]
async fn a_suspend_does_not_depend_on_the_artifact() {
    let (cluster, preview) = reviewed(Suspend).await;
    edit_source(&cluster, |source| {
        source["status"]["artifact"]["revision"] = json!("main@sha1:b");
    });
    cluster.execute(&preview.review_id).await.expect("result");
    assert_eq!(cluster.writes().len(), 1);
}

#[tokio::test]
async fn a_changed_kubeconfig_source_means_no_write() {
    let (cluster, preview) = reviewed(Reconcile).await;
    let (mut stored, _) = cluster
        .reviews
        .consume(&preview.review_id)
        .expect("stored review");
    stored.source_key = "kubeconfigSource=another".into();
    let review_id = cluster.reviews.begin().expect("review");
    cluster
        .reviews
        .complete(&review_id, stored)
        .expect("changed review");
    let error = cluster.execute(&review_id).await.expect_err("refused");
    assert!(
        error.message.contains("kubeconfig source changed"),
        "{}",
        error.message
    );
    assert_eq!(cluster.writes(), Vec::<Value>::new());
}

#[tokio::test]
async fn a_session_that_ends_during_the_permission_check_writes_nothing() {
    refused_after(
        |cluster| {
            let reviews = Arc::clone(&cluster.reviews);
            cluster.server(|server| {
                server.during_permission = Some(Box::new(move || reviews.close()));
            });
        },
        AppErrorKind::ConfirmationRequired,
        "session has ended",
    )
    .await;
}

#[tokio::test]
async fn a_lost_answer_is_unconfirmed_and_never_sent_again() {
    for answer in [
        Answer::Drop,
        Answer::StoreThen(500),
        Answer::StoreThen(502),
        Answer::StoreThen(504),
        Answer::StoreThen(408),
    ] {
        let (cluster, preview) = reviewed(Suspend).await;
        cluster.server(|server| server.answer = answer);
        let result = cluster.execute(&preview.review_id).await.expect("result");
        assert_eq!(result.submission, FluxSubmission::Unconfirmed);
        assert!(!result.message.contains("private detail"));
        assert_eq!(result.observation, preview.observation);
        assert_eq!(cluster.writes().len(), 1);

        let error = cluster
            .execute(&preview.review_id)
            .await
            .expect_err("replayed");
        assert!(
            error.message.contains("already submitted"),
            "{}",
            error.message
        );
        assert!(!error.message.contains("Nothing was written"));
        assert_eq!(cluster.writes().len(), 1);
    }
}

#[tokio::test]
async fn a_refused_write_is_an_error_and_not_unconfirmed() {
    for code in [403, 409, 422, 429] {
        let (cluster, preview) = reviewed(Reconcile).await;
        cluster.server(|server| server.answer = Answer::Refuse(code));
        let error = cluster
            .execute(&preview.review_id)
            .await
            .expect_err("refused");
        assert!(
            error.message.starts_with("Nothing was written. "),
            "{}",
            error.message
        );
        assert_eq!(cluster.writes().len(), 1);
    }
}

#[tokio::test]
async fn a_new_review_replaces_the_pending_one() {
    let (cluster, first) = reviewed(Reconcile).await;
    cluster
        .preview(apps(), Suspend)
        .await
        .expect("second review");
    let error = cluster
        .execute(&first.review_id)
        .await
        .expect_err("superseded");
    assert_eq!(error.kind, AppErrorKind::ConfirmationRequired);
    assert_eq!(cluster.writes(), Vec::<Value>::new());
}
