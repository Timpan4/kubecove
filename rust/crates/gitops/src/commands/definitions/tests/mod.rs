//! Failure modes covered: a target set shown as complete when it is not, a rule read more loosely
//! than Argo CD reads it, a write after the targets changed or without permission, a deletion that
//! takes more or less with it than the preview says, and a credential that leaves the backend.
use super::*;
use crate::commands::FixedClusterAccess;
use crate::models::{
    DefinitionReview, DefinitionReviewRequest, PlanConfirmation, PlanInputFile, PlanRun,
    PlanRunRequest,
};
use http::{Method, Request, Response};
use kube::Client;
use kube::client::Body;
use kubecove_kube::commands::plan::{PlanReviewStore, PlanRunRegistry, get_plan_run, start_plan};
use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};

mod application_set;
mod draft;
mod flux;
mod retire;
mod review;

const ARGO: &str = "argoproj.io/v1alpha1";
const SOURCE: &str = "source.toolkit.fluxcd.io/v1";
const KUSTOMIZE: &str = "kustomize.toolkit.fluxcd.io/v1";
const NOTIFICATION: &str = "notification.toolkit.fluxcd.io/v1beta3";
const KINDS: [(&str, &str, &str); 6] = [
    ("Application", "applications", ARGO),
    ("ApplicationSet", "applicationsets", ARGO),
    ("AppProject", "appprojects", ARGO),
    ("GitRepository", "gitrepositories", SOURCE),
    ("Kustomization", "kustomizations", KUSTOMIZE),
    ("Provider", "providers", NOTIFICATION),
];

#[derive(Default)]
struct Cluster {
    /// By API path.
    objects: BTreeMap<String, Value>,
    /// Plurals whose reads answer 403.
    unreadable: Vec<&'static str>,
    write_denied: bool,
    /// Why every write is invalid.
    invalid: Option<String>,
    requests: usize,
    writes: Vec<(String, Value)>,
}

fn path_of(object: &Value) -> String {
    let kind = object["kind"].as_str().unwrap();
    let (_, plural, version) = KINDS.iter().find(|known| known.0 == kind).unwrap();
    let metadata = &object["metadata"];
    format!(
        "/apis/{version}/namespaces/{}/{plural}/{}",
        metadata["namespace"].as_str().unwrap(),
        metadata["name"].as_str().unwrap()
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
            merge(&mut target[key], value);
        }
    }
}

fn refusal(code: u16) -> (u16, Value) {
    let reason = match code {
        403 => "Forbidden",
        404 => "NotFound",
        _ => "Conflict",
    };
    (
        code,
        json!({ "kind": "Status", "apiVersion": "v1", "status": "Failure", "code": code, "reason": reason, "message": "refused" }),
    )
}

impl Cluster {
    fn answer(&mut self, method: &Method, path: &str, dry_run: bool, body: &Value) -> (u16, Value) {
        self.requests += 1;
        if path.ends_with("/selfsubjectaccessreviews") {
            let mut review = body.clone();
            review["status"] = json!({ "allowed": !self.write_denied });
            return (201, review);
        }
        if *method == Method::GET {
            return self.read(path);
        }
        if self.write_denied {
            return refusal(403);
        }
        if let Some(message) = &self.invalid {
            let (code, mut status) = refusal(422);
            status["reason"] = json!("Invalid");
            status["message"] = json!(message);
            return (code, status);
        }
        if !dry_run {
            self.writes.push((format!("{method} {path}"), body.clone()));
        }
        let (path, after) = if *method == Method::POST {
            let mut object = body.clone();
            object["metadata"]["uid"] = json!("created");
            (path_of(&object), Some(object))
        } else {
            let Some(live) = self.objects.get(path) else {
                return refusal(404);
            };
            let bound = if *method == Method::PATCH {
                &body["metadata"]
            } else {
                &body["preconditions"]
            };
            if bound["uid"] != live["metadata"]["uid"] {
                return refusal(409);
            }
            let after = (*method == Method::PATCH).then(|| {
                let mut object = live.clone();
                merge(&mut object, body);
                object
            });
            (path.to_owned(), after)
        };
        if !dry_run {
            match &after {
                Some(object) => self.objects.insert(path, object.clone()),
                None => self.objects.remove(&path),
            };
        }
        let gone = json!({ "kind": "Status", "apiVersion": "v1", "status": "Success" });
        (200, after.unwrap_or(gone))
    }

