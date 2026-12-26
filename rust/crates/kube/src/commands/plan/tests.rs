//! Plans against a small fake API server that stores objects and records every live write.

mod cordon;
mod kinds;
mod managers;
mod sealed;

use super::*;
use crate::commands::{FixedClusterAccess, builtin_kinds::builtin_kind};
use crate::models::{
    AppError, AppErrorKind, NodeDrainOptions, PlanConfirmation, PlanItemOutcomeState as Outcome,
    PlanPreview, PlanRun, PlanRunRequest, PlanRunState, YamlEncoding,
};
use crate::runtime::State;
use futures_util::FutureExt;
use http::{Method, Request, Response};
use kube::{Client, api::ApiResource, client::Body};
use managers::{Caller, merge};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

enum Reply {
    Status(u16, &'static str),
    /// The write is stored, but its answer never arrives.
    StoredThenLost,
}

#[derive(Default)]
struct Api {
    objects: BTreeMap<String, Value>,
    /// Live writes as `METHOD path`, in the order they arrived.
    writes: Vec<String>,
    /// `verb resource` pairs that the access review denies.
    denied: Vec<&'static str>,
    /// Used once each, for the first request whose `METHOD path` (with ` dry-run`) is equal.
    replies: Vec<(String, Reply)>,
    /// An admission webhook merges this into every object.
    webhook: Option<Value>,
    live_webhook: Option<Value>,
    /// Evicted Pods stay in place with a deletion timestamp.
    pods_linger: bool,
    /// Who sends the current request.
    caller: Caller,
    /// Every patch as dry run, sender and body.
    patches: Vec<(bool, Caller, Value)>,
    versions: u64,
}

struct Lab {
    access: Arc<FixedClusterAccess>,
    api: Arc<Mutex<Api>>,
    reviews: PlanReviewStore,
    runs: PlanRunRegistry,
}

fn answer(code: u16, value: &Value) -> Response<Body> {
    Response::builder()
        .status(code)
        .header("content-type", "application/json")
        .body(Body::from(serde_json::to_vec(value).unwrap()))
        .unwrap()
}

fn refusal(code: u16, message: &str) -> Response<Body> {
    answer(
        code,
        &json!({"kind": "Status", "apiVersion": "v1", "status": "Failure",
            "code": code, "message": message,
            "reason": if code == 404 { "NotFound" } else { "Refused" }}),
    )
}

fn success() -> Response<Body> {
    answer(
        200,
        &json!({"kind": "Status", "apiVersion": "v1", "status": "Success"}),
    )
}

impl Api {
    /// `None` drops the connection.
    fn handle(
        &mut self,
        method: &Method,
        path: &str,
        dry_run: bool,
        body: &Value,
    ) -> Option<Response<Body>> {
        if path.ends_with("/selfsubjectaccessreviews") {
            let asked = &body["spec"]["resourceAttributes"];
            let asked = format!(
                "{} {}",
                asked["verb"].as_str().unwrap(),
                asked["resource"].as_str().unwrap()
            );
            let mut review = body.clone();
            review["status"] = json!({"allowed": !self.denied.contains(&asked.as_str())});
            return Some(answer(201, &review));
        }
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
            Some(Reply::Status(code, message)) => Some(refusal(code, message)),
            Some(Reply::StoredThenLost) => {
                self.answer(method, path, dry_run, body);
                None
            }
            None => Some(self.answer(method, path, dry_run, body)),
        }
    }

