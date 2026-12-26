//! Failure modes covered: a credential in anything but the one write, a write after the reference,
//! the target, or the permission changed, a write to a managed object, a removal that hides what
//! depends on it, a lost answer sent again, and a change that locks users out.
use super::*;
use crate::commands::FixedClusterAccess;
use crate::models::{
    ArgoProjectDestination, ArgoProjectSettings, GitOpsAdminTarget, GitOpsCredentialReference,
    PlanConfirmation, PlanItemOutcomeState as Outcome, PlanRun, PlanRunRequest,
};
use crate::runtime::State;
use base64::{Engine, engine::general_purpose::STANDARD};
use http::{Method, Request, Response, header::ACCEPT};
use kube::client::Body;
use kubecove_kube::commands::plan::{PlanRunRegistry, get_plan_run, start_plan};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

mod connections;
mod projects;

const MARKER: &str = "marker-hunter2-value";
const SECRETS: &str = "/api/v1/namespaces/argocd/secrets";
const ARGO: &str = "/apis/argoproj.io/v1alpha1";

struct Sent {
    method: Method,
    path: String,
    dry_run: bool,
    body: Value,
}

#[derive(Default)]
struct Server {
    objects: BTreeMap<String, Value>,
    /// `verb resource` pairs that the access review denies.
    denied: Vec<&'static str>,
    /// Lists that Kubernetes refuses, by path.
    denied_lists: Vec<String>,
    /// The next live write is stored, and its answer never arrives.
    lose_answer: bool,
    /// Every request, in order.
    sent: Vec<Sent>,
    /// Paths of Secrets that were read with their values.
    values_read: Vec<String>,
}

impl Server {
    /// `None` drops the connection.
    fn respond(
        &mut self,
        method: &Method,
        path: &str,
        query: &str,
        metadata_only: bool,
        body: &Value,
    ) -> Option<(u16, Value)> {
        let dry_run = query.contains("dryRun=All") || body["dryRun"].is_array();
        self.sent.push(Sent {
            method: method.clone(),
            path: path.to_owned(),
            dry_run,
            body: body.clone(),
        });
        if path.ends_with("/selfsubjectaccessreviews") {
            let asked = &body["spec"]["resourceAttributes"];
            let asked = format!(
                "{} {}",
                asked["verb"].as_str().unwrap(),
                asked["resource"].as_str().unwrap()
            );
            let mut review = body.clone();
            review["status"] = json!({ "allowed": !self.denied.contains(&asked.as_str()) });
            return Some((201, review));
        }
        if *method == Method::GET {
            return Some(self.read(path, query, metadata_only));
        }
        let (path, object) = match *method {
            Method::POST => {
                let path = format!("{path}/{}", body["metadata"]["name"].as_str().unwrap());
                if self.objects.contains_key(&path) {
                    return Some(failure(409));
                }
                let mut object = body.clone();
                object["metadata"]["uid"] = json!("uid-new");
                (path, Some(object))
            }
            Method::PATCH | Method::DELETE => {
                let Some(live) = self.objects.get(path) else {
                    return Some(failure(404));
                };
                let bound = if *method == Method::PATCH {
                    &body["metadata"]
                } else {
                    &body["preconditions"]
                };
                if ["uid", "resourceVersion"]
                    .iter()
                    .any(|key| bound[*key] != live["metadata"][*key])
                {
                    return Some(failure(409));
                }
                let mut object = live.clone();
                merge(&mut object, body);
                (
                    path.to_owned(),
                    (*method == Method::PATCH).then_some(object),
                )
            }
            _ => panic!("unexpected {method} {path}"),
        };
        let answer = object.clone().unwrap_or_else(
            || json!({ "kind": "Status", "apiVersion": "v1", "status": "Success" }),
        );
        if !dry_run {
            match object {
                Some(object) => self.objects.insert(path, object),
                None => self.objects.remove(&path),
            };
            if std::mem::take(&mut self.lose_answer) {
                return None;
            }
        }
        Some((200, answer))
    }

