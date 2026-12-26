use super::inventory;
use crate::commands::admin::fixture::{
    self, ARGO_KINDS, Responses, allow, application, healthy, object, serve,
};
use crate::commands::admin::health;
use crate::models::{
    ArgoAdminInventory, ArgoRepositoryRole, GitOpsConfigurationState, GitOpsConnectionState,
    GitOpsProvider,
};
use k8s_openapi::ByteString;
use serde_json::{Value, json};

const FLEET: &str = "https://git.example.test/platform/fleet";
const SECRETS: &str = "/api/v1/namespaces/argocd/secrets";
const EDGE: &str = "https://edge.example.test:6443";

fn secret(name: &str, kind: &str, fields: &[(&str, &str)]) -> Value {
    let data: serde_json::Map<_, _> = fields
        .iter()
        .map(|(key, value)| {
            (
                (*key).to_owned(),
                json!(ByteString(value.as_bytes().into())),
            )
        })
        .collect();
    json!({
        "metadata": {
            "name": name, "namespace": "argocd", "uid": format!("uid-{name}"),
            "labels": { "argocd.argoproj.io/secret-type": kind },
            "annotations": { "kubectl.kubernetes.io/last-applied-configuration": "hunter2" },
        },
        "data": data,
    })
}

fn installed() -> Responses {
    let mut all = healthy();
    let fleet = secret(
        "repo-fleet",
        "repository",
        &[
            ("name", "fleet"),
            ("type", "git"),
            (
                "url",
                "https://bot:hunter2@git.example.test/platform/fleet.git",
            ),
            ("password", "hunter2"),
        ],
    );
    let mut edge = secret(
        "cluster-edge",
        "cluster",
        &[
            ("name", "edge"),
            ("server", EDGE),
            ("config", "{\"bearerToken\":\"hunter2\"}"),
        ],
    );
    edge["metadata"]["ownerReferences"] = json!([{
        "apiVersion": "external-secrets.io/v1", "kind": "ExternalSecret", "name": "edge",
        "uid": "uid-owner", "controller": true,
    }]);
    let template = secret(
        "creds-org",
        "repo-creds",
        &[
            ("url", "https://git.example.test/platform"),
            ("sshPrivateKey", "hunter2"),
        ],
    );
    all.insert(
        SECRETS.into(),
        (
            200,
            json!({ "metadata": {}, "items": [fleet, edge, template] }),
        ),
    );
    for (name, data) in [
        (
            "argocd-cm",
            json!({ "oidc.config": "clientSecret: hunter2" }),
        ),
        (
            "argocd-rbac-cm",
            json!({ "policy.default": "role:readonly" }),
        ),
    ] {
        all.insert(
            format!("/api/v1/namespaces/argocd/configmaps/{name}"),
            (200, json!({ "metadata": { "name": name }, "data": data })),
        );
    }
    all.insert(
        "/api/v1/namespaces/argocd/configmaps/argocd-notifications-cm".into(),
        fixture::failed(403, "Forbidden"),
    );
    let mut removed = application("removed", "https://git.example.test/other", None);
    removed["spec"]["destination"] = json!({ "name": "gone", "namespace": "x" });
    let mut orphaned = application("ledger", FLEET, None);
    orphaned["spec"]["destination"] = json!({ "name": "edge", "namespace": "x" });
    orphaned["status"]["conditions"] =
        json!([{ "type": "OrphanedResourceWarning", "message": "2 orphans" }]);
    serve(
        &mut all,
        "Application",
        vec![
            application(
                "catalog",
                FLEET,
                Some("failed to list refs: authentication required"),
            ),
            orphaned,
            removed,
        ],
    );
    serve(
        &mut all,
        "AppProject",
        vec![object(
            "argocd",
            "tenants",
            json!({ "spec": {
                "sourceRepos": [FLEET],
                "destinations": [{ "server": EDGE, "namespace": "*" }],
                "roles": [{
                    "name": "deploy", "policies": ["p, proj:tenants:deploy, *"],
                    "jwtTokens": [{ "iat": 1 }, { "iat": 2 }],
                }],
                "orphanedResources": {},
            } }),
        )],
    );
    all
}

async fn read(all: Responses) -> ArgoAdminInventory {
    let client = fixture::client(&ARGO_KINDS, all);
    let health = health(&client, "fixture", &[], GitOpsProvider::Argo)
        .await
        .expect("controller health");
    inventory(&client, "fixture", &[], health)
        .await
        .expect("inventory")
}

