//! A fake cluster and a fake provider that answer from memory.

mod amounts;
mod cost;
mod history;
mod providers;

use super::store::ExternalProviderStore;
use crate::commands::{ClusterAccess, FixedClusterAccess};
use crate::models::{
    AppError, ExternalProviderAuth, ExternalProviderEndpoint, ExternalProviderKind,
    ExternalProviderSaveRequest,
};
use http::{Request, Response};
use kube::client::Body;
use kubecove_kube::commands::secure_store::SecureStore;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

const CONTEXT: &str = "kind-dev";
/// A whole hour, so that windows need no alignment.
const NOW: i64 = 1_800_000_000;

#[derive(Default)]
struct Memory(Mutex<HashMap<(String, String), String>>);

impl SecureStore for Memory {
    fn read(&self, service: &str, id: &str) -> Result<Option<String>, AppError> {
        let key = (service.to_owned(), id.to_owned());
        Ok(self.0.lock().unwrap().get(&key).cloned())
    }

    fn write(&self, service: &str, id: &str, value: &str) -> Result<(), AppError> {
        let key = (service.to_owned(), id.to_owned());
        self.0.lock().unwrap().insert(key, value.to_owned());
        Ok(())
    }

    fn delete(&self, service: &str, id: &str) -> Result<(), AppError> {
        let key = (service.to_owned(), id.to_owned());
        self.0.lock().unwrap().remove(&key);
        Ok(())
    }
}

struct TestStore {
    providers: ExternalProviderStore,
    secrets: Arc<Memory>,
    directory: PathBuf,
}

