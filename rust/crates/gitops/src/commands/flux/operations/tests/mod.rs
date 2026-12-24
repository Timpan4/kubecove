//! Failure modes covered: a write for an unsupported or suspended object, a write after the
//! object, connection, permission or dry run changed, a review used twice, a lost answer sent
//! again or shown as success.
use super::*;
use crate::commands::FixedClusterAccess;
use crate::models::FluxOperationKind;
use http::{Method, Request, Response};
use kube::client::Body;
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

mod execute;
mod preview;
mod state;

type Handle = tower_test::mock::Handle<Request<Body>, Response<Body>>;

const KUSTOMIZE: &str = "kustomize.toolkit.fluxcd.io";
const HELM: &str = "helm.toolkit.fluxcd.io";
const SOURCE: &str = "source.toolkit.fluxcd.io";

/// How the API server answers the live write.
#[derive(Clone, Copy)]
enum Answer {
    Store,
    /// Stores the write and answers with this code.
    StoreThen(u16),
    /// Refuses the write with this code.
    Refuse(u16),
    /// Stores the write and drops the connection.
    Drop,
}

struct Server {
    /// `(group, version, kind, plural)` in discovery.
    kinds: Vec<(&'static str, &'static str, &'static str, &'static str)>,
    objects: BTreeMap<String, Value>,
    /// Merged into every dry run, as an admission webhook would.
    admission: Value,
    permission: Value,
    answer: Answer,
    /// Runs while the permission check is in flight.
    during_permission: Option<Box<dyn Fn() + Send>>,
    dry_runs: Vec<Value>,
    writes: Vec<Value>,
    permissions: Vec<Value>,
    requests: usize,
}

impl Server {
    fn path(&self, kind: &str, id: &str) -> String {
        let (group, version, _, plural) = self
            .kinds
            .iter()
            .find(|known| known.2 == kind)
            .expect("served kind");
        let (namespace, name) = id.split_once('/').expect("namespace/name");
        format!("/apis/{group}/{version}/namespaces/{namespace}/{plural}/{name}")
    }

    fn object(&mut self, kind: &str, id: &str) -> &mut Value {
        let path = self.path(kind, id);
        self.objects.get_mut(&path).expect("stored object")
    }

    /// `None` drops the connection.
    fn respond(&mut self, method: &Method, uri: &http::Uri, body: &Value) -> Option<(u16, Value)> {
        self.requests += 1;
        let path = uri.path();
        if path == "/apis/authorization.k8s.io/v1/selfsubjectaccessreviews" {
            self.permissions
                .push(body["spec"]["resourceAttributes"].clone());
            if let Some(hook) = &self.during_permission {
                hook();
            }
            let mut review = body.clone();
            review["status"] = self.permission.clone();
            return Some((201, review));
        }
        if *method == Method::PATCH {
            return self.patch(path, uri.query().unwrap_or_default(), body);
        }
        Some(
            self.objects
                .get(path)
                .map(|object| (200, object.clone()))
                .or_else(|| self.discovery(path))
                .unwrap_or_else(|| failure(404)),
        )
    }

    fn patch(&mut self, path: &str, query: &str, body: &Value) -> Option<(u16, Value)> {
        let dry_run = query.contains("dryRun=All");
        if dry_run {
            self.dry_runs.push(body.clone());
        } else {
            self.writes.push(body.clone());
        }
        let Some(current) = self.objects.get(path) else {
            return Some(failure(404));
        };
        if self.permission["allowed"] != true {
            return Some(failure(403));
        }
        if ["uid", "resourceVersion"]
            .iter()
            .any(|key| current["metadata"][*key] != body["metadata"][*key])
        {
            return Some(failure(409));
        }
        let mut after = current.clone();
        merge(&mut after, body);
        if dry_run {
            merge(&mut after, &self.admission);
            return Some((200, after));
        }
        if let Answer::Refuse(code) = self.answer {
            return Some(failure(code));
        }
        after["metadata"]["resourceVersion"] = json!("42");
        self.objects.insert(path.to_string(), after.clone());
        match self.answer {
            Answer::StoreThen(code) => Some(failure(code)),
            Answer::Drop => None,
            Answer::Store | Answer::Refuse(_) => Some((200, after)),
        }
    }