// Failure mode: a credential, or that one is set, leaves Rust.
#[tokio::test]
async fn registrations_are_shown_without_their_credentials() {
    let found = read(installed()).await;
    let shown = serde_json::to_string(&found).unwrap();
    for hidden in ["hunter2", "password", "bearerToken", "sshPrivateKey"] {
        assert!(!shown.contains(hidden), "{hidden} in {shown}");
    }
    let [instance] = found.instances.as_slice() else {
        panic!("one instance");
    };
    assert_eq!(instance.version.as_deref(), Some("v3.4.1"));

    let roles: Vec<_> = instance
        .repositories
        .iter()
        .map(|row| (row.role, row.url.as_str(), row.dependents.objects.len()))
        .collect();
    assert_eq!(
        roles,
        [
            (
                ArgoRepositoryRole::Repository,
                "https://git.example.test/platform/fleet.git",
                2
            ),
            (
                ArgoRepositoryRole::CredentialTemplate,
                "https://git.example.test/platform",
                2
            ),
            (
                ArgoRepositoryRole::Unregistered,
                "https://git.example.test/other",
                1
            ),
        ]
    );
    // One user of it works and one fails, so it is not reported as working.
    assert_eq!(
        instance.repositories[0].connection.state,
        GitOpsConnectionState::Failing
    );

    let places: Vec<_> = instance
        .destinations
        .iter()
        .map(|row| (row.name.as_str(), row.registered, row.connection.state))
        .collect();
    assert_eq!(
        places,
        [
            ("in-cluster", true, GitOpsConnectionState::NotReported),
            ("edge", true, GitOpsConnectionState::Working),
            ("gone", false, GitOpsConnectionState::Failing),
        ]
    );
    assert_eq!(
        instance.destinations[1].managed_by.as_ref().unwrap().kind,
        "ExternalSecret"
    );

    let project = &instance.projects[0];
    assert_eq!(project.roles[0].tokens, 2);
    assert!(project.orphans.enabled && project.orphans.warns);
    assert_eq!(project.orphans.reporting, 1);
    assert_eq!(project.dependents.objects.len(), 3);

    assert_eq!(instance.sign_in.as_ref().unwrap().types, ["OIDC"]);
    assert_eq!(
        instance.notifications.as_ref().unwrap().state,
        GitOpsConfigurationState::Unreadable
    );
}

// Failure mode: a user who may only read Applications gets an administrative view.
#[tokio::test]
async fn application_access_alone_gives_no_administration() {
    let mut all = installed();
    allow(&mut all, false);
    let found = read(all).await;
    let instance = &found.instances[0];
    assert!(!instance.access.allowed);
    assert_eq!(
        instance.access.required_permission,
        "list secrets in argocd"
    );
    assert!(
        instance.repositories.is_empty()
            && instance.destinations.is_empty()
            && instance.projects.is_empty()
            && instance.sign_in.is_none()
            && instance.notifications.is_none()
    );
}

// Failure mode: without the Secrets, every repository and destination is called unregistered.
#[tokio::test]
async fn unreadable_registrations_are_a_gap() {
    let mut all = installed();
    all.insert(SECRETS.into(), (200, json!({ "items": "hunter2" })));
    let found = read(all).await;
    assert!(
        found
            .read_gaps
            .iter()
            .any(|gap| gap.permission == "list secrets")
    );
    let instance = &found.instances[0];
    assert_eq!(
        instance.repositories,
        [] as [kubecove_models::ArgoAdminRepository; 0]
    );
    assert!(instance.destinations.iter().all(|row| row.registered));
    assert!(!serde_json::to_string(&found).unwrap().contains("hunter2"));
}

// Failure mode: one instance claims the Applications of another.
#[tokio::test]
async fn an_application_counts_for_the_instance_it_names() {
    let mut all = installed();
    let mut other = application("other", FLEET, None);
    other["metadata"]["namespace"] = json!("team");
    let mut named = other.clone();
    named["metadata"]["name"] = json!("named");
    named["status"]["controllerNamespace"] = json!("argocd-two");
    serve(&mut all, "Application", vec![other, named]);
    let found = read(all).await;
    let users: Vec<_> = found.instances[0].projects[0]
        .dependents
        .objects
        .iter()
        .map(|user| user.name.as_str())
        .collect();
    assert_eq!(users, ["other"]);
}