    fn read(&self, path: &str) -> (u16, Value) {
        if path == "/apis" {
            let groups = [ARGO, SOURCE, KUSTOMIZE, NOTIFICATION].map(|served| {
                let (group, version) = served.split_once('/').unwrap();
                let version = json!({ "groupVersion": served, "version": version });
                json!({ "name": group, "preferredVersion": version, "versions": [version] })
            });
            return (
                200,
                json!({ "kind": "APIGroupList", "apiVersion": "v1", "groups": groups }),
            );
        }
        let served = |known: &&(&str, &str, &str)| path == format!("/apis/{}", known.2);
        if let Some((_, _, version)) = KINDS.iter().find(served) {
            let resources: Vec<_> = KINDS
                .iter()
                .filter(served)
                .map(|(kind, plural, _)| {
                    json!({
                        "name": plural, "singularName": "", "namespaced": true, "kind": kind,
                        "verbs": ["get", "list", "watch", "patch", "create", "delete"],
                    })
                })
                .collect();
            return (
                200,
                json!({ "kind": "APIResourceList", "apiVersion": "v1", "groupVersion": version, "resources": resources }),
            );
        }
        if let Some(object) = self.objects.get(path) {
            return (200, object.clone());
        }
        if path.starts_with("/api/v1/namespaces/") {
            let namespace =
                json!({ "kind": "Namespace", "apiVersion": "v1", "metadata": { "name": "any" } });
            return if path.ends_with("/missing") {
                refusal(404)
            } else {
                (200, namespace)
            };
        }
        let Some((_, plural)) = path.rsplit_once('/') else {
            return refusal(404);
        };
        if self.unreadable.contains(&plural) {
            return refusal(403);
        }
        let Some((_, _, version)) = KINDS.iter().find(|known| known.1 == plural) else {
            return refusal(404);
        };
        let inside = if path.contains("/namespaces/") {
            format!("{path}/")
        } else {
            format!("/apis/{version}/namespaces/")
        };
        let items: Vec<_> = self
            .objects
            .iter()
            .filter(|(known, _)| {
                known.starts_with(&inside) && known.contains(&format!("/{plural}/"))
            })
            .map(|(_, object)| object)
            .collect();
        (
            200,
            json!({ "kind": "List", "apiVersion": "v1", "metadata": { "resourceVersion": "9" }, "items": items }),
        )
    }
}

struct Lab {
    access: Arc<FixedClusterAccess>,
    client: Client,
    cluster: Arc<Mutex<Cluster>>,
    reviews: PlanReviewStore,
    runs: PlanRunRegistry,
}

impl Lab {
    fn new(objects: &[Value]) -> Self {
        let (service, mut handle) = tower_test::mock::pair::<Request<Body>, Response<Body>>();
        let cluster = Arc::new(Mutex::new(Cluster::default()));
        let server = Arc::clone(&cluster);
        tokio::spawn(async move {
            while let Some((request, send)) = handle.next_request().await {
                let (parts, body) = request.into_parts();
                let bytes = body.collect_bytes().await.unwrap();
                let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                let dry_run = parts.uri.query().unwrap_or_default().contains("dryRun=All")
                    || body["dryRun"].is_array();
                let (status, answer) =
                    server
                        .lock()
                        .unwrap()
                        .answer(&parts.method, parts.uri.path(), dry_run, &body);
                send.send_response(
                    Response::builder()
                        .status(status)
                        .header("content-type", "application/json")
                        .body(Body::from(serde_json::to_vec(&answer).unwrap()))
                        .unwrap(),
                );
            }
        });
        let client = Client::new(service, "default");
        let lab = Self {
            access: FixedClusterAccess::new(client.clone()),
            client,
            cluster,
            reviews: PlanReviewStore::default(),
            runs: PlanRunRegistry::default(),
        };
        for object in objects {
            lab.add(object.clone());
        }
        lab
    }

