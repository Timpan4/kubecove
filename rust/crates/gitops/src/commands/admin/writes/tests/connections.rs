//! Repositories and destinations.
use super::*;

const TOKEN: &str = "/api/v1/namespaces/argocd/secrets/token";
const CLUSTER: &str = "https://prod.example.com";

fn register(url: &str) -> GitOpsAdminChange {
    GitOpsAdminChange::RegisterRepository {
        name: "apps".into(),
        url: url.into(),
        repository_type: "git".into(),
        credential: Some(credential("token")),
    }
}

fn register_cluster(server: &str) -> GitOpsAdminChange {
    GitOpsAdminChange::RegisterDestination {
        name: "prod".into(),
        server: server.into(),
        credential: credential("token"),
    }
}

fn rotate() -> GitOpsAdminChange {
    GitOpsAdminChange::RotateRepositoryCredential {
        target: target("repo"),
        credential: credential("token"),
    }
}

/// The Secret `token` with a new password, and the repository `repo` with an old one.
fn lab() -> Lab {
    let lab = Lab::new();
    // `kubectl apply` leaves the values in an annotation, which a metadata read returns too.
    let applied = format!("{{\"stringData\":{{\"password\":\"{MARKER}\"}}}}");
    lab.secret(
        "token",
        &json!({ "annotations": { "kubectl.kubernetes.io/last-applied-configuration": applied } }),
        &[
            ("username", "git"),
            ("password", MARKER),
            ("unrelated", "x"),
        ],
    );
    lab.registration(
        "repo",
        "repository",
        &[
            ("url", "https://git.example.com/shop.git"),
            ("username", "git"),
            ("password", "old"),
        ],
    );
    lab
}

#[tokio::test]
async fn the_credential_is_only_in_the_one_confirmed_write() {
    for change in [register("https://git.example.com/apps"), rotate()] {
        let lab = lab();
        let preview = lab.review(change).await.unwrap();
        assert!(!lab.server().values_read.contains(&TOKEN.to_owned()));

        assert_eq!(lab.confirm(&preview).await.0, Outcome::Applied);
        let writes = lab.writes();
        assert_eq!(writes.len(), 1);
        assert_eq!(
            writes[0]["data"],
            json!({ "username": STANDARD.encode("git"), "password": STANDARD.encode(MARKER) })
        );
    }
}

#[tokio::test]
async fn a_public_repository_is_registered_without_a_credential() {
    let lab = lab();
    let change = GitOpsAdminChange::RegisterRepository {
        name: "charts".into(),
        url: "https://charts.example.com".into(),
        repository_type: "helm".into(),
        credential: None,
    };
    let preview = lab.review(change).await.unwrap();
    assert_eq!(lab.confirm(&preview).await.0, Outcome::Applied);
    let writes = lab.writes();
    assert_eq!(writes[0]["stringData"]["type"], "helm");
    assert_eq!(
        writes[0]["metadata"]["labels"]["argocd.argoproj.io/secret-type"],
        "repository"
    );
}

#[tokio::test]
async fn without_the_permission_nothing_but_the_permission_is_read() {
    let lab = lab();
    lab.server().denied.push("list secrets");
    let error = lab.review(rotate()).await.unwrap_err();
    assert_eq!(error.kind, AppErrorKind::Forbidden);
    assert_eq!(lab.server().sent.len(), 1);
}

#[tokio::test]
async fn a_permission_lost_after_the_review_means_no_write() {
    let lab = lab();
    let preview = lab.review(rotate()).await.unwrap();
    lab.server().denied.push("list secrets");
    assert!(lab.start(&preview).await.is_err());
    assert_eq!(lab.writes(), [] as [serde_json::Value; 0]);
    assert!(!lab.server().values_read.contains(&TOKEN.to_owned()));
}

