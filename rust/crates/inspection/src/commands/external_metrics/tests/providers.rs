use super::super::transport::{Failure, Provider};
use super::{CONTEXT, TestStore, cluster, service_request, url_request};
use crate::commands::FIXED_SOURCE_KEY;
use crate::models::{AppErrorKind, ExternalProviderAuth, ExternalProviderKind};
use kubecove_kube::commands::SessionScope;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, Once};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

const SECRET: &str = "hunter2-token";

/// The hosts install the provider at startup. reqwest needs one also for plain HTTP.
#[expect(
    deprecated,
    reason = "rustls 0.23.48 deprecated ring for lacking post-quantum support"
)]
fn install_tls() {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

/// Answers every connection with `response` and records the request heads.
async fn serve(response: String) -> (String, Arc<Mutex<Vec<String>>>) {
    install_tls();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let requests = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&requests);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut head = Vec::new();
            let mut buffer = [0; 1024];
            while !head.windows(4).any(|end| end == b"\r\n\r\n") {
                match stream.read(&mut buffer).await {
                    Ok(0) | Err(_) => break,
                    Ok(read) => head.extend_from_slice(&buffer[..read]),
                }
            }
            seen.lock()
                .unwrap()
                .push(String::from_utf8_lossy(&head).into_owned());
            let _ = stream.write_all(response.as_bytes()).await;
        }
    });
    (address, requests)
}

fn ok(body: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
}

async fn get(store: &TestStore, id: &str) -> Result<Value, Failure> {
    let access = cluster(|_, _| panic!("the Service proxy was used"));
    Provider::open(&store.providers, id, &access, CONTEXT)
        .await
        .unwrap()
        .get("/api/v1/query", &[("query", "a b&c=d".into())])
        .await
}

