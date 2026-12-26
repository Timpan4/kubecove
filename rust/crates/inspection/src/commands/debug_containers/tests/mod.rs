//! Failure modes covered: a container added to another, changed, finished or mirror Pod, a write
//! after the permission, connection, source or admission changed, a review used twice, a lost
//! answer sent again or shown as success, and an injected value that reaches the client.
use super::*;
use crate::commands::FixedClusterAccess;
use crate::models::{DebugPodTarget, DebugProfile, DebugShell};
use http::{Method, Request, Response};
use kube::Client;
use kube::client::Body;
use serde_json::json;
use std::sync::{Arc, Mutex};

mod execute;
mod preview;
mod state;

type Handle = tower_test::mock::Handle<Request<Body>, Response<Body>>;

const POD: &str = "/api/v1/namespaces/payments/pods/web-1";
const BUSYBOX: &str = "docker.io/library/busybox:1.38.0";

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
    pod: Option<Value>,
    /// Merged into the added container, as an admission webhook would.
    admission: Value,
    /// Code and message that admission refuses a dry run with.
    refusal: Option<(u16, &'static str)>,
    /// `verb subresource` pairs that RBAC denies.
    denied: Vec<&'static str>,
    answer: Answer,
    /// Runs while a permission check is in flight.
    during_permission: Option<Box<dyn Fn() + Send>>,
    permissions: Vec<Value>,
    dry_runs: Vec<Value>,
    writes: Vec<Value>,
}

impl Server {
    /// `None` drops the connection.
    fn respond(&mut self, method: &Method, uri: &http::Uri, body: &Value) -> Option<(u16, Value)> {
        let path = uri.path();
        if path == "/apis/authorization.k8s.io/v1/selfsubjectaccessreviews" {
            let asked = body["spec"]["resourceAttributes"].clone();
            if let Some(hook) = &self.during_permission {
                hook();
            }
            let pair = format!(
                "{} {}",
                asked["verb"].as_str().unwrap_or_default(),
                asked["subresource"].as_str().unwrap_or_default()
            );
            self.permissions.push(asked);
            let mut review = body.clone();
            review["status"] = json!({ "allowed": !self.denied.contains(&pair.as_str()) });
            return Some((201, review));
        }
        if *method == Method::PATCH && path == format!("{POD}/ephemeralcontainers") {
            return self.patch(uri.query().unwrap_or_default(), body);
        }
        if *method == Method::GET && path == POD {
            return Some(
                self.pod
                    .clone()
                    .map_or_else(|| failure(404), |pod| (200, pod)),
            );
        }
        panic!("unexpected request {method} {uri}");
    }

    fn patch(&mut self, query: &str, body: &Value) -> Option<(u16, Value)> {
        let dry_run = query.contains("dryRun=All");
        if dry_run {
            self.dry_runs.push(body.clone());
        } else {
            self.writes.push(body.clone());
        }
        let Some(mut after) = self.pod.clone() else {
            return Some(failure(404));
        };
        if ["uid", "resourceVersion"]
            .iter()
            .any(|key| after["metadata"][*key] != body["metadata"][*key])
        {
            return Some(failure(409));
        }
        if let Some((code, message)) = self.refusal {
            return Some((code, status(code, message)));
        }
        let mut added = body["spec"]["ephemeralContainers"][0].clone();
        for (key, value) in self.admission.as_object().into_iter().flatten() {
            added[key.as_str()] = value.clone();
        }
        let containers = &mut after["spec"]["ephemeralContainers"];
        if containers.is_null() {
            *containers = json!([]);
        }
        containers.as_array_mut().expect("list").push(added);
        if dry_run {
            return Some((200, after));
        }
        if let Answer::Refuse(code) = self.answer {
            return Some(failure(code));
        }
        after["metadata"]["resourceVersion"] = json!("42");
        self.pod = Some(after.clone());
        match self.answer {
            Answer::StoreThen(code) => Some(failure(code)),
            Answer::Drop => None,
            Answer::Store | Answer::Refuse(_) => Some((200, after)),
        }
    }
}

struct Cluster {
    access: Arc<FixedClusterAccess>,
    server: Arc<Mutex<Server>>,
    reviews: Arc<DebugContainerReviewStore>,
}

