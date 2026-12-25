use super::*;
use http::{Request, Response};
use std::sync::Mutex;
use tower::ServiceExt;

const PLACEHOLDER: &str = crate::commands::identity::PLACEHOLDER_USERNAME;

fn identity(username: &str, groups: &[&str]) -> Arc<EffectiveIdentity> {
    Arc::new(
        EffectiveIdentity::new(
            username,
            groups.iter().map(|group| (*group).to_owned()).collect(),
            "subject-1",
        )
        .unwrap(),
    )
}

type Seen = Arc<Mutex<Vec<http::HeaderMap>>>;

async fn send(layer: &ImpersonationLayer, seen: &Seen) -> Result<(), BoxError> {
    let seen = Arc::clone(seen);
    let service = tower::service_fn(move |request: Request<Body>| {
        seen.lock().unwrap().push(request.headers().clone());
        async { Ok::<_, BoxError>(Response::new(Body::empty())) }
    });
    let request = Request::builder()
        .uri("/api/v1/pods")
        .header("Impersonate-User", "system:admin")
        .header("Impersonate-Group", "system:masters")
        .header("Impersonate-Uid", "1")
        .header("Impersonate-Extra-scopes", "all")
        .header("Authorization", "Bearer server")
        .body(Body::empty())
        .unwrap();
    layer.layer(service).oneshot(request).await.map(|_| ())
}