    fn read(&mut self, path: &str, query: &str, metadata_only: bool) -> (u16, Value) {
        if let Some(object) = self.objects.get(path) {
            let mut object = object.clone();
            if metadata_only {
                object = json!({
                    "kind": "PartialObjectMetadata", "apiVersion": "meta.k8s.io/v1",
                    "metadata": object["metadata"],
                });
            } else if path.starts_with(SECRETS) {
                self.values_read.push(path.to_owned());
            }
            return (200, object);
        }
        if self.denied_lists.iter().any(|denied| denied == path) {
            return failure(403);
        }
        match path {
            "/apis" => {
                let version =
                    json!({ "groupVersion": "argoproj.io/v1alpha1", "version": "v1alpha1" });
                (
                    200,
                    json!({ "kind": "APIGroupList", "apiVersion": "v1", "groups": [{
                        "name": "argoproj.io", "preferredVersion": version, "versions": [version],
                    }] }),
                )
            }
            ARGO => {
                let resource = |kind: &str, plural: &str| {
                    json!({
                        "name": plural, "singularName": "", "namespaced": true, "kind": kind,
                        "verbs": ["get", "list", "patch", "create", "delete"],
                    })
                };
                (
                    200,
                    json!({
                        "kind": "APIResourceList", "apiVersion": "v1",
                        "groupVersion": "argoproj.io/v1alpha1",
                        "resources": [
                            resource("Application", "applications"),
                            resource("ApplicationSet", "applicationsets"),
                            resource("AppProject", "appprojects"),
                        ],
                    }),
                )
            }
            _ => {
                let plural = path.rsplit('/').next().unwrap();
                let list = ["secrets", "applications", "applicationsets"].contains(&plural);
                if !list {
                    return failure(404);
                }
                let marker = format!("/{plural}/");
                let items: Vec<_> = self
                    .objects
                    .iter()
                    .filter(|(path, _)| path.contains(&marker))
                    // Secrets are only listed by the type of registration.
                    .filter(|(_, object)| {
                        let kind = &object["metadata"]["labels"]["argocd.argoproj.io/secret-type"];
                        plural != "secrets"
                            || kind.as_str().is_some_and(|kind| {
                                query
                                    .split('&')
                                    .any(|part| part.ends_with(&format!("secret-type%3D{kind}")))
                            })
                    })
                    .map(|(_, object)| object.clone())
                    .collect();
                (
                    200,
                    json!({ "kind": "List", "apiVersion": "v1", "metadata": {}, "items": items }),
                )
            }
        }
    }
}

struct Lab {
    access: Arc<FixedClusterAccess>,
    server: Arc<Mutex<Server>>,
    reviews: PlanReviewStore,
    runs: PlanRunRegistry,
}

impl Lab {
    fn new() -> Self {
        let (service, mut handle) = tower_test::mock::pair::<Request<Body>, Response<Body>>();
        let server = Arc::new(Mutex::new(Server::default()));
        let answering = Arc::clone(&server);
        tokio::spawn(async move {
            while let Some((request, send)) = handle.next_request().await {
                let (parts, body) = request.into_parts();
                let bytes = body.collect_bytes().await.unwrap();
                let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                let metadata_only = parts.headers.get(ACCEPT).is_some_and(|accept| {
                    accept.to_str().unwrap().contains("PartialObjectMetadata")
                });
                let answer = answering.lock().unwrap().respond(
                    &parts.method,
                    parts.uri.path(),
                    parts.uri.query().unwrap_or_default(),
                    metadata_only,
                    &body,
                );
                match answer {
                    Some((code, body)) => send.send_response(
                        Response::builder()
                            .status(code)
                            .header("content-type", "application/json")
                            .body(Body::from(serde_json::to_vec(&body).unwrap()))
                            .unwrap(),
                    ),
                    None => {
                        send.send_error(std::io::Error::from(std::io::ErrorKind::ConnectionReset));
                    }
                }
            }
        });
        Self {
            access: FixedClusterAccess::new(Client::new(service, "default")),
            server,
            reviews: PlanReviewStore::default(),
            runs: PlanRunRegistry::default(),
        }
    }

