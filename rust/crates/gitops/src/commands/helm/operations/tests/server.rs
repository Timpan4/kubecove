//! The fake API server.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use flate2::read::GzDecoder;
use http::{Method, Request, Response};
use kube::{Client, client::Body};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::Read as _,
    sync::{Arc, Mutex},
};

pub(super) enum Reply {
    Status(u16, String),
    /// The write is stored, but its answer never arrives.
    StoredThenLost,
    /// Runs while the request is in flight, which is then answered as usual.
    Meanwhile(Box<dyn FnOnce() + Send>),
}

#[derive(Default)]
pub(super) struct Api {
    pub(super) objects: BTreeMap<String, Value>,
    /// Live writes as `METHOD path`, in the order they arrived.
    pub(super) writes: Vec<String>,
    /// `verb resource` pairs that the access review denies.
    pub(super) denied: Vec<&'static str>,
    /// Used once each, for the first request whose `METHOD path` (with ` dry-run`) is equal.
    pub(super) replies: Vec<(String, Reply)>,
    /// The condition that a new Job gets, `Complete` when unset.
    pub(super) job_ends: Option<&'static str>,
    versions: u64,
}

const KINDS: [(&str, &str, &str, bool); 7] = [
    ("v1", "Namespace", "namespaces", false),
    ("v1", "ConfigMap", "configmaps", true),
    ("v1", "Secret", "secrets", true),
    ("v1", "ServiceAccount", "serviceaccounts", true),
    (
        "v1",
        "PersistentVolumeClaim",
        "persistentvolumeclaims",
        true,
    ),
    ("batch/v1", "Job", "jobs", true),
    (
        "apiextensions.k8s.io/v1",
        "CustomResourceDefinition",
        "customresourcedefinitions",
        false,
    ),
];

pub(super) fn base64(text: &str) -> String {
    STANDARD.encode(text)
}

pub(super) fn decode_release(secret: &Value) -> Value {
    let outer = STANDARD
        .decode(secret["data"]["release"].as_str().unwrap())
        .unwrap();
    let mut json = Vec::new();
    GzDecoder::new(STANDARD.decode(outer).unwrap().as_slice())
        .read_to_end(&mut json)
        .unwrap();
    serde_json::from_slice(&json).unwrap()
}