    fn cluster(&self) -> MutexGuard<'_, Cluster> {
        self.cluster.lock().unwrap()
    }

    fn add(&self, mut object: Value) {
        let kind = object["kind"].as_str().unwrap().to_owned();
        let name = object["metadata"]["name"].as_str().unwrap().to_owned();
        object["metadata"]["uid"] = json!(format!("{kind}-{name}"));
        object["metadata"]["resourceVersion"] = json!("1");
        self.cluster().objects.insert(path_of(&object), object);
    }

    async fn preview(&self, request: &DefinitionRequest) -> Result<DefinitionPreview, AppError> {
        let reader = Reader {
            client: self.client.clone(),
        };
        Box::pin(prepare(&reader, None, request))
            .await
            .map(|prepared| prepared.preview)
    }

    /// The live definition as the start of a draft.
    async fn state(&self, live: &Value) -> DefinitionState {
        let DefinitionIntent::Retire { target, .. } =
            retirement(live, DefinitionRetirementMode::Orphan).intent
        else {
            unreachable!()
        };
        let request = DefinitionStateRequest {
            cluster_context: "dev".into(),
            target,
            kubeconfig_env_var: None,
        };
        self.access
            .scope()
            .run(Box::pin(get_gitops_definition(request)))
            .await
            .unwrap()
    }

    /// The review of a preview that the user read.
    async fn review(
        &self,
        definition: &DefinitionRequest,
        target_digest: &str,
    ) -> Result<DefinitionReview, AppError> {
        let request = DefinitionReviewRequest {
            definition: definition.clone(),
            target_digest: target_digest.to_owned(),
        };
        let connections = ArgoConnectionStore::default();
        let cancellations = BackendCancellationRegistry::default();
        self.access
            .scope()
            .run(Box::pin(review_gitops_definition(
                request,
                None,
                None,
                State::new(&self.reviews),
                State::new(&connections),
                State::new(&cancellations),
            )))
            .await
    }

    async fn start(&self, review: &DefinitionReview) -> Result<PlanRun, AppError> {
        let confirmation = PlanConfirmation {
            review_id: review.plan.review_id.clone().expect("a confirmable review"),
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

    /// Reviews and applies the change, and returns the writes as `METHOD path`.
    async fn apply(&self, request: &DefinitionRequest) -> Vec<String> {
        let preview = self.preview(request).await.unwrap();
        assert_eq!(preview.direct_blocked_reason, None);
        let review = self.review(request, &preview.target_digest).await.unwrap();
        self.run(&review).await
    }

    async fn run(&self, review: &DefinitionReview) -> Vec<String> {
        let run = self.start(review).await.unwrap();
        self.settled(&run).await;
        self.written()
    }

    async fn settled(&self, run: &PlanRun) -> PlanRun {
        for _ in 0..1_000 {
            let request = PlanRunRequest {
                run_id: run.run_id.clone(),
            };
            let run = get_plan_run(request, State::new(&self.runs)).unwrap();
            if run.finished_at.is_some() {
                return run;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        panic!("the run did not end");
    }

    fn written(&self) -> Vec<String> {
        self.cluster()
            .writes
            .iter()
            .map(|(line, _)| line.clone())
            .collect()
    }
}

fn request(intent: DefinitionIntent) -> DefinitionRequest {
    DefinitionRequest {
        cluster_context: "dev".into(),
        intent,
        argo_connection_id: None,
        workspace_id: None,
        kubeconfig_env_var: None,
    }
}

fn draft_of(objects: &[Value]) -> DefinitionRequest {
    let files = objects
        .iter()
        .enumerate()
        .map(|(index, object)| PlanInputFile {
            path: format!("{index}.yaml"),
            content: object.to_string(),
        })
        .collect();
    request(DefinitionIntent::Change { files })
}

fn retirement(object: &Value, mode: DefinitionRetirementMode) -> DefinitionRequest {
    let (kind, name) = (
        object["kind"].as_str().unwrap(),
        object["metadata"]["name"].as_str().unwrap(),
    );
    request(DefinitionIntent::Retire {
        target: PlanSelectedObject {
            object: PlanObjectRef {
                api_version: object["apiVersion"].as_str().unwrap().into(),
                kind: kind.into(),
                namespace: Some(object["metadata"]["namespace"].as_str().unwrap().into()),
                name: name.into(),
            },
            uid: format!("{kind}-{name}"),
        },
        mode,
    })
}

fn definition(kind: &str, name: &str, spec: &Value) -> Value {
    json!({
        "apiVersion": "argoproj.io/v1alpha1", "kind": kind,
        "metadata": { "name": name, "namespace": "argocd" }, "spec": spec,
    })
}

/// A project that allows every repository and the tenant namespaces of this cluster.
fn project() -> Value {
    definition(
        "AppProject",
        "tenants",
        &json!({
            "sourceRepos": ["*"],
            "destinations": [{ "server": "https://kubernetes.default.svc", "namespace": "tenant-*" }],
        }),
    )
}

fn app_spec(namespace: &str) -> Value {
    json!({
        "project": "tenants",
        "source": { "repoURL": "https://git.example.com/apps", "path": "web", "targetRevision": "main" },
        "destination": { "server": "https://kubernetes.default.svc", "namespace": namespace },
    })
}

/// Lines such as `Added Application tenant-a`, for every target but the definitions.
fn effects(preview: &DefinitionPreview) -> Vec<String> {
    preview
        .targets
        .iter()
        .filter(|target| target.relation != DefinitionRelation::Definition)
        .map(|target| {
            format!(
                "{:?} {} {}",
                target.effect, target.object.kind, target.object.name
            )
        })
        .collect()
}

fn errors(preview: &DefinitionPreview) -> Vec<&str> {
    preview
        .issues
        .iter()
        .filter(|issue| issue.severity == DefinitionIssueSeverity::Error)
        .map(|issue| issue.message.as_str())
        .collect()
}