fn values(headers: &http::HeaderMap, name: &str) -> Vec<String> {
    headers
        .get_all(name)
        .iter()
        .map(|value| value.to_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn requests_carry_only_the_sessions_identity() {
    let scope = SessionScope::new(None);
    assert!(scope.activate_identity(identity("anna", &["b", "a"])));
    let layer =
        ImpersonationLayer::for_mode(CredentialMode::Impersonation, Some(&scope), None).unwrap();
    let seen = Seen::default();
    send(&layer, &seen).await.unwrap();
    let headers = seen.lock().unwrap().remove(0);
    assert_eq!(values(&headers, "impersonate-user"), ["anna"]);
    assert_eq!(values(&headers, "impersonate-group"), ["a", "b"]);
    assert_eq!(
        values(&headers, "impersonate-extra-kubecove.io%2fsubject"),
        ["subject-1"]
    );
    assert!(!headers.contains_key("impersonate-uid"));
    assert!(!headers.contains_key("impersonate-extra-scopes"));
    assert_eq!(values(&headers, "authorization"), ["Bearer server"]);
}

#[tokio::test]
async fn a_closed_or_changed_identity_never_reaches_the_transport() {
    let scope = SessionScope::new(None);
    assert!(scope.activate_identity(identity("anna", &["a"])));
    let layer =
        ImpersonationLayer::for_mode(CredentialMode::Impersonation, Some(&scope), None).unwrap();
    // The same identity again, as after a token refresh, changes nothing.
    assert!(scope.activate_identity(identity("anna", &["a"])));
    let seen = Seen::default();
    send(&layer, &seen).await.unwrap();
    assert!(!scope.activate_identity(identity("anna", &["a", "admins"])));
    let error = send(&layer, &seen).await.unwrap_err();
    assert!(error.is::<RequestRefused>());
    assert_eq!(seen.lock().unwrap().len(), 1);
    // Closed is final, even for the first identity.
    assert!(!scope.activate_identity(identity("anna", &["a"])));
    assert!(send(&layer, &seen).await.is_err());
    assert!(
        ImpersonationLayer::for_mode(CredentialMode::Impersonation, Some(&scope), None).is_err()
    );
}

#[test]
fn no_client_is_built_without_a_session_identity() {
    let scope = SessionScope::new(None);
    for scope in [None, Some(&*scope)] {
        assert_eq!(
            ImpersonationLayer::for_mode(CredentialMode::Impersonation, scope, None)
                .err()
                .map(|error| error.kind),
            Some(AppErrorKind::Forbidden)
        );
    }
    assert!(ImpersonationLayer::for_mode(CredentialMode::Kubeconfig, None, None).is_ok());
}

#[test]
fn the_kubeconfig_cannot_change_the_servers_identity() {
    let mut config = kube::Config::new("https://cluster.invalid".parse().unwrap());
    config.default_retry = true;
    config.auth_info.impersonate = Some("admin".into());
    config.auth_info.impersonate_uid = Some("1".into());
    config.auth_info.impersonate_groups = Some(vec!["system:masters".into()]);
    config.auth_info.impersonate_user_extra = Some([("a".into(), vec!["b".into()])].into());
    config.auth_info.token_file = Some("/token".into());
    configure_server_account(&mut config).unwrap();
    assert!(config.auth_info.impersonate.is_none());
    assert!(config.auth_info.impersonate_uid.is_none());
    assert!(config.auth_info.impersonate_groups.is_none());
    assert!(config.auth_info.impersonate_user_extra.is_none());
    assert_eq!(config.auth_info.token_file.as_deref(), Some("/token"));
    assert!(!config.default_retry);

    config.auth_info.exec =
        Some(serde_json::from_value(serde_json::json!({"command": "x"})).unwrap());
    assert!(configure_server_account(&mut config).is_err());
}

fn publish(digest: u8, assigned: bool) -> Arc<RemoteCluster> {
    let registration = Registration {
        name: "prod".into(),
        digest: [digest; 32],
    };
    let cluster = Arc::new(RemoteCluster::new(
        registration,
        assigned,
        [0; 32],
        Ok(kube::config::Kubeconfig::default()),
    ));
    remote_clusters::publish([("prod".to_owned(), Arc::clone(&cluster))].into());
    cluster
}

fn both(provider: Option<Arc<EffectiveIdentity>>) -> SessionIdentities {
    SessionIdentities::new(identity("anna", &["dev", "kubecove:admins"]), provider)
}

/// Failure mode: a group that `KubeCove`'s admin assigned reaches a cluster that did not ask
/// for it, or a client keeps working after its registration changed.
#[tokio::test]
async fn a_registered_cluster_gets_assigned_groups_only_when_it_asks() {
    let _guard = remote_clusters::ONE_AT_A_TIME.lock().await;
    let mode = CredentialMode::Impersonation;
    let scope = SessionScope::new(None);
    assert!(scope.activate_identity(both(Some(identity(PLACEHOLDER, &["dev"])))));
    let layer =
        |remote: &RemoteCluster| ImpersonationLayer::for_mode(mode, Some(&scope), Some(remote));
    let seen = Seen::default();

    let plain = layer(&publish(1, false)).unwrap();
    send(&plain, &seen).await.unwrap();
    let headers = seen.lock().unwrap().remove(0);
    assert_eq!(values(&headers, "impersonate-user"), [PLACEHOLDER]);
    assert_eq!(values(&headers, "impersonate-group"), ["dev"]);
    assert!(!scope.uses_outdated_cluster());

    let assigned = layer(&publish(2, true)).unwrap();
    assert!(
        send(&plain, &seen).await.is_err(),
        "the first registration changed"
    );
    assert!(scope.uses_outdated_cluster());
    send(&assigned, &seen).await.unwrap();
    let headers = seen.lock().unwrap().remove(0);
    assert_eq!(values(&headers, "impersonate-user"), ["anna"]);
    assert_eq!(
        values(&headers, "impersonate-group"),
        ["dev", "kubecove:admins"]
    );

    remote_clusters::publish([].into());
    assert!(send(&assigned, &seen).await.is_err(), "withdrawn");
    assert!(seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_person_with_only_assigned_access_has_none_in_another_cluster() {
    let _guard = remote_clusters::ONE_AT_A_TIME.lock().await;
    let scope = SessionScope::new(None);
    assert!(scope.activate_identity(both(None)));
    let layer = |assigned| {
        ImpersonationLayer::for_mode(
            CredentialMode::Impersonation,
            Some(&scope),
            Some(&publish(1, assigned)),
        )
    };
    let refused = layer(false).err().unwrap();
    assert_eq!(refused.kind, AppErrorKind::Forbidden);
    assert!(refused.message.contains("sign-in provider"));
    assert!(layer(true).is_ok());
    // A change that only a registered cluster sees ends the session too.
    assert!(!scope.activate_identity(both(Some(identity("anna", &["dev"])))));
}
