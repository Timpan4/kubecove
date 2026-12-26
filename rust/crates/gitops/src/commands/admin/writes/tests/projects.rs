//! Projects.
use super::*;

fn settings(repositories: &[&str]) -> ArgoProjectSettings {
    ArgoProjectSettings {
        description: None,
        source_repos: repositories.iter().map(|url| (*url).to_owned()).collect(),
        destinations: vec![ArgoProjectDestination {
            server: Some("*".into()),
            name: None,
            namespace: "*".into(),
        }],
        orphan_warnings: None,
    }
}

fn project(lab: &Lab, name: &str) {
    lab.argo(
        "appprojects",
        "argocd",
        name,
        &json!({
            "description": "Old",
            "sourceRepos": ["https://git.example.com/a", "https://git.example.com/b"],
            "destinations": [{ "server": "*", "namespace": "*" }],
            "roles": [{ "name": "deploy", "policies": [] }],
        }),
    );
}

fn edit(name: &str, repositories: &[&str]) -> GitOpsAdminChange {
    GitOpsAdminChange::EditProject {
        target: target(name),
        resource_version: "41".into(),
        settings: settings(repositories),
    }
}

fn remove(name: &str) -> GitOpsAdminChange {
    GitOpsAdminChange::RemoveProject {
        target: target(name),
    }
}

#[tokio::test]
async fn a_project_is_created_without_empty_fields() {
    let lab = Lab::new();
    let change = GitOpsAdminChange::CreateProject {
        name: "shop".into(),
        settings: settings(&["*"]),
    };
    let preview = lab.review(change).await.unwrap();
    assert_eq!(lab.confirm(&preview).await.0, Outcome::Applied);
    assert_eq!(
        lab.writes()[0]["spec"],
        json!({ "sourceRepos": ["*"], "destinations": [{ "server": "*", "namespace": "*" }] })
    );
}

#[tokio::test]
async fn an_edit_keeps_the_roles_and_names_who_loses_access() {
    let lab = Lab::new();
    project(&lab, "shop");
    lab.argo(
        "applications",
        "team-a",
        "web",
        &json!({ "project": "shop" }),
    );
    let preview = lab
        .review(edit("shop", &["https://git.example.com/a"]))
        .await
        .unwrap();
    let notices = &preview.items[0].notices;
    assert!(notices.contains(&"Used by Application team-a/web.".to_owned()));

    assert_eq!(lab.confirm(&preview).await.0, Outcome::Applied);
    let path = format!("{ARGO}/namespaces/argocd/appprojects/shop");
    let spec = lab.server().objects[&path]["spec"].clone();
    assert_eq!(spec["roles"][0]["name"], "deploy");
    assert_eq!(spec["sourceRepos"], json!(["https://git.example.com/a"]));
    assert!(spec.get("description").is_none());
}

const HIDDEN: [&str; 3] = [
    "ssh://git@git.example.com/team/app",
    "https://org@dev.azure.com/org/app",
    "!https://robot:kept-password@git.example.com/secret",
];

/// The project `shop` with addresses that the inventory shows without their users.
fn hiding(lab: &Lab, repositories: &[&str]) {
    let spec = json!({
        "sourceRepos": repositories,
        "destinations": [{ "server": "*", "namespace": "*" }],
    });
    lab.argo("appprojects", "argocd", "shop", &spec);
}

#[tokio::test]
async fn an_edit_of_the_description_keeps_every_address_as_it_is() {
    let lab = Lab::new();
    hiding(&lab, &HIDDEN);
    let shown = HIDDEN.map(crate::commands::delivery::redact::without_credentials);
    let mut settings = settings(&shown.each_ref().map(String::as_str));
    settings.description = Some("New".into());
    let change = GitOpsAdminChange::EditProject {
        target: target("shop"),
        resource_version: "41".into(),
        settings,
    };
    let preview = lab.review(change).await.unwrap();
    let notices = &preview.items[0].notices;
    assert!(notices[0].starts_with("KubeCove hides the user"));
    assert_eq!(notices.len(), 1, "{notices:?}");

    assert!(!format!("{preview:?}").contains("kept-password"));
    assert_eq!(lab.confirm(&preview).await.0, Outcome::Applied);
    let path = format!("{ARGO}/namespaces/argocd/appprojects/shop");
    let spec = lab.server().objects[&path]["spec"].clone();
    assert_eq!(spec["description"], "New");
    assert_eq!(spec["sourceRepos"], json!(HIDDEN));
}