impl Cluster {
    /// A running Pod `payments/web-1` of a `ReplicaSet`, with the containers `app` and `proxy`.
    fn new() -> Self {
        let (service, handle) = tower_test::mock::pair::<Request<Body>, Response<Body>>();
        let server = Arc::new(Mutex::new(Server {
            pod: Some(json!({
                "apiVersion": "v1", "kind": "Pod",
                "metadata": {
                    "name": "web-1", "namespace": "payments", "uid": "uid-1", "resourceVersion": "41",
                    "ownerReferences": [{ "apiVersion": "apps/v1", "kind": "ReplicaSet", "name": "web", "uid": "rs", "controller": true }],
                },
                "spec": {
                    "nodeName": "node-a",
                    "containers": [{ "name": "app", "image": "app:1" }, { "name": "proxy", "image": "proxy:1" }],
                },
                "status": {
                    "phase": "Running",
                    "containerStatuses": [
                        { "name": "app", "image": "app:1", "imageID": "", "ready": true, "restartCount": 0, "state": { "running": {} } },
                        { "name": "proxy", "image": "proxy:1", "imageID": "", "ready": false, "restartCount": 4, "state": { "waiting": { "reason": "CrashLoopBackOff" } } },
                    ],
                },
            })),
            admission: json!({}),
            refusal: None,
            denied: Vec::new(),
            answer: Answer::Store,
            during_permission: None,
            permissions: Vec::new(),
            dry_runs: Vec::new(),
            writes: Vec::new(),
        }));
        tokio::spawn(serve(handle, Arc::clone(&server)));
        Self {
            access: FixedClusterAccess::new(Client::new(service, "default")),
            server,
            reviews: Arc::default(),
        }
    }

    fn server<T>(&self, change: impl FnOnce(&mut Server) -> T) -> T {
        change(&mut self.server.lock().expect("server lock"))
    }

    fn edit(&self, change: impl FnOnce(&mut Value)) {
        self.server(|server| change(server.pod.as_mut().expect("Pod")));
    }

    fn writes(&self) -> usize {
        self.server(|server| server.writes.len())
    }

    async fn state(&self) -> Result<DebugContainerState, AppError> {
        self.access
            .scope()
            .run(get_debug_container_state(DebugContainerStateRequest {
                target: pod(),
                kubeconfig_env_var: None,
            }))
            .await
    }

    async fn status(&self, container: &str) -> Result<DebugContainerObservation, AppError> {
        self.access
            .scope()
            .run(get_debug_container_status(DebugContainerStatusRequest {
                target: pod(),
                container: container.into(),
                kubeconfig_env_var: None,
            }))
            .await
    }

    async fn preview(
        &self,
        request: DebugContainerRequest,
    ) -> Result<DebugContainerPreview, AppError> {
        Box::pin(
            self.access
                .scope()
                .run(preview_debug_container(request, State::new(&*self.reviews))),
        )
        .await
    }

    async fn execute(&self, review_id: &str) -> Result<DebugContainerResult, AppError> {
        Box::pin(self.access.scope().run(execute_debug_container(
            DebugContainerConfirmation {
                review_id: review_id.into(),
            },
            State::new(&*self.reviews),
        )))
        .await
    }
}

fn pod() -> DebugPodTarget {
    DebugPodTarget {
        cluster_context: "kind-dev".into(),
        namespace: "payments".into(),
        pod_name: "web-1".into(),
        pod_uid: "uid-1".into(),
    }
}

fn request(profile: DebugProfile) -> DebugContainerRequest {
    DebugContainerRequest {
        target: pod(),
        image: BUSYBOX.into(),
        target_container: Some("app".into()),
        shell: DebugShell::Sh,
        profile,
        kubeconfig_env_var: None,
    }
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

fn status(code: u16, message: &str) -> Value {
    json!({
        "kind": "Status", "apiVersion": "v1", "metadata": {}, "status": "Failure",
        "message": message, "reason": "Test", "code": code,
    })
}

fn failure(code: u16) -> (u16, Value) {
    if code == 502 {
        // A gateway answers with its own JSON, which has no Kubernetes status code.
        return (code, json!({ "message": "gateway" }));
    }
    let mut body = status(code, "refused");
    if code == 404 {
        body["reason"] = json!("NotFound");
    }
    (code, body)
}