#[tokio::test]
async fn a_changed_reference_or_target_means_no_write() {
    let replace = |lab: &Lab| {
        lab.server().objects.get_mut(TOKEN).unwrap()["metadata"]["uid"] = json!("uid-other");
    };
    let update = |lab: &Lab| lab.touch(TOKEN);
    let target = |lab: &Lab| lab.touch(&format!("{SECRETS}/repo"));
    let remove = |lab: &Lab| {
        lab.server().objects.remove(TOKEN);
    };
    let changes: [&dyn Fn(&Lab); 4] = [&replace, &update, &target, &remove];
    for change in changes {
        let lab = lab();
        let preview = lab.review(rotate()).await.unwrap();
        change(&lab);
        assert_eq!(lab.confirm(&preview).await.0, Outcome::Failed);
        assert_eq!(lab.writes(), [] as [serde_json::Value; 0]);
    }
}

#[tokio::test]
async fn a_replaced_object_is_refused_in_the_review() {
    let lab = lab();
    for path in [TOKEN.to_owned(), format!("{SECRETS}/repo")] {
        let uid = lab.server().objects[&path]["metadata"]["uid"].clone();
        let set = |uid: Value| {
            lab.server().objects.get_mut(&path).unwrap()["metadata"]["uid"] = uid;
        };
        set(json!("uid-other"));
        let error = lab.review(rotate()).await.unwrap_err();
        assert_eq!(error.kind, AppErrorKind::Validation);
        set(uid);
    }
}

#[tokio::test]
async fn a_credential_of_another_kind_is_not_mixed_with_the_old_one() {
    let lab = lab();
    lab.secret("token", &json!({}), &[("sshPrivateKey", MARKER)]);
    let preview = lab.review(rotate()).await.unwrap();
    let (state, message) = lab.confirm(&preview).await;
    assert_eq!(state, Outcome::Failed);
    assert!(message.contains("other keys"), "{message}");
    assert_eq!(lab.writes(), [] as [serde_json::Value; 0]);
}

#[tokio::test]
async fn a_lost_answer_is_unconfirmed_and_never_sent_again() {
    let lab = lab();
    let preview = lab.review(rotate()).await.unwrap();
    lab.server().lose_answer = true;
    assert_eq!(lab.confirm(&preview).await.0, Outcome::Unconfirmed);
    assert!(lab.start(&preview).await.is_err());
    assert_eq!(lab.writes().len(), 1);
}

#[tokio::test]
async fn a_managed_registration_is_blocked_and_names_its_owner() {
    let owners = [
        (
            json!({ "ownerReferences": [{
                "apiVersion": "external-secrets.io/v1", "kind": "ExternalSecret",
                "name": "repo-credential", "uid": "uid-owner", "controller": true,
            }] }),
            "ExternalSecret argocd/repo-credential",
        ),
        (
            json!({ "labels": {
                "kustomize.toolkit.fluxcd.io/name": "platform",
                "kustomize.toolkit.fluxcd.io/namespace": "flux-system",
            } }),
            "Kustomization flux-system/platform",
        ),
        (
            json!({ "labels": {
                "resourceset.fluxcd.controlplane.io/name": "tenants",
                "resourceset.fluxcd.controlplane.io/namespace": "flux-system",
            } }),
            "ResourceSet flux-system/tenants",
        ),
        (
            json!({ "ownerReferences": [{
                "apiVersion": "v1", "kind": "ConfigMap", "name": "bootstrap", "uid": "uid-owner",
            }] }),
            "ConfigMap argocd/bootstrap",
        ),
        (
            json!({ "annotations": { "meta.helm.sh/release-name": "argo-cd" } }),
            "Helm release argo-cd",
        ),
    ];
    for (metadata, owner) in owners {
        for change in [
            rotate(),
            GitOpsAdminChange::RemoveRepository {
                target: target("repo"),
            },
        ] {
            let lab = lab();
            merge(
                &mut lab
                    .server()
                    .objects
                    .get_mut(&format!("{SECRETS}/repo"))
                    .unwrap()["metadata"],
                &metadata,
            );
            let preview = lab.review(change).await.unwrap();
            assert!(blocked(&preview).starts_with(owner), "{preview:?}");
            // A Helm release is not an object in the cluster.
            let named = preview.items[0].managed_by.is_some();
            assert_eq!(named, !owner.starts_with("Helm"), "{owner}");
        }
    }
}