    fn server(&self) -> MutexGuard<'_, Server> {
        self.server.lock().unwrap()
    }

    fn add(&self, path: String, mut object: Value) {
        let name = path.rsplit('/').next().unwrap().to_owned();
        let metadata = &mut object["metadata"];
        metadata["name"] = json!(name);
        metadata["uid"] = json!(format!("uid-{name}"));
        metadata["resourceVersion"] = json!("41");
        if metadata["namespace"].is_null() {
            metadata["namespace"] = json!("argocd");
        }
        self.server().objects.insert(path, object);
    }

    fn secret(&self, name: &str, metadata: &Value, data: &[(&str, &str)]) {
        let data: BTreeMap<_, _> = data
            .iter()
            .map(|(key, value)| (*key, STANDARD.encode(value)))
            .collect();
        self.add(
            format!("{SECRETS}/{name}"),
            json!({
                "apiVersion": "v1", "kind": "Secret", "metadata": metadata,
                "type": "Opaque", "data": data,
            }),
        );
    }

    /// A Secret that registers a repository, or with `cluster` a destination.
    fn registration(&self, name: &str, secret_type: &str, data: &[(&str, &str)]) {
        let labels = json!({ "labels": { "argocd.argoproj.io/secret-type": secret_type } });
        self.secret(name, &labels, data);
    }

    fn argo(&self, plural: &str, namespace: &str, name: &str, spec: &Value) {
        let kind = match plural {
            "applications" => "Application",
            "applicationsets" => "ApplicationSet",
            _ => "AppProject",
        };
        self.add(
            format!("{ARGO}/namespaces/{namespace}/{plural}/{name}"),
            json!({
                "apiVersion": "argoproj.io/v1alpha1", "kind": kind,
                "metadata": { "namespace": namespace }, "spec": spec,
            }),
        );
    }

    fn touch(&self, path: &str) {
        self.server().objects.get_mut(path).unwrap()["metadata"]["resourceVersion"] = json!("42");
    }

    async fn review(&self, change: GitOpsAdminChange) -> Result<PlanPreview, AppError> {
        let request = GitOpsAdminRequest {
            cluster_context: "dev".into(),
            namespace: "argocd".into(),
            change,
            kubeconfig_env_var: None,
        };
        let answer = self
            .access
            .scope()
            .run(Box::pin(preview(request, &self.reviews)))
            .await;
        match &answer {
            Ok(preview) => {
                assert_hidden(&format!("{preview:?}"));
                assert_hidden(&serde_json::to_string(preview).unwrap());
            }
            Err(error) => assert_hidden(&format!("{error:?} {}", error.message)),
        }
        // A review never writes and never puts a credential into a request.
        assert_eq!(self.writes(), [] as [serde_json::Value; 0]);
        answer
    }

    async fn start(&self, preview: &PlanPreview) -> Result<PlanRun, AppError> {
        assert_eq!(preview.blocked_reason, None);
        let confirmation = PlanConfirmation {
            review_id: preview.review_id.clone().unwrap(),
        };
        self.access
            .scope()
            .run(Box::pin(start_plan(
                confirmation,
                State::new(&self.reviews),
                State::new(&self.runs),
            )))
            .await
    }

    /// Confirms and answers with the state and message of the only item.
    async fn confirm(&self, preview: &PlanPreview) -> (Outcome, String) {
        let started = self.start(preview).await.unwrap();
        for _ in 0..1_000 {
            let request = PlanRunRequest {
                run_id: started.run_id.clone(),
            };
            let run = get_plan_run(request, State::new(&self.runs)).unwrap();
            assert_hidden(&format!("{run:?}"));
            assert_hidden(&serde_json::to_string(&run).unwrap());
            if run.finished_at.is_some() {
                let item = &run.items[0];
                return (item.state, item.message.clone().unwrap_or_default());
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("the run did not end");
    }

    /// The bodies of the live writes. No other request may hold the credential.
    fn writes(&self) -> Vec<Value> {
        let server = self.server();
        let reads = |sent: &&Sent| {
            sent.dry_run
                || sent.method == Method::GET
                || sent.path.ends_with("/selfsubjectaccessreviews")
        };
        for sent in server.sent.iter().filter(reads) {
            assert_hidden(&sent.path);
            assert_hidden(&sent.body.to_string());
        }
        server
            .sent
            .iter()
            .filter(|sent| !reads(sent))
            .map(|sent| sent.body.clone())
            .collect()
    }
}

fn assert_hidden(text: &str) {
    assert!(!text.contains(MARKER), "{text}");
    assert!(!text.contains(&STANDARD.encode(MARKER)), "{text}");
}

fn target(name: &str) -> GitOpsAdminTarget {
    GitOpsAdminTarget {
        name: name.into(),
        uid: format!("uid-{name}"),
    }
}

fn credential(name: &str) -> GitOpsCredentialReference {
    GitOpsCredentialReference::Secret {
        name: name.into(),
        uid: format!("uid-{name}"),
    }
}

/// The reason of a Plan that cannot be confirmed, which its only item repeats.
fn blocked(preview: &PlanPreview) -> &str {
    assert_eq!(preview.review_id, None);
    assert_eq!(preview.items[0].review, PlanItemReviewState::Blocked);
    assert_eq!(preview.items[0].reason, preview.blocked_reason);
    preview.blocked_reason.as_deref().unwrap()
}

fn failure(code: u16) -> (u16, Value) {
    (
        code,
        json!({
            "kind": "Status", "apiVersion": "v1", "metadata": {}, "status": "Failure",
            "message": "refused", "reason": if code == 403 { "Forbidden" } else { "Test" },
            "code": code,
        }),
    )
}

fn merge(target: &mut Value, patch: &Value) {
    let Some(fields) = patch.as_object() else {
        target.clone_from(patch);
        return;
    };
    if !target.is_object() {
        *target = json!({});
    }
    for (key, value) in fields {
        if value.is_null() {
            target.as_object_mut().unwrap().remove(key);
        } else {
            merge(&mut target[key.as_str()], value);
        }
    }
}
