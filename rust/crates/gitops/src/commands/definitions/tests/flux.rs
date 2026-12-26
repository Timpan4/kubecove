use super::*;

fn flux(kind: &str, version: &str, name: &str, spec: &Value) -> Value {
    let mut object = definition(kind, name, spec);
    object["apiVersion"] = json!(version);
    object["metadata"]["namespace"] = json!("apps");
    object["metadata"]["finalizers"] = json!(["finalizers.fluxcd.io"]);
    object
}

fn repository(branch: &str) -> Value {
    let spec = json!({
        "interval": "1m", "url": "https://git.example.com/shop", "ref": { "branch": branch },
    });
    flux("GitRepository", SOURCE, "shop", &spec)
}

fn kustomization(name: &str) -> Value {
    let spec = json!({
        "interval": "10m", "prune": true, "path": "./deploy",
        "sourceRef": { "kind": "GitRepository", "name": "shop" },
    });
    flux("Kustomization", KUSTOMIZE, name, &spec)
}

#[tokio::test(start_paused = true)]
async fn a_consumer_that_joins_after_the_review_writes_nothing() {
    let lab = Lab::new(&[repository("main"), kustomization("web")]);
    let request = draft_of(&[repository("next")]);
    let preview = lab.preview(&request).await.unwrap();
    assert_eq!(preview.direct_blocked_reason, None);
    assert_eq!(effects(&preview), ["Changed Kustomization web"]);
    let review = lab.review(&request, &preview.target_digest).await.unwrap();

    lab.add(kustomization("late"));
    let error = lab.start(&review).await.unwrap_err();
    assert!(error.message.starts_with("Nothing was written. "));
    assert!(error.message.contains("changed since the review"));
    let error = lab
        .review(&request, &preview.target_digest)
        .await
        .unwrap_err();
    assert!(error.message.contains("changed since the preview"));
    assert_eq!(lab.written(), [] as [std::string::String; 0]);

    let path = path_of(&repository("main"));
    assert_eq!(lab.apply(&request).await, [format!("PATCH {path}")]);
}

#[tokio::test(start_paused = true)]
async fn a_kustomization_is_orphaned_in_two_reviews() {
    let live = kustomization("web");
    let path = path_of(&live);
    let lab = Lab::new(&[repository("main"), live.clone()]);
    let request = retirement(&live, DefinitionRetirementMode::Orphan);
    assert_eq!(lab.apply(&request).await, [format!("PATCH {path}")]);
    assert_eq!(
        lab.cluster().objects[&path]["spec"]["deletionPolicy"],
        "Orphan"
    );
    assert_eq!(
        lab.apply(&request).await,
        [format!("PATCH {path}"), format!("DELETE {path}")]
    );
}

#[tokio::test(start_paused = true)]
async fn a_source_is_created_before_what_uses_it() {
    let lab = Lab::new(&[]);
    let mut second = repository("main");
    second["metadata"]["name"] = json!("extra");
    let request = draft_of(&[
        kustomization("web"),
        kustomization("jobs"),
        repository("main"),
        second,
    ]);
    let preview = lab.preview(&request).await.unwrap();
    assert_eq!(preview.direct_blocked_reason, None);
    let review = lab.review(&request, &preview.target_digest).await.unwrap();
    let order: Vec<_> = review
        .plan
        .items
        .iter()
        .map(|item| item.target.name.as_str())
        .collect();
    assert_eq!(order, ["shop", "extra", "web", "jobs"]);
}

fn provider(token: &str) -> Value {
    let spec = json!({
        "type": "slack", "channel": "ops",
        "address": format!("https://hooks.slack.com/services/T0/{token}"),
    });
    flux("Provider", NOTIFICATION, "chat", &spec)
}

#[tokio::test(start_paused = true)]
async fn a_webhook_token_of_a_live_provider_never_leaves_the_backend() {
    let live = provider("hunter2");
    let lab = Lab::new(std::slice::from_ref(&live));
    let exported = lab.state(&live).await.files;
    assert!(!exported[0].content.contains("hunter2"));
    assert!(exported[0].content.starts_with("# KubeCove left out"));

    // The export cannot be written back with its placeholder.
    let preview = lab
        .preview(&request(DefinitionIntent::Change { files: exported }))
        .await
        .unwrap();
    assert!(errors(&preview)[0].contains("Supply it, best in a Secret"));
    assert!(preview.direct_blocked_reason.is_some());

    let typed = draft_of(&[provider("typed-token")]);
    let preview = lab.preview(&typed).await.unwrap();
    assert!(preview.files[0].content.contains("typed-token"));
    let after = preview.differences[0].after_yaml.as_ref().unwrap();
    assert!(after.contains("https://hooks.slack.com/<new hidden value>"));
    let review = lab.review(&typed, &preview.target_digest).await.unwrap();
    let plan = serde_json::to_string(&review.plan).unwrap();
    assert!(plan.contains("<new hidden value>"));
    let differences = serde_json::to_string(&preview.differences).unwrap();
    for shown in [&plan, &differences] {
        assert!(!shown.contains("hunter2") && !shown.contains("typed-token"));
    }

    // A refusal quotes the field, in the preview and in the run.
    let invalid = Some(
        "spec.address: Invalid value: \"https://hooks.slack.com/services/T0/typed-token\": no"
            .to_owned(),
    );
    lab.cluster().invalid.clone_from(&invalid);
    let refused = lab.preview(&typed).await.unwrap();
    assert!(errors(&refused)[0].contains("Invalid value"));
    assert!(!errors(&refused)[0].contains("typed-token"));
    lab.cluster().invalid = None;
    let run = lab.start(&review).await.unwrap();
    // After the start guard, which would refuse the invalid draft first.
    lab.cluster().invalid = invalid;
    let settled = lab.settled(&run).await;
    let settled = serde_json::to_string(&settled).unwrap();
    assert!(settled.contains("Invalid value") && !settled.contains("typed-token"));

    lab.cluster().invalid = None;
    let retire = retirement(&live, DefinitionRetirementMode::Cascade);
    let preview = lab.preview(&retire).await.unwrap();
    let review = lab.review(&retire, &preview.target_digest).await.unwrap();
    let sent = serde_json::to_string(&review).unwrap();
    assert!(sent.contains("<hidden value>") && !sent.contains("hunter2"));
}