pub(super) fn path_of(object: &Value) -> String {
    let (version, kind) = (&object["apiVersion"], &object["kind"]);
    let (version, _, plural, _) = KINDS
        .iter()
        .find(|known| *version == known.0 && *kind == known.1)
        .unwrap_or_else(|| panic!("unknown kind {version} {kind}"));
    let root = if *version == "v1" { "api" } else { "apis" };
    let name = object["metadata"]["name"].as_str().unwrap();
    match object["metadata"]["namespace"].as_str() {
        Some(namespace) => format!("/{root}/{version}/namespaces/{namespace}/{plural}/{name}"),
        None => format!("/{root}/{version}/{plural}/{name}"),
    }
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

fn answer(code: u16, value: &Value) -> Response<Body> {
    Response::builder()
        .status(code)
        .header("content-type", "application/json")
        .body(Body::from(serde_json::to_vec(value).unwrap()))
        .unwrap()
}

fn refusal(code: u16, message: &str) -> Response<Body> {
    let reason = match code {
        403 => "Forbidden",
        404 => "NotFound",
        409 => "Conflict",
        _ => "Refused",
    };
    answer(
        code,
        &json!({
            "kind": "Status", "apiVersion": "v1", "status": "Failure",
            "code": code, "message": message, "reason": reason,
        }),
    )
}

/// The resources of one API version, or nothing for another path.
fn discovery(path: &str) -> Option<Value> {
    let version = path
        .strip_prefix("/api/")
        .or_else(|| path.strip_prefix("/apis/"))?;
    let resources: Vec<_> = KINDS
        .iter()
        .filter(|kind| kind.0 == version)
        .map(|(_, kind, plural, namespaced)| {
            json!({
                "name": plural, "singularName": "", "kind": kind, "namespaced": namespaced,
                "verbs": ["get", "list", "create", "patch", "update", "delete"],
            })
        })
        .collect();
    (!resources.is_empty()).then(|| {
        json!({
            "kind": "APIResourceList", "apiVersion": "v1",
            "groupVersion": version, "resources": resources,
        })
    })
}

impl Api {
    /// Stores an object as if another client had written it.
    pub(super) fn insert(&mut self, mut object: Value) {
        self.versions += 1;
        let metadata = &mut object["metadata"];
        if metadata["uid"].is_null() {
            metadata["uid"] = json!(format!("uid-{}", self.versions));
        }
        metadata["resourceVersion"] = json!(format!("{}", self.versions));
        self.objects.insert(path_of(&object), object);
    }

    /// Changes a stored object as another client would.
    pub(super) fn edit(&mut self, path: &str, change: impl FnOnce(&mut Value)) {
        let mut object = self.objects[path].clone();
        change(&mut object);
        self.insert(object);
    }

    /// `None` drops the connection.
    fn handle(&mut self, method: &Method, path: &str, query: &str, body: &Value) -> Handled {
        if path.ends_with("/selfsubjectaccessreviews") {
            let asked = &body["spec"]["resourceAttributes"];
            let asked = format!(
                "{} {}",
                asked["verb"].as_str().unwrap(),
                asked["resource"].as_str().unwrap()
            );
            let mut review = body.clone();
            review["status"] = json!({ "allowed": !self.denied.contains(&asked.as_str()) });
            return Handled::Answer(answer(201, &review));
        }
        let dry_run = query.contains("dryRun=All") || body["dryRun"].is_array();
        let mode = if dry_run { " dry-run" } else { "" };
        let key = format!("{method} {path}{mode}");
        if method != Method::GET && !dry_run {
            self.writes.push(key.clone());
        }
        let reply = self
            .replies
            .iter()
            .position(|(wanted, _)| *wanted == key)
            .map(|index| self.replies.remove(index).1);
        match reply {
            Some(Reply::Status(code, message)) => Handled::Answer(refusal(code, &message)),
            Some(Reply::StoredThenLost) => {
                self.answer(method, path, dry_run, body);
                Handled::Lost
            }
            Some(Reply::Meanwhile(act)) => {
                Handled::After(act, self.answer(method, path, dry_run, body))
            }
            None => Handled::Answer(self.answer(method, path, dry_run, body)),
        }
    }

    fn answer(
        &mut self,
        method: &Method,
        path: &str,
        dry_run: bool,
        body: &Value,
    ) -> Response<Body> {
        match method.as_str() {
            "GET" => {
                if let Some(object) = self.objects.get(path) {
                    return answer(200, object);
                }
                if let Some(resources) = discovery(path) {
                    return answer(200, &resources);
                }
                if path.ends_with("/secrets") || path.ends_with("/configmaps") {
                    return self.records(path);
                }
                refusal(404, "not found")
            }
            "PATCH" => {
                let Some(live) = self.objects.get(path) else {
                    let mut object = body.clone();
                    object["metadata"]["uid"] = json!(format!("new-{}", self.versions));
                    return self.store(path, object, dry_run);
                };
                for field in ["uid", "resourceVersion"] {
                    assert!(body["metadata"][field].is_string(), "a patch binds {field}");
                    if body["metadata"][field] != live["metadata"][field] {
                        return refusal(409, "the object has been modified");
                    }
                }
                let mut object = live.clone();
                merge(&mut object, body);
                self.store(path, object, dry_run)
            }
            "PUT" => {
                let live = &self.objects[path]["metadata"];
                if body["metadata"]["resourceVersion"] != live["resourceVersion"] {
                    return refusal(409, "the object has been modified");
                }
                self.store(path, body.clone(), dry_run)
            }
            "POST" => self.create(path, body, dry_run),
            "DELETE" => {
                let Some(live) = self.objects.get(path) else {
                    return refusal(404, "not found");
                };
                let expected = &body["preconditions"]["uid"];
                assert!(expected.is_string(), "a removal binds the UID");
                if *expected != live["metadata"]["uid"] {
                    return refusal(409, "the UID differs");
                }
                if !dry_run {
                    self.objects.remove(path);
                }
                answer(
                    200,
                    &json!({ "kind": "Status", "apiVersion": "v1", "status": "Success" }),
                )
            }
            other => panic!("unexpected {other} {path}"),
        }
    }

    /// Only the records of release `web` are ever listed.
    fn records(&self, path: &str) -> Response<Body> {
        let prefix = format!("{path}/sh.helm.release.v1.web.");
        let items: Vec<_> = self
            .objects
            .iter()
            .filter(|(path, _)| path.starts_with(&prefix))
            .map(|(_, object)| object)
            .collect();
        answer(
            200,
            &json!({ "kind": "List", "apiVersion": "v1", "metadata": {}, "items": items }),
        )
    }

    fn create(&mut self, collection: &str, body: &Value, dry_run: bool) -> Response<Body> {
        let mut object = body.clone();
        let path = format!(
            "{collection}/{}",
            body["metadata"]["name"].as_str().unwrap()
        );
        if self.objects.contains_key(&path) {
            return refusal(409, "it already exists");
        }
        if let Some((_, rest)) = collection.split_once("/namespaces/") {
            let namespace = rest.split('/').next().unwrap();
            if !self
                .objects
                .contains_key(&format!("/api/v1/namespaces/{namespace}"))
            {
                return refusal(404, "the namespace was not found");
            }
            object["metadata"]["namespace"] = json!(namespace);
        }
        object["metadata"]["uid"] = json!(format!("new-{}", self.versions));
        if object["kind"] == "Job" {
            object["status"] = json!({ "conditions": [{
                "type": self.job_ends.unwrap_or("Complete"), "status": "True",
                "reason": if self.job_ends.is_some() { "BackoffLimitExceeded" } else { "" },
            }] });
        }
        if object["kind"] == "CustomResourceDefinition" {
            object["status"] =
                json!({ "conditions": [{ "type": "Established", "status": "True" }] });
        }
        self.store(&path, object, dry_run)
    }

    fn store(&mut self, path: &str, mut object: Value, dry_run: bool) -> Response<Body> {
        self.versions += 1;
        object["metadata"]["resourceVersion"] = json!(format!("{}", self.versions));
        if !dry_run {
            self.objects.insert(path.to_owned(), object.clone());
        }
        answer(200, &object)
    }
}

enum Handled {
    Answer(Response<Body>),
    After(Box<dyn FnOnce() + Send>, Response<Body>),
    Lost,
}

pub(super) fn serve(api: &Arc<Mutex<Api>>) -> Client {
    let (service, mut handle) = tower_test::mock::pair::<Request<Body>, Response<Body>>();
    let api = Arc::clone(api);
    tokio::spawn(async move {
        while let Some((request, send)) = handle.next_request().await {
            let (parts, body) = request.into_parts();
            let bytes = body.collect_bytes().await.unwrap();
            // An uninstall hook arrives as the stored YAML, which JSON is part of.
            let body = serde_yaml::from_slice(&bytes).unwrap_or(Value::Null);
            let query = parts.uri.query().unwrap_or_default();
            let handled = api
                .lock()
                .unwrap()
                .handle(&parts.method, parts.uri.path(), query, &body);
            match handled {
                Handled::Answer(response) => send.send_response(response),
                Handled::After(act, response) => {
                    act();
                    send.send_response(response);
                }
                Handled::Lost => {
                    send.send_error(std::io::Error::from(std::io::ErrorKind::ConnectionReset));
                }
            }
        }
    });
    Client::new(service, "default")
}