#[tokio::test]
async fn a_direct_provider_gets_its_credential_and_an_encoded_query() {
    let (address, requests) = serve(ok(r#"{"answer":1}"#)).await;
    let store = TestStore::new();
    let id = store
        .providers
        .save(
            url_request(&format!("{address}/prom/"), Some(SECRET)),
            FIXED_SOURCE_KEY,
        )
        .unwrap()
        .id;
    assert_eq!(get(&store, &id).await, Ok(json!({ "answer": 1 })));
    let request = requests.lock().unwrap()[0].clone();
    assert!(request.starts_with("GET /prom/api/v1/query?query=a+b%26c%3Dd HTTP/1.1"));
    assert!(request.contains(&format!("Bearer {SECRET}")), "{request}");
}

/// Set only in the child process of the test below.
const PROXIED: &str = "KUBECOVE_TEST_PROXIED";

// Failure mode: reqwest sends loopback requests to `HTTP_PROXY`, with the credential in clear text.
// The proxy is read from the environment, so a child process that has one runs the request.
#[tokio::test]
async fn a_loopback_provider_and_its_credential_never_reach_a_proxy() {
    if std::env::var_os(PROXIED).is_some() {
        let (address, requests) = serve(ok(r#"{"answer":1}"#)).await;
        let store = TestStore::new();
        for host in ["127.0.0.1", "localhost"] {
            let url = address.replace("127.0.0.1", host);
            let request = url_request(&url, Some(SECRET));
            let saved = store.providers.save(request, FIXED_SOURCE_KEY).unwrap();
            assert_eq!(get(&store, &saved.id).await, Ok(json!({ "answer": 1 })));
        }
        assert_eq!(requests.lock().unwrap().len(), 2);
        return;
    }
    let (proxy, reached) = serve(ok(r#"{"answer":"proxy"}"#)).await;
    let module = module_path!().split_once("::").map_or("", |(_, path)| path);
    let test = "a_loopback_provider_and_its_credential_never_reach_a_proxy";
    let mut child = tokio::process::Command::new(std::env::current_exe().unwrap());
    child
        .args([&format!("{module}::{test}"), "--exact", "--test-threads=1"])
        .env(PROXIED, "1")
        .env_remove("REQUEST_METHOD");
    for name in ["HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"] {
        child.env(name, &proxy);
    }
    for name in ["NO_PROXY", "no_proxy"] {
        child.env_remove(name);
    }
    let output = child.output().await.unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(reached.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_redirect_is_not_followed() {
    let (target, reached) = serve(ok("{}")).await;
    let (address, _) = serve(format!(
        "HTTP/1.1 307 Temporary Redirect\r\nlocation: {target}/\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
    ))
    .await;
    let store = TestStore::new();
    let id = store
        .providers
        .save(url_request(&address, Some(SECRET)), FIXED_SOURCE_KEY)
        .unwrap()
        .id;
    assert_eq!(get(&store, &id).await, Err(Failure::Redirected));
    assert!(reached.lock().unwrap().is_empty());
}

#[test]
fn the_credential_is_only_in_the_secure_store_and_never_follows_a_changed_endpoint() {
    let store = TestStore::new();
    let saved = store
        .providers
        .save(
            url_request("https://metrics.example.test", Some(SECRET)),
            FIXED_SOURCE_KEY,
        )
        .unwrap();
    assert!(saved.credential_stored);
    assert_eq!(store.secrets(), [SECRET]);
    let file = std::fs::read_to_string(store.file()).unwrap();
    let list = store.providers.list(CONTEXT, FIXED_SOURCE_KEY).unwrap();
    for text in [file, serde_json::to_string(&list).unwrap()] {
        assert!(!text.contains(SECRET), "{text}");
    }

    let edit = |url: &str, secret: Option<&str>| {
        let mut request = url_request(url, secret);
        request.id = Some(saved.id.clone());
        request.auth = ExternalProviderAuth::BearerToken;
        store.providers.save(request, FIXED_SOURCE_KEY)
    };
    // The same origin keeps the credential. Another one needs it again.
    edit("https://metrics.example.test/prom", None).unwrap();
    let error = edit("https://attacker.example.test", None).unwrap_err();
    assert_eq!(error.kind, AppErrorKind::Validation);
    edit("https://other.example.test", Some("second")).unwrap();
    assert_eq!(store.secrets(), ["second"]);

    store
        .providers
        .remove(&saved.id, CONTEXT, FIXED_SOURCE_KEY)
        .unwrap();
    assert_eq!(store.secrets().len(), 0);
    assert_eq!(
        store
            .providers
            .list(CONTEXT, FIXED_SOURCE_KEY)
            .unwrap()
            .providers
            .len(),
        0
    );
}

// Failure modes: SSRF through a user's URL, and a session that changes the operator's provider.
#[test]
fn a_server_session_adds_only_service_proxies_and_stores_nothing() {
    let store = TestStore::new();
    let operator = json!({ "providers": [{
        "id": "shared", "name": "Shared", "kind": "prometheus", "clusterContext": CONTEXT,
        "endpoint": { "type": "url", "baseUrl": "https://metrics.example.test/internal/path" },
        "auth": "bearerToken", "credentialFile": "/run/secrets/metrics-token"
    }]})
    .to_string();
    std::fs::write(store.file(), &operator).unwrap();

    SessionScope::new(Some("oidc:alice".into())).run_sync(|| {
        let save = |request| store.providers.save(request, FIXED_SOURCE_KEY);
        for refused in [
            url_request("http://127.0.0.1:9090", None),
            url_request("https://metrics.example.test", Some(SECRET)),
        ] {
            assert_eq!(
                save(refused).unwrap_err().kind,
                AppErrorKind::UnsupportedOperation
            );
        }
        let mut takeover = service_request(ExternalProviderKind::Prometheus);
        takeover.id = Some("shared".into());
        assert_eq!(
            save(takeover).unwrap_err().kind,
            AppErrorKind::UnsupportedOperation
        );
        assert!(
            store
                .providers
                .remove("shared", CONTEXT, FIXED_SOURCE_KEY)
                .is_err()
        );

        let own = save(service_request(ExternalProviderKind::Prometheus)).unwrap();
        let list = store.providers.list(CONTEXT, FIXED_SOURCE_KEY).unwrap();
        assert!(!list.url_allowed);
        assert_eq!(list.providers.len(), 2);
        assert!(list.providers[0].managed);
        assert!(!list.providers[1].managed);
        let shown = serde_json::to_string(&list).unwrap();
        for hidden in ["/internal/path", "/run/secrets"] {
            assert!(!shown.contains(hidden), "{shown}");
        }
        store
            .providers
            .remove(&own.id, CONTEXT, FIXED_SOURCE_KEY)
            .unwrap();
    });
    assert_eq!(store.secrets().len(), 0);
    assert_eq!(std::fs::read_to_string(store.file()).unwrap(), operator);
}

#[test]
fn unsafe_profiles_are_refused() {
    let store = TestStore::new();
    let mut proxied_credential = service_request(ExternalProviderKind::Prometheus);
    proxied_credential.auth = ExternalProviderAuth::BearerToken;
    proxied_credential.secret = Some(SECRET.into());
    let mut scoped_label = service_request(ExternalProviderKind::Prometheus);
    scoped_label
        .cluster_labels
        .insert("namespace".into(), "bank".into());
    let mut injected_label = service_request(ExternalProviderKind::Prometheus);
    injected_label
        .cluster_labels
        .insert(r#"a="b",c"#.into(), "d".into());
    for request in [
        proxied_credential,
        scoped_label,
        injected_label,
        url_request("http://metrics.example.test", Some(SECRET)),
        url_request("https://user:pass@metrics.example.test", None),
        url_request("https://metrics.example.test/?token=x", None),
        url_request("file:///etc/passwd", None),
    ] {
        let error = store.providers.save(request, FIXED_SOURCE_KEY).unwrap_err();
        assert_eq!(error.kind, AppErrorKind::Validation, "{}", error.message);
        assert!(!error.message.contains(SECRET));
    }
    assert!(!store.file().exists());
}

#[test]
fn providers_of_another_context_or_source_are_not_listed_or_opened() {
    let store = TestStore::new();
    let id = store.proxied(ExternalProviderKind::Prometheus, &[]);
    for (context, source) in [
        ("kind-prod", FIXED_SOURCE_KEY),
        (CONTEXT, "kubeconfigSource=b"),
    ] {
        let listed = store.providers.list(context, source).unwrap();
        assert_eq!(listed.providers.len(), 0);
        assert!(store.providers.open(&id, context, source).is_err());
    }
}
