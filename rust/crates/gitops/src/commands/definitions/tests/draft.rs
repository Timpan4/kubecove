use super::*;

#[tokio::test]
async fn placeholders_and_credentials_never_reach_the_cluster_or_another_text() {
    let template = list_gitops_definition_templates().unwrap().remove(0);
    let lab = Lab::new(&[]);
    let preview = lab
        .preview(&request(DefinitionIntent::Change {
            files: template.files,
        }))
        .await
        .unwrap();
    assert!(
        errors(&preview)
            .iter()
            .all(|text| *text == "Replace the placeholder.")
    );
    assert!(preview.direct_blocked_reason.is_some());

    let mut spec = app_spec("tenant-a");
    spec["source"]["repoURL"] = json!("https://user:hunter2@git.example.com/apps");
    let live = definition("Application", "web", &spec);
    let lab = Lab::new(&[project(), live.clone()]);
    let preview = lab
        .preview(&draft_of(std::slice::from_ref(&live)))
        .await
        .unwrap();
    assert!(errors(&preview)[0].contains("holds credentials"));
    let state = lab.state(&live).await;
    assert!(!state.files[0].content.contains("hunter2"));
    assert!(
        state.files[0]
            .content
            .contains("https://<hidden value>@git.example.com/apps")
    );
}

#[tokio::test]
async fn tells_a_token_in_an_address_from_a_user_name() {
    for (url, refused) in [
        ("https://git.example.com/app.git?access_token=hunter2", true),
        ("https://hunter2@git.example.com/app.git", true),
        ("ssh://me:hunter2@git.example.com/app.git", true),
        ("https://git.example.com/app.git?ref=main", false),
        (
            "ssh://APKA123@git-codecommit.eu-north-1.amazonaws.com/v1/repos/app",
            false,
        ),
    ] {
        let mut spec = app_spec("tenant-a");
        spec["source"]["repoURL"] = json!(url);
        // A chart value is the user's own, whatever its name.
        spec["source"]["helm"] =
            json!({ "valuesObject": { "repoURL": "https://shop.example.com/?page=1" } });
        let live = definition("Application", "web", &spec);
        let lab = Lab::new(&[project(), live.clone()]);
        let preview = lab
            .preview(&draft_of(std::slice::from_ref(&live)))
            .await
            .unwrap();
        let found = errors(&preview);
        assert_eq!(found.len(), usize::from(refused), "{url}: {found:?}");
        assert!(found.iter().all(|text| text.contains("holds credentials")));
        let exported = &lab.state(&live).await.files[0].content;
        assert!(!exported.contains("hunter2"));
        assert_eq!(exported.contains(url), !refused, "{url}");
    }
}

#[tokio::test]
async fn a_draft_does_not_start_a_sync() {
    let mut new = definition("Application", "web", &app_spec("tenant-a"));
    new["operation"] = json!({ "sync": { "prune": true } });
    let lab = Lab::new(&[project()]);
    let request = draft_of(std::slice::from_ref(&new));
    let preview = lab.preview(&request).await.unwrap();
    assert_eq!(preview.issues[0].field.as_deref(), Some("operation"));
    assert!(preview.direct_blocked_reason.is_some());
    lab.review(&request, &preview.target_digest)
        .await
        .unwrap_err();
    assert_eq!(lab.written(), [] as [std::string::String; 0]);

    // A live Application holds one while a sync waits to start.
    let lab = Lab::new(&[project(), new.clone()]);
    assert!(!lab.state(&new).await.files[0].content.contains("operation"));
}

#[tokio::test]
async fn yaml_aliases_cannot_make_a_small_draft_huge() {
    let text = "x".repeat(100_000);
    let aliases = "- *a\n".repeat(50_000);
    let files = vec![PlanInputFile {
        path: "web.yaml".into(),
        content: format!("first: &a {text}\nrest:\n{aliases}"),
    }];
    let lab = Lab::new(&[]);
    let error = lab
        .preview(&request(DefinitionIntent::Change { files }))
        .await
        .unwrap_err();
    assert!(
        error.message.contains("too large"),
        "{}",
        error.message.chars().take(200).collect::<String>()
    );
}

#[tokio::test]
async fn refuses_other_kinds_without_repeating_their_content() {
    let lab = Lab::new(&[]);
    for content in [
        r#"{"apiVersion":"v1","kind":"Secret","metadata":{"name":"a","namespace":"b"},"stringData":{"token":"hunter2"}}"#,
        "apiVersion: v1\nkind: [hunter2",
    ] {
        let files = vec![PlanInputFile {
            path: "secret.yaml".into(),
            content: content.into(),
        }];
        let error = lab
            .preview(&request(DefinitionIntent::Change { files }))
            .await
            .unwrap_err();
        assert_eq!(error.kind, AppErrorKind::Validation);
        assert!(!error.message.contains("hunter2"), "{}", error.message);
    }
    assert_eq!(lab.cluster().requests, 0);
}

#[tokio::test]
async fn an_owned_or_tracked_definition_routes_to_its_parent() {
    let mut generated = definition("Application", "web", &app_spec("tenant-a"));
    generated["metadata"]["ownerReferences"] = json!([{
        "apiVersion": "argoproj.io/v1alpha1", "kind": "ApplicationSet", "name": "tenants",
        "uid": "set", "controller": true,
    }]);
    let mut from_git = definition("Application", "web", &app_spec("tenant-a"));
    from_git["metadata"]["labels"] = json!({
        "kustomize.toolkit.fluxcd.io/name": "apps",
        "kustomize.toolkit.fluxcd.io/namespace": "flux-system",
    });
    for (live, kind, parent) in [
        (generated, DefinitionRouteKind::Generated, "ApplicationSet"),
        (
            from_git,
            DefinitionRouteKind::SourceManaged,
            "Kustomization",
        ),
    ] {
        let lab = Lab::new(&[project(), live.clone()]);
        let mut changed = live;
        changed["spec"]["source"]["targetRevision"] = json!("next");
        let preview = lab.preview(&draft_of(&[changed])).await.unwrap();
        let route = preview.route.unwrap();
        assert_eq!(route.kind, kind);
        assert_eq!(route.parent.unwrap().kind, parent);
        assert_eq!(preview.direct_blocked_reason, Some(route.message));
        assert_eq!(preview.files.len(), 1, "the draft can still be exported");
    }
}