    fn answer(
        &mut self,
        method: &Method,
        path: &str,
        dry_run: bool,
        body: &Value,
    ) -> Response<Body> {
        if let Some(pod) = path.strip_suffix("/eviction") {
            return self.remove(pod, &body["deleteOptions"], dry_run, self.pods_linger);
        }
        match method.as_str() {
            "GET" => self
                .objects
                .get(path)
                .map_or_else(|| refusal(404, "not found"), |object| answer(200, object)),
            "PATCH" => {
                let Some(live) = self.objects.get(path) else {
                    return refusal(404, "not found");
                };
                for field in ["uid", "resourceVersion"] {
                    assert!(body["metadata"][field].is_string(), "a patch binds {field}");
                    if body["metadata"][field] != live["metadata"][field] {
                        return refusal(409, "conflict");
                    }
                }
                let sent = (dry_run, self.caller.clone(), body.clone());
                self.patches.push(sent);
                match self.caller.save(live, body) {
                    Ok(object) => self.store(path, object, dry_run),
                    Err(message) => managers::conflict(&message),
                }
            }
            "POST" => {
                let path = format!("{path}/{}", body["metadata"]["name"].as_str().unwrap());
                if self.objects.contains_key(&path) {
                    return refusal(409, "already exists");
                }
                if let Some(namespace) = body["metadata"]["namespace"].as_str()
                    && !self
                        .objects
                        .contains_key(&format!("/api/v1/namespaces/{namespace}"))
                {
                    return refusal(404, "namespace not found");
                }
                let mut object = self.caller.save(&Value::Null, body).unwrap();
                object["metadata"]["uid"] = json!(format!("new-{}", self.versions));
                self.store(&path, object, dry_run)
            }
            "DELETE" => self.remove(path, body, body["dryRun"].is_array(), false),
            other => panic!("unexpected {other} {path}"),
        }
    }

    fn store(&mut self, path: &str, mut object: Value, dry_run: bool) -> Response<Body> {
        if let Some(webhook) = &self.webhook {
            merge(&mut object, webhook);
        }
        self.versions += 1;
        object["metadata"]["resourceVersion"] = json!(format!("v{}", self.versions));
        if !dry_run {
            if let Some(webhook) = &self.live_webhook {
                merge(&mut object, webhook);
            }
            self.objects.insert(path.to_owned(), object.clone());
        }
        answer(200, &object)
    }

    fn remove(
        &mut self,
        path: &str,
        options: &Value,
        dry_run: bool,
        linger: bool,
    ) -> Response<Body> {
        let Some(live) = self.objects.get_mut(path) else {
            return refusal(404, "not found");
        };
        let expected = &options["preconditions"];
        assert!(expected["uid"].is_string(), "a removal binds the UID");
        if expected["uid"] != live["metadata"]["uid"]
            || (expected["resourceVersion"].is_string()
                && expected["resourceVersion"] != live["metadata"]["resourceVersion"])
        {
            return refusal(409, "conflict");
        }
        if !dry_run && linger {
            live["metadata"]["deletionTimestamp"] = json!("2026-12-24T12:00:00Z");
        } else if !dry_run {
            self.objects.remove(path);
        }
        success()
    }
}

impl Lab {
    fn new(objects: &[Value]) -> Self {
        let (service, mut handle) = tower_test::mock::pair::<Request<Body>, Response<Body>>();
        let api = Arc::new(Mutex::new(Api::default()));
        for object in objects {
            let path = path_of(object);
            api.lock().unwrap().objects.insert(path, object.clone());
        }
        let server = Arc::clone(&api);
        tokio::spawn(async move {
            while let Some((request, send)) = handle.next_request().await {
                let (parts, body) = request.into_parts();
                let bytes = body.collect_bytes().await.unwrap();
                let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                let dry_run = parts.uri.query().unwrap_or_default().contains("dryRun=All")
                    || body["dryRun"].is_array();
                let reply = {
                    let mut api = server.lock().unwrap();
                    api.caller = Caller::of(&parts);
                    api.handle(&parts.method, parts.uri.path(), dry_run, &body)
                };
                match reply {
                    Some(response) => send.send_response(response),
                    None => {
                        send.send_error(std::io::Error::from(std::io::ErrorKind::ConnectionReset));
                    }
                }
            }
        });
        Self {
            access: FixedClusterAccess::new(Client::new(service, "default")),
            api,
            reviews: PlanReviewStore::default(),
            runs: PlanRunRegistry::default(),
        }
    }

