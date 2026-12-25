// Failure modes (ADR 0056): a registration or its Secret makes KubeCove run a program, read a
// file, skip TLS checks or send the credential elsewhere; a changed or withdrawn registration
// stays usable; a renewed credential is used before it was checked; an outage of KubeCove's own
// cluster withdraws everything; and a problem message shows a credential.
use super::super::tests::{client, status};
use super::*;
use crate::commands::remote_clusters::ONE_AT_A_TIME;
use http::Method;
use std::sync::Mutex;

const CA: &str = "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n";

fn spec(change: impl FnOnce(&mut Value)) -> Value {
    let mut spec = json!({
        "server": "https://prod.example.com:6443",
        "certificateAuthority": CA,
        "credentialsSecret": "prod",
    });
    change(&mut spec);
    spec
}

fn object(name: &str, spec: &Value) -> Value {
    json!({
        "apiVersion": "kubecove.io/v1alpha1", "kind": "Cluster",
        "metadata": { "name": name, "uid": format!("uid-{name}"), "resourceVersion": "1" },
        "spec": spec,
    })
}

fn problem(spec: &Value) -> Option<String> {
    let object = serde_json::from_value(object("prod", spec)).unwrap();
    Registered::from_object(&object).unwrap().spec.err()
}

fn secret(data: &[(&str, &str)]) -> Secret {
    let data = data
        .iter()
        .map(|(key, value)| ((*key).to_owned(), json!(STANDARD.encode(value))))
        .collect::<Map<_, _>>();
    serde_json::from_value(json!({ "data": data })).unwrap()
}

#[test]
fn a_registration_names_one_server_over_verified_tls() {
    assert_eq!(problem(&spec(|_| {})), None);
    assert_eq!(
        problem(&spec(
            |spec| spec["server"] = json!("https://rancher.example.com/k8s/c-1")
        )),
        None
    );
    for server in [
        "http://prod.example.com",
        "https://user:secret@prod.example.com",
        "https://prod.example.com?token=x",
        "https://prod.example.com#x",
        "unix:///run/api.sock",
        "",
    ] {
        assert!(
            problem(&spec(|spec| spec["server"] = json!(server))).is_some(),
            "{server}"
        );
    }
    for (field, value) in [
        ("certificateAuthority", json!("/etc/ssl/ca.crt")),
        ("certificateAuthority", json!("")),
        ("credentialsSecret", json!("")),
        ("insecureSkipTlsVerify", json!(true)),
        ("exec", json!({ "command": "sh" })),
        ("proxyUrl", json!("http://proxy")),
        ("impersonate", json!("admin")),
    ] {
        assert!(
            problem(&spec(|spec| spec[field] = value)).is_some(),
            "{field}"
        );
    }
}

#[test]
fn a_secret_gives_a_token_or_a_certificate_and_nothing_else() {
    let read = |data: &[(&str, &str)]| Credential::from_secret(&secret(data));
    assert!(matches!(read(&[("token", " abc\n")]), Ok(Credential::Token(token)) if token == "abc"));
    // A ServiceAccount token Secret also holds these.
    assert!(read(&[("token", "abc"), ("ca.crt", CA), ("namespace", "x")]).is_ok());
    assert!(read(&[("tls.crt", "c"), ("tls.key", "k")]).is_ok());
    for data in [
        &[("kubeconfig", "users: [{user: {exec: {command: sh}}}]")][..],
        &[("tokenFile", "/var/run/secrets/token")],
        &[("tls.crt", "c")],
        &[("token", "abc"), ("tls.crt", "c"), ("tls.key", "k")],
        &[("token", "a\nb: c")],
        &[("token", "")],
        &[],
    ] {
        let error = read(data).err().expect("refused");
        assert!(!error.contains("a\nb"), "a message never shows the token");
    }
}

#[test]
fn the_connection_holds_only_what_was_registered() {
    let spec: Spec =
        serde_json::from_value(spec(|spec| spec["tlsServerName"] = json!("internal"))).unwrap();
    let config = kubeconfig("prod", &spec, &Credential::Token("abc".into())).unwrap();
    let cluster = config.clusters[0].cluster.as_ref().unwrap();
    assert_eq!(
        cluster.server.as_deref(),
        Some("https://prod.example.com:6443")
    );
    assert_eq!(cluster.tls_server_name.as_deref(), Some("internal"));
    assert_eq!(cluster.insecure_skip_tls_verify, None);
    assert!(cluster.certificate_authority.is_none() && cluster.proxy_url.is_none());
    let user = config.auth_infos[0].auth_info.as_ref().unwrap();
    assert!(user.exec.is_none() && user.auth_provider.is_none());
    assert!(user.token_file.is_none() && user.client_key.is_none());
    assert!(user.impersonate.is_none());
}

fn listing(items: &[Value]) -> (u16, String) {
    let list = json!({
        "kind": "ClusterList", "apiVersion": "kubecove.io/v1alpha1",
        "metadata": { "resourceVersion": "7" }, "items": items,
    });
    (200, list.to_string())
}

/// A home cluster whose answers a test changes.
struct Home {
    clusters: (u16, String),
    secret: (u16, String),
}