#[tokio::test]
async fn a_confirmed_removal_deletes_the_registration_once() {
    let removals: [(&str, &str, GitOpsAdminChange); 2] = [
        (
            "repository",
            "url",
            GitOpsAdminChange::RemoveRepository {
                target: target("old"),
            },
        ),
        (
            "cluster",
            "server",
            GitOpsAdminChange::RemoveDestination {
                target: target("old"),
            },
        ),
    ];
    for (secret_type, key, change) in removals {
        let lab = Lab::new();
        lab.registration(
            "old",
            secret_type,
            &[(key, "https://old.example.com"), ("password", MARKER)],
        );
        let preview = lab.review(change).await.unwrap();
        assert_eq!(lab.confirm(&preview).await.0, Outcome::Applied);
        assert_eq!(lab.writes().len(), 1);
        assert!(lab.server().objects.is_empty());
    }
}

#[tokio::test]
async fn a_removal_names_what_uses_the_repository_and_what_it_could_not_read() {
    let lab = lab();
    let source = |url: &str| json!({ "source": { "repoURL": url }, "destination": {} });
    let same = "https://git.example.com/Shop/";
    lab.argo("applications", "team-a", "web", &source(same));
    lab.argo(
        "applications",
        "argocd",
        "other",
        &source("https://git.example.com/shop-two"),
    );
    lab.argo(
        "applicationsets",
        "argocd",
        "folders",
        &json!({
            "generators": [{ "matrix": { "generators": [{ "git": { "repoURL": same } }] } }],
            "template": { "spec": source("https://git.example.com/else") },
        }),
    );
    lab.argo(
        "applicationsets",
        "argocd",
        "generated",
        &json!({ "generators": [], "template": { "spec": source("{{ .url }}") } }),
    );
    let change = || GitOpsAdminChange::RemoveRepository {
        target: target("repo"),
    };
    let preview = lab.review(change()).await.unwrap();
    let notices = &preview.items[0].notices;
    assert_eq!(
        notices[..2],
        [
            "Used by Application team-a/web.",
            "Used by ApplicationSet argocd/folders.",
        ]
    );
    assert!(notices[2].starts_with("ApplicationSet argocd/generated may use it."));
    assert!(!notices.iter().any(|notice| notice.contains("other")));

    lab.server()
        .denied_lists
        .push(format!("{ARGO}/applications"));
    let preview = lab.review(change()).await.unwrap();
    let hidden = preview.items[0]
        .notices
        .iter()
        .find(|notice| notice.starts_with("More objects may use it"))
        .unwrap();
    assert!(hidden.contains("list applications.argoproj.io in all namespaces denied"));
}