    fn discovery(&self, path: &str) -> Option<(u16, Value)> {
        if path == "/apis" {
            let mut groups: BTreeMap<&str, Vec<Value>> = BTreeMap::new();
            for (group, version, ..) in &self.kinds {
                let entry =
                    json!({ "groupVersion": format!("{group}/{version}"), "version": version });
                let versions = groups.entry(*group).or_default();
                if !versions.contains(&entry) {
                    versions.push(entry);
                }
            }
            let groups: Vec<_> = groups
                .into_iter()
                .map(|(name, versions)| {
                    json!({ "name": name, "preferredVersion": versions[0], "versions": versions })
                })
                .collect();
            return Some((
                200,
                json!({ "kind": "APIGroupList", "apiVersion": "v1", "groups": groups }),
            ));
        }
        let mut parts = path.strip_prefix("/apis/")?.split('/');
        let (group, version, plural) = (parts.next()?, parts.next()?, parts.next());
        let served: Vec<_> = self
            .kinds
            .iter()
            .filter(|kind| kind.0 == group && kind.1 == version)
            .collect();
        if let Some(plural) = plural {
            let kind = served.iter().find(|kind| kind.3 == plural)?.2;
            let items: Vec<_> = self
                .objects
                .values()
                .filter(|object| object["kind"] == kind)
                .collect();
            return Some((
                200,
                json!({ "kind": "List", "apiVersion": "v1", "metadata": { "resourceVersion": "9" }, "items": items }),
            ));
        }
        let resources: Vec<_> = served
            .iter()
            .map(|(_, _, kind, plural)| {
                json!({
                    "name": plural, "singularName": "", "namespaced": true, "kind": kind,
                    "verbs": ["get", "list", "watch", "patch"],
                })
            })
            .collect();
        (!resources.is_empty()).then(|| {
            (
                200,
                json!({
                    "kind": "APIResourceList", "apiVersion": "v1",
                    "groupVersion": format!("{group}/{version}"), "resources": resources,
                }),
            )
        })
    }
}

struct Cluster {
    access: Arc<FixedClusterAccess>,
    server: Arc<Mutex<Server>>,
    reviews: Arc<FluxOperationReviewStore>,
}

impl Cluster {
    fn new() -> Self {
        let (service, handle) = tower_test::mock::pair::<Request<Body>, Response<Body>>();
        let server = Arc::new(Mutex::new(Server {
            kinds: vec![
                (KUSTOMIZE, "v1", "Kustomization", "kustomizations"),
                (HELM, "v2", "HelmRelease", "helmreleases"),
                (SOURCE, "v1", "GitRepository", "gitrepositories"),
                (SOURCE, "v1", "HelmRepository", "helmrepositories"),
                (SOURCE, "v1", "HelmChart", "helmcharts"),
            ],
            objects: BTreeMap::new(),
            admission: json!({}),
            permission: json!({ "allowed": true }),
            answer: Answer::Store,
            during_permission: None,
            dry_runs: Vec::new(),
            writes: Vec::new(),
            permissions: Vec::new(),
            requests: 0,
        }));
        tokio::spawn(serve(handle, Arc::clone(&server)));
        Self {
            access: FixedClusterAccess::new(Client::new(service, "default")),
            server,
            reviews: Arc::default(),
        }
    }

    /// A Kustomization `flux-system/apps`, with the revision its source offers and the applied one.
    fn with_apps(suspended: bool, available: &str, applied: &str) -> Self {
        let cluster = Self::new();
        cluster.add(
            "GitRepository",
            "flux-system/apps",
            json!({ "url": "https://git.example.com/apps", "interval": "1m", "ref": { "branch": "main" } }),
            json!({
                "observedGeneration": 1, "artifact": { "revision": available },
                "conditions": [{ "type": "Ready", "status": "True", "reason": "Succeeded", "message": "", "observedGeneration": 1 }],
            }),
        );
        let mut spec = json!({
            "interval": "10m", "path": "./apps", "prune": true,
            "sourceRef": { "kind": "GitRepository", "name": "apps" },
            "dependsOn": [{ "name": "infra" }, { "name": "crds", "namespace": "base" }],
        });
        if suspended {
            spec["suspend"] = json!(true);
        }
        cluster.add(
            "Kustomization",
            "flux-system/apps",
            spec,
            json!({
                "observedGeneration": 1, "lastAppliedRevision": applied, "lastAttemptedRevision": applied,
                "inventory": { "entries": [] },
                "conditions": [{ "type": "Ready", "status": "True", "reason": "ReconciliationSucceeded", "message": "", "observedGeneration": 1 }],
            }),
        );
        cluster
    }

    fn with_release(spec: Value, status: Value) -> Self {
        let cluster = Self::new();
        cluster.add("HelmRelease", "flux-system/apps", spec, status);
        cluster
    }

