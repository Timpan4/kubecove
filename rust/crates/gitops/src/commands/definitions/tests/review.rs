use super::*;

fn web() -> Value {
    definition("Application", "web", &app_spec("tenant-a"))
}

fn changed() -> DefinitionRequest {
    let mut draft = project();
    draft["spec"]["description"] = json!("Tenants");
    draft_of(&[draft])
}

#[tokio::test(start_paused = true)]
async fn a_changed_target_set_writes_nothing() {
    let request = changed();
    // Between the preview and the review.
    let lab = Lab::new(&[project(), web()]);
    let preview = lab.preview(&request).await.unwrap();
    assert_eq!(preview.direct_blocked_reason, None);
    lab.add(definition("Application", "late", &app_spec("tenant-b")));
    let error = lab
        .review(&request, &preview.target_digest)
        .await
        .unwrap_err();
    assert!(error.message.contains("changed since the preview"));

    // Between the review and the confirmation, where no item of the Plan is another one.
    let preview = lab.preview(&request).await.unwrap();
    let review = lab.review(&request, &preview.target_digest).await.unwrap();
    lab.add(definition("Application", "later", &app_spec("tenant-c")));
    let error = lab.start(&review).await.unwrap_err();
    assert!(error.message.starts_with("Nothing was written. "));
    assert!(error.message.contains("changed since the review"));
    // The review is used up, also when the set is as it was.
    lab.cluster()
        .objects
        .remove(&path_of(&definition("Application", "later", &json!({}))));
    assert!(lab.start(&review).await.is_err());
    assert_eq!(lab.written(), [] as [std::string::String; 0]);
}

#[tokio::test(start_paused = true)]
async fn a_change_that_the_cluster_refuses_since_the_review_names_why() {
    let request = changed();
    let lab = Lab::new(&[project(), web()]);
    let preview = lab.preview(&request).await.unwrap();
    let review = lab.review(&request, &preview.target_digest).await.unwrap();
    lab.cluster().invalid = Some("the policy refuses this".into());
    let error = lab.start(&review).await.unwrap_err();
    assert!(error.message.starts_with("Nothing was written. "));
    assert!(error.message.contains("the policy refuses this"));
    assert!(!error.message.contains("changed since the review"));
    assert_eq!(lab.written(), [] as [std::string::String; 0]);
}

#[tokio::test(start_paused = true)]
async fn status_updates_alone_do_not_end_a_review() {
    let request = changed();
    let lab = Lab::new(&[project(), web()]);
    let preview = lab.preview(&request).await.unwrap();
    let review = lab.review(&request, &preview.target_digest).await.unwrap();
    {
        let mut cluster = lab.cluster();
        let application = cluster.objects.get_mut(&path_of(&web())).unwrap();
        application["status"] = json!({ "reconciledAt": "2026-12-24T12:00:00Z" });
        application["metadata"]["resourceVersion"] = json!("2");
    }
    let path = path_of(&project());
    assert_eq!(lab.run(&review).await, [format!("PATCH {path}")]);
    let now = lab.preview(&request).await.unwrap();
    assert_eq!(
        now.direct_blocked_reason.as_deref(),
        Some("The draft changes nothing.")
    );
}

#[tokio::test]
async fn a_replaced_object_or_a_missing_permission_cannot_be_confirmed() {
    let lab = Lab::new(&[project(), web()]);
    let request = retirement(&web(), DefinitionRetirementMode::Orphan);
    let preview = lab.preview(&request).await.unwrap();
    lab.cluster().write_denied = true;
    let review = lab.review(&request, &preview.target_digest).await.unwrap();
    assert_eq!(review.plan.review_id, None);

    lab.cluster().write_denied = false;
    lab.cluster().objects.get_mut(&path_of(&web())).unwrap()["metadata"]["uid"] = json!("new");
    let error = lab
        .review(&request, &preview.target_digest)
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::NotFound);
    assert_eq!(lab.written(), [] as [std::string::String; 0]);
}