    fn api(&self) -> MutexGuard<'_, Api> {
        self.api.lock().unwrap()
    }

    fn reply(&self, key: &str, reply: Reply) {
        self.api().replies.push((key.to_owned(), reply));
    }

    async fn begin(&self, kind: PlanKind, on_failure: PlanFailurePolicy) -> PlanReviewer {
        self.access
            .scope()
            .run(PlanReviewer::begin(
                &self.reviews,
                "kind-dev",
                None,
                kind,
                on_failure,
                YamlEncoding::Yaml,
            ))
            .await
            .unwrap()
    }

    fn complete(&self, reviewer: PlanReviewer) -> PlanPreview {
        reviewer.complete(&self.reviews, b"input").unwrap()
    }

    async fn start(&self, preview: &PlanPreview) -> Result<PlanRun, AppError> {
        assert_eq!(preview.blocked_reason, None);
        let confirmation = PlanConfirmation {
            review_id: preview.review_id.clone().unwrap(),
        };
        self.access
            .scope()
            .run(start_plan(
                confirmation,
                State::new(&self.reviews),
                State::new(&self.runs),
            ))
            .await
    }

    /// The run as a client reads it, once it has ended.
    async fn finished(&self, run: &PlanRun) -> PlanRun {
        for _ in 0..10_000 {
            let request = PlanRunRequest {
                run_id: run.run_id.clone(),
            };
            let run = get_plan_run(request, State::new(&self.runs)).unwrap();
            if run.finished_at.is_some() {
                return run;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        panic!("the run did not end");
    }

    async fn run(&self, preview: &PlanPreview) -> PlanRun {
        let started = Box::pin(self.start(preview)).await.unwrap();
        self.finished(&started).await
    }

    fn live(&self, object: &Value) -> DynamicObject {
        serde_json::from_value(self.api().objects[&path_of(object)].clone()).unwrap()
    }

    /// Reviews the same label on every object.
    async fn label(
        &self,
        objects: &[&Value],
        kind: PlanKind,
        policy: PlanFailurePolicy,
    ) -> PlanPreview {
        let mut reviewer = Box::pin(self.begin(kind, policy)).await;
        for object in objects {
            let live = self.live(object);
            let patch = json!({"metadata": {"labels": {"team": "web"}}});
            Box::pin(reviewer.patch(&resource(object), &live, patch, meta(PlanOperation::Edit)))
                .await
                .unwrap();
        }
        self.complete(reviewer)
    }
}

fn resource(object: &Value) -> ApiResource {
    builtin_kind(object["kind"].as_str().unwrap())
        .unwrap()
        .api_resource()
}

fn path_of(object: &Value) -> String {
    let plural = resource(object).plural;
    let name = object["metadata"]["name"].as_str().unwrap();
    match object["metadata"]["namespace"].as_str() {
        Some(namespace) => format!("/api/v1/namespaces/{namespace}/{plural}/{name}"),
        None => format!("/api/v1/{plural}/{name}"),
    }
}

fn object(kind: &str, namespace: Option<&str>, name: &str) -> Value {
    let mut object = json!({"apiVersion": "v1", "kind": kind, "metadata": {
        "name": name, "uid": format!("uid-{name}"), "resourceVersion": "v0"
    }});
    if let Some(namespace) = namespace {
        object["metadata"]["namespace"] = json!(namespace);
    }
    object
}

fn config(name: &str) -> Value {
    object("ConfigMap", Some("shop"), name)
}

fn pod(name: &str) -> Value {
    object("Pod", Some("shop"), name)
}

fn manifest(kind: &str, namespace: Option<&str>, name: &str) -> DynamicObject {
    let mut manifest = object(kind, namespace, name);
    let metadata = manifest["metadata"].as_object_mut().unwrap();
    metadata.remove("uid");
    metadata.remove("resourceVersion");
    serde_json::from_value(manifest).unwrap()
}

fn meta(operation: PlanOperation) -> PlanItemMeta {
    PlanItemMeta::new(operation, "Change it")
}

fn reviews_of(preview: &PlanPreview) -> Vec<PlanItemReviewState> {
    preview.items.iter().map(|item| item.review).collect()
}

fn outcomes(run: &PlanRun) -> Vec<Outcome> {
    run.items.iter().map(|item| item.state).collect()
}

fn message(run: &PlanRun, index: usize) -> &str {
    run.items[index].message.as_deref().unwrap_or_default()
}

async fn namespace_plan(lab: &Lab, policy: PlanFailurePolicy) -> PlanPreview {
    let mut reviewer = Box::pin(lab.begin(PlanKind::Manifests, policy)).await;
    for (kind, namespace, name) in [
        ("Namespace", None, "shop"),
        ("ConfigMap", Some("shop"), "a"),
    ] {
        let object = manifest(kind, namespace, name);
        let resource = builtin_kind(kind).unwrap().api_resource();
        Box::pin(reviewer.create(
            &resource,
            namespace.is_some(),
            object,
            meta(PlanOperation::Create),
        ))
        .await
        .unwrap();
    }
    lab.complete(reviewer)
}

#[tokio::test(start_paused = true)]
async fn continue_never_creates_content_in_a_namespace_created_by_someone_else() {
    let lab = Lab::new(&[]);
    let preview = namespace_plan(&lab, PlanFailurePolicy::Continue).await;
    let other = object("Namespace", None, "shop");
    lab.api().objects.insert(path_of(&other), other);
    let run = lab.run(&preview).await;
    assert_eq!(outcomes(&run), [Outcome::Failed, Outcome::NotStarted]);
    assert_eq!(lab.api().writes.len(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_namespace_and_its_content_are_created_in_one_plan_that_cannot_be_replayed() {
    let lab = Lab::new(&[]);
    let preview = namespace_plan(&lab, PlanFailurePolicy::Stop).await;
    assert_eq!(reviews_of(&preview), [PlanItemReviewState::Ready; 2]);
    assert_eq!(preview.items[0].partial_reason, None);
    assert!(preview.items[1].partial_reason.is_some());
    assert_eq!(lab.api().writes, [] as [std::string::String; 0]);

    let run = lab.run(&preview).await;
    assert_eq!(outcomes(&run), [Outcome::Applied; 2]);
    assert_eq!(run.state, PlanRunState::Completed);
    assert_eq!(Some(&run.run_id), preview.review_id.as_ref());

    let replay = Box::pin(lab.start(&preview)).await.unwrap_err();
    assert_eq!(replay.kind, AppErrorKind::ConfirmationRequired);
    assert_eq!(
        lab.api().writes,
        [
            "POST /api/v1/namespaces",
            "POST /api/v1/namespaces/shop/configmaps"
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_denied_item_blocks_a_plan_but_only_itself_in_a_bulk_action() {
    let (first, second) = (config("a"), pod("b"));
    let lab = Lab::new(&[first.clone(), second.clone()]);
    lab.api().denied.push("patch pods");
    let objects = [&first, &second];
    let states = [PlanItemReviewState::Ready, PlanItemReviewState::Denied];

    let manifests = lab
        .label(&objects, PlanKind::Manifests, PlanFailurePolicy::Stop)
        .await;
    assert_eq!(reviews_of(&manifests), states);
    assert_eq!(manifests.review_id, None);
    assert!(manifests.blocked_reason.is_some());

    let bulk = lab
        .label(&objects, PlanKind::BulkAction, PlanFailurePolicy::Stop)
        .await;
    assert_eq!(reviews_of(&bulk), states);
    let run = lab.run(&bulk).await;
    assert_eq!(outcomes(&run), [Outcome::Applied, Outcome::Excluded]);
    assert!(message(&run, 1).contains("denied patch pods"));
    assert_eq!(lab.api().writes.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn an_object_that_changed_after_the_review_is_not_written() {
    for field in ["uid", "resourceVersion"] {
        let (first, second) = (config("a"), config("b"));
        let lab = Lab::new(&[first.clone(), second.clone()]);
        let preview = lab
            .label(
                &[&first, &second],
                PlanKind::Manifests,
                PlanFailurePolicy::Stop,
            )
            .await;
        lab.api().objects.get_mut(&path_of(&first)).unwrap()["metadata"][field] = json!("other");

        let run = lab.run(&preview).await;
        assert_eq!(
            outcomes(&run),
            [Outcome::Failed, Outcome::NotStarted],
            "{field}"
        );
        assert_eq!(run.state, PlanRunState::Partial);
        assert!(lab.api().writes.is_empty(), "{field}");
    }
}

#[tokio::test(start_paused = true)]
async fn lost_permission_or_another_dry_run_result_means_no_write() {
    let object = config("a");
    let lost_permission: fn(&mut Api) = |api| api.denied.push("patch configmaps");
    let new_webhook: fn(&mut Api) = |api| api.webhook = Some(json!({"data": {"added": "yes"}}));
    for change in [lost_permission, new_webhook] {
        let lab = Lab::new(std::slice::from_ref(&object));
        let preview = lab
            .label(&[&object], PlanKind::Manifests, PlanFailurePolicy::Stop)
            .await;
        change(&mut lab.api());
        let run = lab.run(&preview).await;
        assert_eq!(outcomes(&run), [Outcome::Failed]);
        assert_eq!(lab.api().writes, [] as [std::string::String; 0]);
    }
}

#[tokio::test(start_paused = true)]
async fn a_lost_answer_is_unconfirmed_and_stops_even_a_plan_that_continues() {
    let (first, second) = (config("a"), config("b"));
    let lab = Lab::new(&[first.clone(), second.clone()]);
    let preview = lab
        .label(
            &[&first, &second],
            PlanKind::BulkAction,
            PlanFailurePolicy::Continue,
        )
        .await;
    lab.reply(&format!("PATCH {}", path_of(&first)), Reply::StoredThenLost);

    let run = lab.run(&preview).await;
    assert_eq!(outcomes(&run), [Outcome::Unconfirmed, Outcome::NotStarted]);
    assert_eq!(run.state, PlanRunState::Partial);
    assert_eq!(lab.api().writes.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_clear_failure_lets_later_items_run_only_with_continue() {
    for (policy, last) in [
        (PlanFailurePolicy::Stop, Outcome::NotStarted),
        (PlanFailurePolicy::Continue, Outcome::Applied),
    ] {
        let (first, second) = (config("a"), config("b"));
        let lab = Lab::new(&[first.clone(), second.clone()]);
        let preview = lab
            .label(&[&first, &second], PlanKind::BulkAction, policy)
            .await;
        lab.reply(
            &format!("PATCH {}", path_of(&first)),
            Reply::Status(422, "invalid"),
        );
        let run = lab.run(&preview).await;
        assert_eq!(outcomes(&run), [Outcome::Failed, last]);
    }
}

#[tokio::test(start_paused = true)]
async fn secrets_and_repeated_objects_are_blocked() {
    let (secret, object) = (object("Secret", Some("shop"), "token"), config("a"));
    let lab = Lab::new(&[secret.clone(), object.clone()]);
    let preview = lab
        .label(
            &[&secret, &object, &object],
            PlanKind::Manifests,
            PlanFailurePolicy::Stop,
        )
        .await;
    assert_eq!(
        reviews_of(&preview),
        [
            PlanItemReviewState::Blocked,
            PlanItemReviewState::Ready,
            PlanItemReviewState::Blocked
        ]
    );
    assert_eq!(preview.items[0].before_yaml, None);
    assert_eq!(preview.review_id, None);
}

#[tokio::test(start_paused = true)]
async fn the_last_applied_copy_is_redacted_and_an_equal_object_is_not_sent() {
    let mut object = config("a");
    object["metadata"]["labels"] = json!({"team": "web"});
    object["metadata"]["annotations"] =
        json!({"kubectl.kubernetes.io/last-applied-configuration": "hunter2"});
    let lab = Lab::new(std::slice::from_ref(&object));
    let preview = lab
        .label(&[&object], PlanKind::Manifests, PlanFailurePolicy::Stop)
        .await;
    assert_eq!(reviews_of(&preview), [PlanItemReviewState::Unchanged]);
    assert_eq!(preview.review_id, None);
    assert!(preview.items[0].before_yaml.is_some());
    assert!(!serde_json::to_string(&preview).unwrap().contains("hunter2"));
}

#[tokio::test(start_paused = true)]
async fn a_failed_guard_or_a_changed_connection_starts_no_run() {
    let object = config("a");
    for guarded in [true, false] {
        let lab = Lab::new(std::slice::from_ref(&object));
        let mut reviewer = Box::pin(lab.begin(PlanKind::Manifests, PlanFailurePolicy::Stop)).await;
        let live = lab.live(&object);
        Box::pin(reviewer.delete(&resource(&object), &live, None, meta(PlanOperation::Delete)))
            .await
            .unwrap();
        if guarded {
            reviewer.guard(Box::new(|_| {
                async {
                    Err(AppError::new(
                        "The targets changed.",
                        AppErrorKind::Validation,
                    ))
                }
                .boxed()
            }));
        }
        let preview = lab.complete(reviewer);
        if !guarded {
            lab.access.set_connection_tag("another-cluster");
        }
        let error = Box::pin(lab.start(&preview)).await.unwrap_err();
        assert_eq!(error.kind, AppErrorKind::Validation);
        assert!(error.message.starts_with("Nothing was written. "));
        assert_eq!(
            list_plan_runs(State::new(&lab.runs)).unwrap(),
            [] as [kubecove_models::PlanRun; 0]
        );
        assert_eq!(lab.api().writes, [] as [std::string::String; 0]);
    }
}

async fn drain(
    lab: &Lab,
    node: Option<&Value>,
    pods: &[&Value],
    policy: PlanFailurePolicy,
) -> PlanPreview {
    let mut reviewer = Box::pin(lab.begin(PlanKind::NodeDrain, policy)).await;
    if let Some(node) = node {
        let patch = json!({"spec": {"unschedulable": true}});
        let live = lab.live(node);
        Box::pin(reviewer.patch(&resource(node), &live, patch, meta(PlanOperation::Cordon)))
            .await
            .unwrap();
    }
    let options = NodeDrainOptions {
        pod_timeout_seconds: Some(60),
        ..NodeDrainOptions::default()
    };
    for pod in pods {
        let live = lab.live(pod);
        Box::pin(reviewer.evict(&live, &options, meta(PlanOperation::Evict)))
            .await
            .unwrap();
    }
    lab.complete(reviewer)
}

fn eviction(pod: &Value) -> String {
    format!("POST {}/eviction", path_of(pod))
}

#[tokio::test(start_paused = true)]
async fn a_refused_eviction_is_tried_again_and_an_accepted_one_never() {
    let (first, second) = (pod("a"), pod("b"));
    let lab = Lab::new(&[first.clone(), second.clone()]);
    let preview = drain(&lab, None, &[&first, &second], PlanFailurePolicy::Stop).await;
    // Refused once in the dry run and once as a live request.
    lab.reply(
        &format!("{} dry-run", eviction(&first)),
        Reply::Status(429, "budget"),
    );
    lab.reply(&eviction(&first), Reply::Status(429, "budget"));

    let run = lab.run(&preview).await;
    assert_eq!(outcomes(&run), [Outcome::Applied; 2]);
    assert_eq!(
        lab.api().writes,
        [eviction(&first), eviction(&first), eviction(&second)]
    );
}

#[tokio::test(start_paused = true)]
async fn a_budget_that_never_allows_the_eviction_fails_the_item_at_the_pod_timeout() {
    let only = pod("a");
    let lab = Lab::new(std::slice::from_ref(&only));
    let preview = drain(&lab, None, &[&only], PlanFailurePolicy::Stop).await;
    for _ in 0..100 {
        lab.reply(
            &format!("{} dry-run", eviction(&only)),
            Reply::Status(429, "budget"),
        );
    }
    let run = lab.run(&preview).await;
    assert_eq!(outcomes(&run), [Outcome::Failed]);
    assert!(message(&run, 0).contains("60 seconds"));
    assert_eq!(lab.api().writes, [] as [std::string::String; 0]);
}

#[tokio::test(start_paused = true)]
async fn a_pod_that_stays_after_its_eviction_is_unconfirmed_and_evicted_once() {
    let (first, second) = (pod("a"), pod("b"));
    let lab = Lab::new(&[first.clone(), second.clone()]);
    lab.api().pods_linger = true;
    let preview = drain(&lab, None, &[&first, &second], PlanFailurePolicy::Continue).await;
    let run = lab.run(&preview).await;
    assert_eq!(outcomes(&run), [Outcome::Unconfirmed, Outcome::NotStarted]);
    assert_eq!(lab.api().writes, [eviction(&first)]);
}

#[tokio::test(start_paused = true)]
async fn a_replacement_pod_with_the_same_name_is_left_alone() {
    let only = pod("a");
    let lab = Lab::new(std::slice::from_ref(&only));
    let preview = drain(&lab, None, &[&only], PlanFailurePolicy::Stop).await;
    lab.api().objects.get_mut(&path_of(&only)).unwrap()["metadata"]["uid"] = json!("replacement");
    let run = lab.run(&preview).await;
    assert_eq!(outcomes(&run), [Outcome::Unchanged]);
    assert_eq!(lab.api().writes, [] as [std::string::String; 0]);
}

#[tokio::test(start_paused = true)]
async fn no_pod_is_evicted_after_a_failed_cordon() {
    let (node, only) = (object("Node", None, "n1"), pod("a"));
    let lab = Lab::new(&[node.clone(), only.clone()]);
    let preview = drain(&lab, Some(&node), &[&only], PlanFailurePolicy::Continue).await;
    lab.api().denied.push("patch nodes");
    let run = lab.run(&preview).await;
    assert_eq!(outcomes(&run), [Outcome::Failed, Outcome::NotStarted]);
    assert_eq!(lab.api().writes, [] as [std::string::String; 0]);
}

#[tokio::test(start_paused = true)]
async fn a_stop_waits_for_the_eviction_in_flight_and_the_end_of_a_session_does_not() {
    for close in [false, true] {
        let (first, second) = (pod("a"), pod("b"));
        let lab = Lab::new(&[first.clone(), second.clone()]);
        lab.api().pods_linger = true;
        let preview = drain(&lab, None, &[&first, &second], PlanFailurePolicy::Stop).await;
        let started = Box::pin(lab.start(&preview)).await.unwrap();
        while lab.api().writes.is_empty() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let last = if close {
            lab.runs.close();
            Outcome::Unconfirmed
        } else {
            let request = PlanRunRequest {
                run_id: started.run_id.clone(),
            };
            let stopping = stop_plan_run(request, State::new(&lab.runs)).unwrap();
            assert_eq!(stopping.state, PlanRunState::Stopping);
            lab.api().objects.remove(&path_of(&first));
            Outcome::Applied
        };
        let run = lab.finished(&started).await;
        assert_eq!(outcomes(&run), [last, Outcome::NotStarted]);
        assert_eq!(
            run.state,
            if close {
                PlanRunState::Partial
            } else {
                PlanRunState::Stopped
            }
        );
        assert_eq!(lab.api().writes, [eviction(&first)]);
    }
}

#[tokio::test(start_paused = true)]
async fn an_ended_session_starts_nothing_and_kept_runs_are_bounded() {
    let object = config("a");
    let lab = Lab::new(std::slice::from_ref(&object));
    for turn in 0..20 {
        lab.api().objects.insert(path_of(&object), object.clone());
        let preview = lab
            .label(&[&object], PlanKind::Manifests, PlanFailurePolicy::Stop)
            .await;
        assert_eq!(
            outcomes(&lab.run(&preview).await),
            [Outcome::Applied],
            "{turn}"
        );
    }
    assert_eq!(list_plan_runs(State::new(&lab.runs)).unwrap().len(), 16);

    lab.api().objects.insert(path_of(&object), object.clone());
    let preview = lab
        .label(&[&object], PlanKind::Manifests, PlanFailurePolicy::Stop)
        .await;
    lab.runs.close();
    assert!(Box::pin(lab.start(&preview)).await.is_err());
    assert_eq!(lab.api().writes.len(), 20);
}