    /// A suspended release whose last upgrade failed, so chart 1.0.0 is from an earlier attempt.
    fn with_failed_upgrade(offered: &str) -> Self {
        let cluster = Self::with_release(
            json!({ "suspend": true, "chartRef": { "kind": "HelmChart", "name": "web" } }),
            json!({
                "observedGeneration": 1, "lastAttemptedGeneration": 1,
                "helmChart": "flux-system/web", "lastAttemptedRevision": offered,
                "conditions": [
                    { "type": "Ready", "status": "False", "reason": "UpgradeFailed", "message": "", "observedGeneration": 1 },
                    { "type": "Released", "status": "False", "reason": "UpgradeFailed", "message": "", "observedGeneration": 1 },
                ],
                "history": [
                    { "version": 2, "status": "failed", "chartName": "web", "chartVersion": offered },
                    { "version": 1, "status": "deployed", "chartName": "web", "chartVersion": "1.0.0" },
                ],
            }),
        );
        cluster.add(
            "HelmChart",
            "flux-system/web",
            json!({ "chart": "web", "sourceRef": { "kind": "HelmRepository", "name": "stable" } }),
            json!({
                "observedGeneration": 1, "artifact": { "revision": offered },
                "conditions": [{ "type": "Ready", "status": "True", "reason": "ChartPullSucceeded", "message": "", "observedGeneration": 1 }],
            }),
        );
        cluster
    }

    fn add(&self, kind: &str, id: &str, spec: Value, status: Value) {
        self.server(|server| {
            let path = server.path(kind, id);
            let (group, version, ..) = *server
                .kinds
                .iter()
                .find(|known| known.2 == kind)
                .expect("served kind");
            let (namespace, name) = id.split_once('/').expect("namespace/name");
            server.objects.insert(
                path,
                json!({
                    "apiVersion": format!("{group}/{version}"), "kind": kind,
                    "metadata": {
                        "name": name, "namespace": namespace, "uid": format!("uid-{kind}"),
                        "resourceVersion": "41", "generation": 1,
                    },
                    "spec": spec, "status": status,
                }),
            );
        });
    }

    fn server<T>(&self, change: impl FnOnce(&mut Server) -> T) -> T {
        change(&mut self.server.lock().expect("server lock"))
    }

    fn writes(&self) -> Vec<Value> {
        self.server(|server| server.writes.clone())
    }

    async fn state(&self, target: FluxOperationTarget) -> Result<FluxOperationState, AppError> {
        self.access
            .scope()
            .run(get_flux_operation_state(FluxOperationStateRequest {
                target,
                kubeconfig_env_var: None,
            }))
            .await
    }

    async fn preview(
        &self,
        target: FluxOperationTarget,
        operation: FluxOperationKind,
    ) -> Result<FluxOperationPreview, AppError> {
        let store = ClusterLiveStore::default();
        let cancellations = BackendCancellationRegistry::default();
        self.access
            .scope()
            .run(preview_flux_operation(
                FluxOperationRequest {
                    target,
                    operation,
                    kubeconfig_env_var: None,
                },
                State::new(&*self.reviews),
                State::new(&store),
                State::new(&cancellations),
            ))
            .await
    }

    async fn execute(&self, review_id: &str) -> Result<FluxOperationResult, AppError> {
        self.access
            .scope()
            .run(execute_flux_operation(
                FluxOperationConfirmation {
                    review_id: review_id.to_string(),
                },
                State::new(&*self.reviews),
            ))
            .await
    }
}

fn target(kind: &str, api_version: &str) -> FluxOperationTarget {
    FluxOperationTarget {
        cluster_context: "dev".into(),
        api_version: api_version.into(),
        kind: kind.into(),
        namespace: "flux-system".into(),
        name: "apps".into(),
        uid: format!("uid-{kind}"),
    }
}

fn apps() -> FluxOperationTarget {
    target("Kustomization", "kustomize.toolkit.fluxcd.io/v1")
}

fn release() -> FluxOperationTarget {
    target("HelmRelease", "helm.toolkit.fluxcd.io/v2")
}

async fn serve(mut handle: Handle, server: Arc<Mutex<Server>>) {
    while let Some((request, send)) = handle.next_request().await {
        let (parts, body) = request.into_parts();
        let bytes = body.collect_bytes().await.expect("request body");
        let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        let answer = server
            .lock()
            .expect("server lock")
            .respond(&parts.method, &parts.uri, &body);
        match answer {
            Some((status, body)) => send.send_response(
                Response::builder()
                    .status(status)
                    .header(http::header::CONTENT_TYPE, "application/json")
                    .body(Body::from(serde_json::to_vec(&body).expect("JSON")))
                    .expect("response"),
            ),
            None => send.send_error(std::io::Error::from(std::io::ErrorKind::ConnectionReset)),
        }
    }
}

fn failure(code: u16) -> (u16, Value) {
    if code == 502 {
        // A gateway answers with its own JSON, which has no Kubernetes status code.
        return (code, json!({ "message": "private detail" }));
    }
    (
        code,
        json!({
            "kind": "Status", "apiVersion": "v1", "metadata": {}, "status": "Failure",
            "message": "private detail", "reason": "Test", "code": code,
        }),
    )
}

fn merge(target: &mut Value, patch: &Value) {
    let Some(patch) = patch.as_object() else {
        *target = patch.clone();
        return;
    };
    if !target.is_object() {
        *target = json!({});
    }
    for (key, value) in patch {
        merge(&mut target[key.as_str()], value);
    }
}