#[tokio::test]
async fn a_cluster_generator_depends_on_the_destinations_it_selects() {
    let lab = Lab::new();
    lab.registration("prod", "cluster", &[("name", "prod"), ("server", CLUSTER)]);
    let set = |name: &str, selector: Value| {
        lab.argo(
            "applicationsets",
            "argocd",
            name,
            &json!({ "generators": [{ "clusters": { "selector": selector } }], "template": {} }),
        );
    };
    set("all", json!({}));
    set("edge", json!({ "matchLabels": { "tier": "edge" } }));
    set(
        "some",
        json!({ "matchExpressions": [{ "key": "tier", "operator": "DoesNotExist" }] }),
    );
    lab.argo(
        "applicationsets",
        "argocd",
        "nested",
        &json!({ "generators": [{ "matrix": { "generators": [{ "clusters": {} }, { "git": {} }] } }],
            "template": {} }),
    );
    let change = GitOpsAdminChange::RemoveDestination {
        target: target("prod"),
    };
    let preview = lab.review(change).await.unwrap();
    let item = &preview.items[0];
    let stops = |name: &str, verb: &str| {
        format!(
            "ApplicationSet argocd/{name} {verb} generating Applications for this cluster. It can delete them and what they deployed. KubeCove cannot preview that."
        )
    };
    assert_eq!(
        item.notices[..5],
        [
            stops("all", "stops"),
            stops("nested", "stops"),
            stops("some", "may stop"),
            "Used by ApplicationSet argocd/all.".into(),
            "Used by ApplicationSet argocd/nested.".into(),
        ]
    );
    assert!(item.notices[5].starts_with("ApplicationSet argocd/some may use it."));
    assert_eq!(item.notices.len(), 6);
    assert!(!item.effect.contains("keep running"), "{}", item.effect);

    // The new Secret gets no label that `edge` could select.
    lab.secret("token", &json!({}), &[("config", MARKER)]);
    lab.server().objects.remove(&format!("{SECRETS}/prod"));
    lab.argo(
        "applications",
        "team-a",
        "waiting",
        &json!({ "destination": { "name": "prod" } }),
    );
    let preview = lab.review(register_cluster(CLUSTER)).await.unwrap();
    let starts = |name: &str, verb: &str| {
        format!(
            "ApplicationSet argocd/{name} {verb} generate Applications for this cluster and deploy to it. KubeCove cannot preview them."
        )
    };
    assert_eq!(
        preview.items[0].notices[2..],
        [
            starts("all", "can"),
            starts("nested", "can"),
            starts("some", "may"),
            "Application team-a/waiting already names this cluster, so Argo CD can deploy it there."
                .into(),
        ]
    );
}

#[tokio::test]
async fn a_removed_destination_without_generators_keeps_its_objects_only_when_that_is_known() {
    let lab = Lab::new();
    lab.registration("prod", "cluster", &[("name", "prod"), ("server", CLUSTER)]);
    let change = || GitOpsAdminChange::RemoveDestination {
        target: target("prod"),
    };
    let preview = lab.review(change()).await.unwrap();
    let item = &preview.items[0];
    assert!(item.effect.ends_with("Those objects keep running."));
    assert_eq!(item.notices, ["No Application or ApplicationSet uses it."]);

    lab.server()
        .denied_lists
        .push(format!("{ARGO}/applicationsets"));
    let preview = lab.review(change()).await.unwrap();
    let item = &preview.items[0];
    assert!(!item.effect.contains("keep running"));
    assert!(item.notices[0].starts_with("If an ApplicationSet that KubeCove cannot see"));
    assert!(item.notices[1].starts_with("It is not known whether"));
    assert!(item.notices[1].contains("list applicationsets.argoproj.io"));
}

#[tokio::test]
async fn every_form_of_an_address_and_the_hydrator_count_as_use() {
    let lab = Lab::new();
    lab.secret("token", &json!({}), &[("sshPrivateKey", MARKER)]);
    lab.registration(
        "repo",
        "repository",
        &[("url", "ssh://git@git.example.com/team/app.git")],
    );
    let short = "git@git.example.com:Team/app";
    let other = json!({ "repoURL": "https://git.example.com/other" });
    lab.argo(
        "applications",
        "argocd",
        "short",
        &json!({ "source": { "repoURL": short } }),
    );
    lab.argo(
        "applications",
        "argocd",
        "dry",
        &json!({ "sourceHydrator": { "drySource": { "repoURL": short }, "syncSource": other } }),
    );
    lab.argo(
        "applications",
        "argocd",
        "wet",
        &json!({ "sourceHydrator": { "drySource": other, "syncSource": { "repoURL": short } } }),
    );
    let change = GitOpsAdminChange::RemoveRepository {
        target: target("repo"),
    };
    let preview = lab.review(change).await.unwrap();
    assert_eq!(
        preview.items[0].notices,
        [
            "Used by Application argocd/dry.",
            "Used by Application argocd/short.",
            "Used by Application argocd/wet.",
        ]
    );
    let preview = lab.review(register(short)).await.unwrap();
    assert!(blocked(&preview).contains("already registered by Secret repo"));
}