impl TestStore {
    fn new() -> Self {
        let directory =
            std::env::temp_dir().join(format!("kubecove-providers-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();
        let secrets = Arc::new(Memory::default());
        Self {
            providers: ExternalProviderStore::for_test(directory.clone(), secrets.clone()),
            secrets,
            directory,
        }
    }

    fn file(&self) -> PathBuf {
        self.directory.join("external-providers.json")
    }

    fn secrets(&self) -> Vec<String> {
        self.secrets.0.lock().unwrap().values().cloned().collect()
    }

    /// Registers a provider behind the Service proxy and returns its ID.
    fn proxied(&self, kind: ExternalProviderKind, labels: &[(&str, &str)]) -> String {
        let request = ExternalProviderSaveRequest {
            cluster_labels: labels
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect(),
            ..service_request(kind)
        };
        self.providers
            .save(request, crate::commands::FIXED_SOURCE_KEY)
            .unwrap()
            .id
    }
}

impl Drop for TestStore {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

fn service_request(kind: ExternalProviderKind) -> ExternalProviderSaveRequest {
    ExternalProviderSaveRequest {
        id: None,
        name: "Lab".into(),
        kind,
        cluster_context: CONTEXT.into(),
        endpoint: ExternalProviderEndpoint::ServiceProxy {
            namespace: "monitoring".into(),
            service: "prometheus".into(),
            port: 9090,
            scheme: "http".into(),
            path_prefix: String::new(),
        },
        auth: ExternalProviderAuth::None,
        username: None,
        secret: None,
        cluster_labels: BTreeMap::new(),
        kubeconfig_env_var: None,
    }
}

fn url_request(base_url: &str, secret: Option<&str>) -> ExternalProviderSaveRequest {
    ExternalProviderSaveRequest {
        endpoint: ExternalProviderEndpoint::Url {
            base_url: base_url.into(),
        },
        auth: if secret.is_some() {
            ExternalProviderAuth::BearerToken
        } else {
            ExternalProviderAuth::None
        },
        secret: secret.map(str::to_owned),
        ..service_request(ExternalProviderKind::Prometheus)
    }
}

/// The decoded query of one provider request.
type Query = HashMap<String, String>;
type Answer = (u16, String);

/// A cluster whose namespace `shop` has the Deployment `api` with the Pods `api-1-a` and `api-1-b`.
/// Its `StatefulSet` `db` has `db-0`. The `ReplicaSet` of `other-1-a` cannot be read by name.
/// `provider` answers what reaches the Service proxy. Pods of the namespace `secret` are denied.
fn cluster(
    provider: impl Fn(&str, &Query) -> Option<Answer> + Send + Sync + 'static,
) -> ClusterAccess {
    let provider = Arc::new(provider);
    let service = tower::service_fn(move |request: Request<Body>| {
        let provider = Arc::clone(&provider);
        async move {
            let url = reqwest::Url::parse(&format!("http://cluster{}", request.uri())).unwrap();
            let path = url.path().to_owned();
            let answer =
                if let Some((_, path)) = path.split_once("/services/http:prometheus:9090/proxy") {
                    assert_eq!(request.method(), "GET");
                    provider(path, &url.query_pairs().into_owned().collect())
                } else {
                    Some(kubernetes(&path))
                };
            let Some((status, body)) = answer else {
                return std::future::pending().await;
            };
            Ok::<_, Infallible>(
                Response::builder()
                    .status(status)
                    .body(Body::from(body.into_bytes()))
                    .unwrap(),
            )
        }
    });
    FixedClusterAccess::new(kube::Client::new(service, "default")).access()
}

fn kubernetes(path: &str) -> Answer {
    let owned = |name: &str, kind: &str, owner: &str| {
        json!({
            "apiVersion": "meta.k8s.io/v1", "kind": "PartialObjectMetadata",
            "metadata": { "name": name, "namespace": "shop", "uid": "u", "ownerReferences": [
                { "apiVersion": "apps/v1", "kind": kind, "name": owner, "uid": "u", "controller": true }
            ]}
        })
    };
    // Each Pod requests 250m and 128Mi, and may use 500m. It has no memory limit.
    let pod = |name: &str, owner: &str| {
        let kind = if owner == "db" {
            "StatefulSet"
        } else {
            "ReplicaSet"
        };
        let mut pod = owned(name, kind, owner);
        pod["apiVersion"] = json!("v1");
        pod["kind"] = json!("Pod");
        pod["status"] = json!({ "phase": "Running" });
        pod["spec"] = json!({ "containers": [{ "name": "app", "resources": {
            "requests": { "cpu": "250m", "memory": "128Mi" }, "limits": { "cpu": "500m" }
        }}]});
        pod
    };
    let list = |items: Value| {
        let body = json!({
            "apiVersion": "meta.k8s.io/v1", "kind": "PartialObjectMetadataList",
            "metadata": {}, "items": items
        });
        (200, body.to_string())
    };
    if path.contains("/namespaces/secret/") || path.ends_with("/replicasets/other-1") {
        let status = json!({
            "apiVersion": "v1", "kind": "Status", "status": "Failure",
            "reason": "Forbidden", "message": "forbidden", "code": 403
        });
        return (403, status.to_string());
    }
    if path.ends_with("/replicasets") {
        return list(json!([
            owned("api-1", "Deployment", "api"),
            owned("other-1", "Deployment", "other")
        ]));
    }
    if path.ends_with("/pods") {
        let items = json!([
            pod("api-1-a", "api-1"),
            pod("api-1-b", "api-1"),
            pod("other-1-a", "other-1"),
            pod("db-0", "db")
        ]);
        let body = json!({
            "apiVersion": "v1", "kind": "PodList", "metadata": {}, "items": items
        });
        return (200, body.to_string());
    }
    if path.ends_with("/replicasets/api-1") {
        return (200, owned("api-1", "Deployment", "api").to_string());
    }
    for (name, owner) in [
        ("api-1-a", "api-1"),
        ("other-1-a", "other-1"),
        ("db-0", "db"),
    ] {
        if path.ends_with(&format!("/pods/{name}")) {
            return (200, pod(name, owner).to_string());
        }
    }
    panic!("unexpected Kubernetes request {path}");
}