#[tokio::test]
async fn an_ssh_user_can_be_typed_and_a_credential_cannot() {
    let lab = Lab::new();
    project(&lab, "shop");
    let ssh = lab.review(edit("shop", &[HIDDEN[0]])).await.unwrap();
    assert!(ssh.review_id.is_some());
    for url in [
        HIDDEN[1],
        HIDDEN[2],
        "ssh://git:marker-hunter2-value@git.example.com/a",
        "https://git.example.com/a?token=marker-hunter2-value",
    ] {
        let error = lab.review(edit("shop", &[url])).await.unwrap_err();
        assert_eq!(error.kind, AppErrorKind::Validation);
    }
}

#[tokio::test]
async fn an_address_that_could_mean_two_entries_is_refused() {
    let lab = Lab::new();
    let shown = "ssh://git.example.com/a";
    hiding(
        &lab,
        &[
            "ssh://blue@git.example.com/a",
            "ssh://green@git.example.com/a",
        ],
    );
    let error = lab.review(edit("shop", &[shown])).await.unwrap_err();
    assert!(error.message.contains("cannot tell which one"));
    assert!(lab.review(edit("shop", &[shown, shown])).await.is_ok());
}

#[tokio::test]
async fn an_edit_that_started_from_an_older_project_is_refused() {
    let lab = Lab::new();
    project(&lab, "shop");
    lab.touch(&format!("{ARGO}/namespaces/argocd/appprojects/shop"));
    let error = lab.review(edit("shop", &["*"])).await.unwrap_err();
    assert_eq!(error.kind, AppErrorKind::Validation);
    assert!(error.message.contains("changed after you opened it"));
}

#[tokio::test]
async fn a_project_changed_after_the_review_is_not_written() {
    let lab = Lab::new();
    project(&lab, "shop");
    let preview = lab.review(edit("shop", &["*"])).await.unwrap();
    lab.touch(&format!("{ARGO}/namespaces/argocd/appprojects/shop"));
    assert_eq!(lab.confirm(&preview).await.0, Outcome::Failed);
    assert_eq!(lab.writes(), [] as [serde_json::Value; 0]);
}

#[tokio::test]
async fn the_default_project_cannot_lock_applications_out() {
    let lab = Lab::new();
    project(&lab, "default");
    let kept = ["https://git.example.com/a", "https://git.example.com/b"];
    // Nothing uses it, so it may be closed down.
    let narrowed = || edit("default", &kept[..1]);
    assert!(lab.review(narrowed()).await.unwrap().review_id.is_some());

    // An Application that names no project is in the default one.
    lab.argo("applications", "argocd", "web", &json!({}));
    let preview = lab.review(narrowed()).await.unwrap();
    assert!(blocked(&preview).contains("lock them out"));
    let denied = edit("default", &[kept[0], kept[1], "!https://git.example.com/c"]);
    assert!(lab.review(denied).await.unwrap().review_id.is_none());
    let widened = edit("default", &[kept[0], kept[1], "https://git.example.com/c"]);
    assert!(lab.review(widened).await.unwrap().review_id.is_some());

    let preview = lab.review(remove("default")).await.unwrap();
    assert!(blocked(&preview).contains("default project"));
}

#[tokio::test]
async fn a_removal_names_the_applications_of_the_project() {
    let lab = Lab::new();
    project(&lab, "shop");
    lab.argo(
        "applications",
        "team-a",
        "web",
        &json!({ "project": "shop" }),
    );
    lab.argo(
        "applications",
        "team-a",
        "blog",
        &json!({ "project": "blog" }),
    );
    lab.argo(
        "applicationsets",
        "argocd",
        "previews",
        &json!({ "generators": [{ "list": { "elements": [{ "template": "x" }] } }],
            "template": { "spec": { "project": "shop" } } }),
    );
    let preview = lab.review(remove("shop")).await.unwrap();
    assert_eq!(
        preview.items[0].notices,
        [
            "Used by Application team-a/web.",
            "Used by ApplicationSet argocd/previews.",
        ]
    );
    assert_eq!(lab.confirm(&preview).await.0, Outcome::Applied);
    assert_eq!(lab.writes().len(), 1);
}

#[tokio::test]
async fn a_project_that_git_owns_is_blocked() {
    for change in [edit("shop", &["*"]), remove("shop")] {
        let lab = Lab::new();
        project(&lab, "shop");
        let path = format!("{ARGO}/namespaces/argocd/appprojects/shop");
        merge(
            &mut lab.server().objects.get_mut(&path).unwrap()["metadata"],
            &json!({ "annotations": {
                "argocd.argoproj.io/tracking-id": "platform:argoproj.io/AppProject:argocd/shop",
            } }),
        );
        let preview = lab.review(change).await.unwrap();
        assert!(blocked(&preview).starts_with("Application platform manages"));
    }
}