fn home(clusters: &[Value]) -> (Arc<Mutex<Home>>, ClusterRegistrar) {
    let state = Arc::new(Mutex::new(Home {
        clusters: listing(clusters),
        secret: status(403, "Forbidden"),
    }));
    let answers = Arc::clone(&state);
    let control = client(move |method, target, _| {
        assert_eq!(method, Method::GET, "KubeCove changes nothing here");
        let answers = answers.lock().unwrap();
        if target.contains("/secrets/") {
            assert_eq!(target, "/api/v1/namespaces/kubecove/secrets/prod");
            return answers.secret.clone();
        }
        assert!(target.starts_with("/apis/kubecove.io/v1alpha1/namespaces/kubecove/clusters?"));
        answers.clusters.clone()
    });
    (state, ClusterRegistrar::new(&control, SelfCheck::default()))
}

/// As if `name`'s credential had just passed the check.
fn approve(registrar: &mut ClusterRegistrar, name: &str, token: &str) -> Registration {
    let known = registrar.known.get_mut(name).unwrap();
    let credential = Credential::Token(token.into());
    let spec = known.spec.clone().unwrap();
    let registration = known.cluster.registration().clone();
    known.cluster = Arc::new(RemoteCluster::new(
        registration.clone(),
        spec.use_assigned_identity,
        credential.digest(),
        kubeconfig(name, &spec, &credential),
    ));
    known.verified = Some(Instant::now());
    known.reported = None;
    registrar.publish();
    registration
}

fn token(value: &str) -> (u16, String) {
    let secret = json!({
        "kind": "Secret", "apiVersion": "v1", "metadata": { "name": "prod" },
        "data": { "token": STANDARD.encode(value) },
    });
    (200, secret.to_string())
}

#[tokio::test]
async fn a_changed_or_withdrawn_registration_stops_working_at_the_refresh() {
    let _guard = ONE_AT_A_TIME.lock().await;
    let (state, mut registrar) = home(&[object("prod", &spec(|_| {}))]);
    registrar.refresh().await.unwrap();
    assert!(!registrar.known["prod"].cluster.is_available());
    let first = approve(&mut registrar, "prod", "abc");
    assert!(first.is_current());

    // An unchanged one keeps working, and so do all while Kubernetes does not answer.
    assert!(!registrar.refresh().await.unwrap().changed);
    state.lock().unwrap().clusters = status(500, "InternalError");
    assert!(registrar.refresh().await.is_err());
    assert!(first.is_current());

    for change in [
        spec(|spec| spec["server"] = json!("https://other.example.com")),
        spec(|spec| spec["useAssignedIdentity"] = json!(true)),
    ] {
        let before = approve(&mut registrar, "prod", "abc");
        state.lock().unwrap().clusters = listing(&[object("prod", &change)]);
        assert!(registrar.refresh().await.unwrap().changed);
        assert!(!before.is_current());
    }
    let last = approve(&mut registrar, "prod", "abc");
    state.lock().unwrap().clusters = listing(&[]);
    assert!(registrar.refresh().await.unwrap().changed);
    assert!(!last.is_current());
}

#[tokio::test]
async fn a_credential_is_used_only_after_its_own_check() {
    let _guard = ONE_AT_A_TIME.lock().await;
    let unreachable = spec(|spec| spec["server"] = json!("https://127.0.0.1:9"));
    let (state, mut registrar) = home(&[object("prod", &unreachable)]);
    registrar.refresh().await.unwrap();

    let missing = registrar.verify().await;
    let report = missing.reports[0].problem.clone().unwrap();
    assert!(report.contains("cannot read its credentials Secret prod"));
    // The same problem is reported once.
    assert_eq!(registrar.verify().await.reports, []);

    // A fresh check is not repeated, and it survives an outage of KubeCove's own cluster.
    let registration = approve(&mut registrar, "prod", "abc");
    state.lock().unwrap().secret = token("abc");
    registrar.verify().await;
    assert!(registration.is_current());
    state.lock().unwrap().secret = status(500, "InternalError");
    registrar.verify().await;
    assert!(registration.is_current());

    // Another one does not inherit its result.
    state.lock().unwrap().secret = token("replaced");
    let replaced = registrar.verify().await;
    assert!(replaced.changed && !registration.is_current());
    assert!(!format!("{replaced:?}").contains("replaced"));
}

#[tokio::test]
async fn a_rejected_credential_is_a_refusal_and_an_outage_is_not() {
    let check = SelfCheck {
        registered: true,
        ..SelfCheck::default()
    };
    // Its ServiceAccount or token was deleted in the other cluster.
    let deleted = client(|_, _, _| status(401, "Unauthorized"));
    let error = deleted.self_check(&check).await.unwrap_err();
    assert_eq!(refusal(error), Some(REFUSED.to_owned()));
    for (code, reason) in [(500, "InternalError"), (503, "ServiceUnavailable")] {
        let down = client(move |_, _, _| status(code, reason));
        let error = down.self_check(&check).await.unwrap_err();
        assert_eq!(refusal(error), None, "{reason}");
    }
}