#[tokio::test]
async fn a_registration_without_a_credential_names_the_template_it_inherits() {
    let lab = Lab::new();
    let review = async |url: &str| {
        let change = GitOpsAdminChange::RegisterRepository {
            name: "apps".into(),
            url: url.into(),
            repository_type: "git".into(),
            credential: None,
        };
        lab.review(change).await.unwrap().items[0].notices.clone()
    };
    lab.registration("host", "repo-creds", &[("url", "https://git.example.com")]);
    lab.registration(
        "team",
        "repo-creds",
        &[("url", "https://git.example.com/team/")],
    );
    assert_eq!(
        review("https://git.example.com/team/app").await,
        [
            "This registration has no credential of its own. Argo CD uses the credential template in Secret team for this address."
        ]
    );
    assert!(review("https://git.example.com/teams").await[0].contains("Secret host "));
    assert_eq!(
        review("https://other.example.com/app").await,
        ["Argo CD reads this repository without a credential."]
    );
}

#[tokio::test]
async fn http_cannot_inherit_a_credential_at_review_or_confirmation() {
    let lab = Lab::new();
    let change = || GitOpsAdminChange::RegisterRepository {
        name: "apps".into(),
        url: "http://git.example.com/team/apps".into(),
        repository_type: "git".into(),
        credential: None,
    };
    lab.registration(
        "other",
        "repo-creds",
        &[("url", "http://other.example.com")],
    );
    let preview = lab.review(change()).await.unwrap();
    lab.registration(
        "team",
        "repo-creds",
        &[("url", "http://git.example.com/team/")],
    );
    let (state, message) = lab.confirm(&preview).await;
    assert_eq!(state, Outcome::Failed);
    assert!(message.contains("unencrypted"), "{message}");
    assert_eq!(lab.writes().len(), 0);
    assert_eq!(
        lab.review(change()).await.unwrap_err().kind,
        AppErrorKind::Validation
    );
}

#[tokio::test]
async fn rotation_preserves_the_github_app_server() {
    let enterprise = "https://github.example.com/api/v3";
    for (old, new) in [
        (None, Some(enterprise)),
        (Some(enterprise), None),
        (Some(enterprise), Some("https://other.example.com/api/v3")),
        (Some(enterprise), Some(enterprise)),
    ] {
        let lab = Lab::new();
        let mut current = vec![
            ("url", "https://git.example.com/apps"),
            ("githubAppPrivateKey", "old"),
        ];
        let mut replacement = vec![("githubAppPrivateKey", MARKER)];
        if let Some(server) = old {
            current.push(("githubAppEnterpriseBaseUrl", server));
        }
        if let Some(server) = new {
            replacement.push(("githubAppEnterpriseBaseUrl", server));
        }
        lab.registration("repo", "repository", &current);
        lab.secret("token", &json!({}), &replacement);
        let preview = lab.review(rotate()).await.unwrap();
        let (state, message) = lab.confirm(&preview).await;
        if old == new {
            assert_eq!(state, Outcome::Applied);
            assert_eq!(lab.writes().len(), 1);
        } else {
            assert_eq!(state, Outcome::Failed);
            assert!(message.contains("GitHub server"), "{message}");
            assert!(!message.contains("example.com"));
            assert_eq!(lab.writes().len(), 0);
        }
    }
}