#[tokio::test]
async fn an_owner_without_a_controller_reference_or_tracking_annotation_blocks_a_direct_change() {
    let labelled = || {
        let mut live = definition("Application", "web", &app_spec("tenant-a"));
        live["metadata"]["labels"] = json!({ "app.kubernetes.io/instance": "root" });
        live
    };
    let mut root = definition("Application", "root", &app_spec("tenant-a"));
    root["status"]["resources"] = json!([{
        "group": "argoproj.io", "version": "v1alpha1", "kind": "Application",
        "namespace": "argocd", "name": "web",
    }]);

    let route = Lab::new(&[project(), labelled(), root])
        .state(&labelled())
        .await
        .route;
    assert_eq!(route.kind, DefinitionRouteKind::SourceManaged);
    assert_eq!(route.parent.unwrap().name, "root");

    // Most charts set the label, so it is no claim without an Application that reports the object.
    let lab = Lab::new(&[project(), labelled()]);
    let route = lab.state(&labelled()).await.route;
    assert_eq!(route.kind, DefinitionRouteKind::Direct);
    lab.cluster().unreadable = vec!["applications"];
    let route = lab.state(&labelled()).await.route;
    assert_eq!(route.kind, DefinitionRouteKind::Unknown);

    let mut from_chart = definition("Application", "web", &app_spec("tenant-a"));
    from_chart["metadata"]["annotations"] = json!({
        "meta.helm.sh/release-name": "apps", "meta.helm.sh/release-namespace": "argocd",
    });
    let mut owned = definition("Application", "web", &app_spec("tenant-a"));
    owned["metadata"]["ownerReferences"] = json!([{
        "apiVersion": "example.com/v1", "kind": "Tenant", "name": "blue", "uid": "tenant",
    }]);
    for (live, kind, owner) in [
        (
            from_chart,
            DefinitionRouteKind::SourceManaged,
            "Helm release argocd/apps",
        ),
        (owned, DefinitionRouteKind::Unknown, "Tenant blue"),
    ] {
        let lab = Lab::new(&[project(), live.clone()]);
        let mut changed = live;
        changed["spec"]["source"]["targetRevision"] = json!("next");
        let preview = lab.preview(&draft_of(&[changed])).await.unwrap();
        let route = preview.route.unwrap();
        assert_eq!(route.kind, kind);
        assert!(route.message.starts_with(owner), "{}", route.message);
        assert_eq!(preview.direct_blocked_reason, Some(route.message));
    }
}

#[tokio::test]
async fn a_draft_project_applies_to_its_own_applications_and_to_the_live_ones() {
    let live = definition("Application", "web", &app_spec("tenant-a"));
    let mut narrow = project();
    narrow["spec"]["destinations"][0]["namespace"] = json!("tenant-b");
    let lab = Lab::new(&[project(), live]);
    let preview = lab
        .preview(&draft_of(std::slice::from_ref(&narrow)))
        .await
        .unwrap();
    assert_eq!(effects(&preview), ["Changed Application web"]);
    assert!(
        preview.targets[1]
            .reason
            .as_ref()
            .unwrap()
            .starts_with("Blocked from syncing")
    );

    let new = definition("Application", "new", &app_spec("tenant-a"));
    let preview = lab.preview(&draft_of(&[narrow, new])).await.unwrap();
    assert_eq!(
        errors(&preview),
        ["AppProject tenants does not allow the destination in-cluster / tenant-a."]
    );
}

#[tokio::test]
async fn a_moved_application_says_what_stays_behind() {
    let lab = Lab::new(&[
        project(),
        definition("Application", "web", &app_spec("tenant-a")),
    ]);
    let moved = definition("Application", "web", &app_spec("missing"));
    let preview = lab.preview(&draft_of(&[moved])).await.unwrap();
    let own = &preview.targets[0];
    assert_eq!(own.destination.as_deref(), Some("in-cluster / tenant-a"));
    assert_eq!(own.new_destination.as_deref(), Some("in-cluster / missing"));
    assert!(
        own.reason
            .as_ref()
            .unwrap()
            .contains("until a sync prunes it")
    );
    assert!(preview.issues.iter().any(|issue| {
        issue
            .message
            .contains("The namespace missing does not exist")
    }));
}

#[test]
fn a_removed_field_becomes_null_in_the_patch() {
    let live: DynamicObject = serde_json::from_value(definition(
        "Application",
        "web",
        &json!({ "project": "a", "syncPolicy": { "automated": { "prune": true } }, "info": [1] }),
    ))
    .unwrap();
    let wanted: DynamicObject = serde_json::from_value(definition(
        "Application",
        "web",
        &json!({ "project": "a", "syncPolicy": { "automated": {} }, "info": [1, 2] }),
    ))
    .unwrap();
    assert_eq!(
        live::merge_patch(&live, &super::super::draft::from_live(&wanted)).unwrap(),
        json!({ "spec": { "syncPolicy": { "automated": { "prune": null } }, "info": [1, 2] } })
    );
}
