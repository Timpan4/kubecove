use super::*;
use DebugProfile::General;

async fn reviewed() -> (Cluster, DebugContainerPreview) {
    let cluster = Cluster::new();
    let preview = cluster.preview(request(General)).await.expect("preview");
    (cluster, preview)
}

/// Applies `change` after the review and expects a refusal without a write.
async fn refused_after(change: impl FnOnce(&Cluster), kind: AppErrorKind, message: &str) {
    let (cluster, preview) = reviewed().await;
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
    assert_eq!(cluster.writes(), 0);
}

#[tokio::test]
async fn a_confirmed_review_writes_the_dry_run_patch_once() {
    let (cluster, preview) = reviewed().await;
    let result = cluster.execute(&preview.review_id).await.expect("result");
    assert_eq!(result.submission, DebugSubmission::Accepted);
    assert_eq!(result.container, preview.container);
    cluster.server(|server| {
        assert_eq!(server.writes.len(), 1);
        assert_eq!(server.writes[0], server.dry_runs[0]);
    });

    let error = cluster
        .execute(&preview.review_id)
        .await
        .expect_err("replayed");
    assert_eq!(error.kind, AppErrorKind::ConfirmationRequired);
    assert!(!error.message.contains("Nothing was written"));
    assert_eq!(cluster.writes(), 1);
}

#[tokio::test]
async fn containers_that_are_already_there_stay_as_they_are() {
    let cluster = Cluster::new();
    let existing = json!({ "name": "debugger-x", "image": "other:1", "stdin": true, "tty": true });
    cluster.edit(|pod| pod["spec"]["ephemeralContainers"] = json!([existing]));
    let preview = cluster.preview(request(General)).await.expect("preview");
    cluster.execute(&preview.review_id).await.expect("result");
    let names: Vec<_> = cluster
        .state()
        .await
        .expect("state")
        .debug_containers
        .into_iter()
        .map(|container| container.name)
        .collect();
    assert_eq!(names, ["debugger-x".to_string(), preview.container]);
}

#[tokio::test]
async fn anything_that_changed_since_the_review_means_no_write() {
    refused_after(
        |cluster| cluster.edit(|pod| pod["metadata"]["resourceVersion"] = json!("42")),
        AppErrorKind::Validation,
        "changed since the review",
    )
    .await;
    refused_after(
        |cluster| cluster.edit(|pod| pod["metadata"]["uid"] = json!("uid-2")),
        AppErrorKind::Validation,
        "was replaced",
    )
    .await;
    refused_after(
        |cluster| cluster.server(|server| server.pod = None),
        AppErrorKind::NotFound,
        "is gone",
    )
    .await;
    refused_after(
        |cluster| cluster.access.set_connection_tag("another endpoint"),
        AppErrorKind::Validation,
        "connection changed",
    )
    .await;
    refused_after(
        |cluster| cluster.server(|server| server.denied.push("create attach")),
        AppErrorKind::Forbidden,
        "Kubernetes denied create pods/attach.",
    )
    .await;
    refused_after(
        |cluster| cluster.server(|server| server.admission = json!({ "image": "other:1" })),
        AppErrorKind::Validation,
        "dry run changed",
    )
    .await;
    refused_after(
        |cluster| cluster.server(|server| server.refusal = Some((403, "violates PodSecurity"))),
        AppErrorKind::AdmissionDenied,
        "violates PodSecurity",
    )
    .await;
}

#[tokio::test]
async fn a_changed_kubeconfig_source_means_no_write() {
    let (cluster, preview) = reviewed().await;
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
    assert_eq!(cluster.writes(), 0);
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
async fn a_lost_answer_is_unconfirmed_and_the_pod_tells_what_happened() {
    for answer in [
        Answer::Drop,
        Answer::StoreThen(500),
        Answer::StoreThen(502),
        Answer::StoreThen(504),
        Answer::StoreThen(408),
    ] {
        let (cluster, preview) = reviewed().await;
        cluster.server(|server| server.answer = answer);
        let result = cluster.execute(&preview.review_id).await.expect("result");
        assert_eq!(result.submission, DebugSubmission::Unconfirmed);
        cluster
            .execute(&preview.review_id)
            .await
            .expect_err("never sent again");
        assert_eq!(cluster.writes(), 1);
        let seen = cluster.status(&preview.container).await.expect("status");
        assert!(seen.container.is_some());
    }
}

#[tokio::test]
async fn a_refused_write_says_that_nothing_was_written() {
    for (code, kind) in [
        (403, AppErrorKind::AdmissionDenied),
        (409, AppErrorKind::Validation),
    ] {
        let (cluster, preview) = reviewed().await;
        cluster.server(|server| server.answer = Answer::Refuse(code));
        let error = cluster
            .execute(&preview.review_id)
            .await
            .expect_err("refused");
        assert_eq!(error.kind, kind);
        assert!(error.message.starts_with("Nothing was written. "));
        assert_eq!(cluster.writes(), 1);
    }
}