#[tokio::test]
async fn a_new_credential_is_not_sent_unencrypted() {
    let lab = lab();
    lab.registration(
        "plain",
        "repository",
        &[("url", "HTTP://git.example.com/a")],
    );
    let change = GitOpsAdminChange::RotateRepositoryCredential {
        target: target("plain"),
        credential: credential("token"),
    };
    let preview = lab.review(change).await.unwrap();
    assert!(blocked(&preview).contains("unencrypted"));

    let preview = lab.review(rotate()).await.unwrap();
    assert!(
        preview.items[0]
            .notices
            .iter()
            .any(|notice| notice.starts_with("The dry run did not include the credential"))
    );
}

#[tokio::test]
async fn the_cluster_of_argo_cd_itself_is_left_alone() {
    let lab = lab();
    let server = "https://kubernetes.default.svc";
    lab.registration("local", "cluster", &[("name", "here"), ("server", server)]);
    for change in [
        register_cluster("https://kubernetes.default.svc.cluster.local:443/"),
        GitOpsAdminChange::RemoveDestination {
            target: target("local"),
        },
        GitOpsAdminChange::RotateDestinationCredential {
            target: target("local"),
            credential: credential("token"),
        },
    ] {
        let preview = lab.review(change).await.unwrap();
        assert!(blocked(&preview).contains("lock everyone out"));
    }
}

#[tokio::test]
async fn a_second_registration_of_an_address_is_blocked() {
    let lab = lab();
    lab.registration("prod", "cluster", &[("name", "live"), ("server", CLUSTER)]);
    for (change, secret) in [
        (register("https://git.example.com/shop"), "Secret repo"),
        (register_cluster("https://prod.example.com/"), "Secret prod"),
    ] {
        let preview = lab.review(change).await.unwrap();
        assert!(blocked(&preview).contains(secret));
    }
}

#[tokio::test]
async fn an_address_with_a_credential_is_refused_and_not_repeated() {
    let lab = lab();
    for url in [
        format!("https://git:{MARKER}@git.example.com/apps"),
        format!("https://git.example.com/apps?token={MARKER}"),
        format!("ssh://git:{MARKER}@git.example.com/apps"),
        format!("git:{MARKER}@git.example.com:apps"),
        format!("file:///{MARKER}"),
        // It would send the credential unencrypted.
        "http://git.example.com/apps".into(),
    ] {
        let error = lab.review(register(&url)).await.unwrap_err();
        assert_eq!(error.kind, AppErrorKind::Validation);
    }
    for url in ["git@git.example.com:apps", "ssh://git@git.example.com/apps"] {
        assert!(lab.review(register(url)).await.unwrap().review_id.is_some());
    }
}

#[tokio::test]
async fn a_destination_takes_a_sign_in_and_nothing_else() {
    let sign_in = json!({ "bearerToken": MARKER, "tlsClientConfig": { "caData": "Y2E=" } });
    let with = |extra: Value| {
        let mut config = sign_in.clone();
        merge(&mut config, &extra);
        config.to_string()
    };
    for (config, expected) in [
        (with(json!({})), Outcome::Applied),
        (
            with(json!({ "execProviderConfig": { "command": "sh" } })),
            Outcome::Failed,
        ),
        (
            with(json!({ "tlsClientConfig": { "insecure": true } })),
            Outcome::Failed,
        ),
        (with(json!({ "proxyUrl": "http://proxy" })), Outcome::Failed),
        // The parser's own message would quote it.
        (format!("\"{MARKER}\""), Outcome::Failed),
        (MARKER.to_owned(), Outcome::Failed),
    ] {
        let lab = Lab::new();
        lab.secret("token", &json!({}), &[("config", config.as_str())]);
        let preview = lab.review(register_cluster(CLUSTER)).await.unwrap();
        assert_eq!(lab.confirm(&preview).await.0, expected, "{expected:?}");
        assert_eq!(
            lab.writes().len(),
            usize::from(expected == Outcome::Applied)
        );
    }
}
