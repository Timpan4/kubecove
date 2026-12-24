//! Failure modes covered: a selected tag that never reaches the branch shown as delivered, a
//! commit called fetched on timing alone, a gap read as "not happened", and an address, token or
//! webhook path in the trace.
use super::*;
use crate::models::{
    FluxImagePath, FluxImageStepKind as Kind, FluxImageStepState as State_, FluxTraceObject,
};
use kubecove_kube::commands::discovery_fixture::{FixtureKind, client_with_lists};
use serde_json::{Value, json};
use std::collections::BTreeMap;

mod notification;
mod selection;

const NEW: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const OLD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const IMAGE: &str = "registry.example.com:5000/shop/web";
const SELECTED: &str = "2026-12-01T10:00:00Z";
const LATER: &str = "2026-12-01T10:05:00Z";
const EARLIER: &str = "2026-12-01T09:00:00Z";

const fn kind(
    group: &'static str,
    version: &'static str,
    kind: &'static str,
    plural: &'static str,
) -> FixtureKind {
    FixtureKind {
        group,
        version,
        kind,
        plural,
        namespaced: true,
    }
}

const REPOSITORY: FixtureKind = kind(IMAGE_GROUP, "v1", "ImageRepository", "imagerepositories");
const POLICY: FixtureKind = kind(IMAGE_GROUP, "v1", "ImagePolicy", "imagepolicies");
const AUTOMATION: FixtureKind = kind(
    IMAGE_GROUP,
    "v1",
    "ImageUpdateAutomation",
    "imageupdateautomations",
);
const GIT: FixtureKind = kind(
    "source.toolkit.fluxcd.io",
    "v1",
    "GitRepository",
    "gitrepositories",
);
const KUSTOMIZATION: FixtureKind = kind(
    "kustomize.toolkit.fluxcd.io",
    "v1",
    "Kustomization",
    "kustomizations",
);
const RECEIVER: FixtureKind = kind(NOTIFICATION_GROUP, "v1", "Receiver", "receivers");
const ALERT: FixtureKind = kind(NOTIFICATION_GROUP, "v1beta3", "Alert", "alerts");
const PROVIDER: FixtureKind = kind(NOTIFICATION_GROUP, "v1beta3", "Provider", "providers");

struct Cluster {
    kinds: Vec<FixtureKind>,
    objects: Vec<(String, Value)>,
    responses: BTreeMap<String, Value>,
}

impl Cluster {
    fn new() -> Self {
        Self {
            kinds: vec![
                REPOSITORY,
                POLICY,
                AUTOMATION,
                GIT,
                KUSTOMIZATION,
                RECEIVER,
                ALERT,
                PROVIDER,
            ],
            objects: Vec::new(),
            responses: BTreeMap::new(),
        }
    }

    fn collection(&self, name: &str, namespace: &str) -> String {
        let kind = self
            .kinds
            .iter()
            .find(|known| known.kind == name)
            .expect("fixture kind");
        format!(
            "/apis/{}/{}/namespaces/{namespace}/{}",
            kind.group, kind.version, kind.plural
        )
    }

    fn with(mut self, kind: &str, id: &str, spec: Value, status: Value) -> Self {
        let (namespace, name) = id.split_once('/').expect("namespace/name");
        let collection = self.collection(kind, namespace);
        self.objects.push((
            collection,
            json!({
                "metadata": { "name": name, "namespace": namespace, "uid": format!("uid-{name}"), "generation": 1, "labels": { "app": name } },
                "spec": spec,
                "status": status,
            }),
        ));
        self
    }

    fn denied(mut self, path: &str) -> Self {
        self.responses.insert(
            path.to_string(),
            json!({ "kind": "Status", "apiVersion": "v1", "status": "Failure", "reason": "Forbidden", "message": "denied", "code": 403 }),
        );
        self
    }

    fn pods(mut self, pods: Vec<Value>) -> Self {
        self.responses.insert("/api/v1/pods".into(), list(pods));
        self
    }

    async fn trace(self, kind: &str, id: &str) -> FluxAutomationTrace {
        let (namespace, name) = id.split_once('/').expect("namespace/name");
        let mut responses = BTreeMap::new();
        for kind in &self.kinds {
            for namespace in ["apps", "other"] {
                responses.insert(self.collection(kind.kind, namespace), list(Vec::new()));
            }
        }
        let mut lists: BTreeMap<String, Vec<Value>> = BTreeMap::new();
        for (collection, object) in &self.objects {
            let name = object["metadata"]["name"].as_str().expect("name");
            responses.insert(format!("{collection}/{name}"), object.clone());
            lists
                .entry(collection.clone())
                .or_default()
                .push(object.clone());
        }
        responses.extend(lists.into_iter().map(|(path, items)| (path, list(items))));
        responses
            .entry("/api/v1/pods".into())
            .or_insert_with(|| list(Vec::new()));
        responses.extend(self.responses);
        let client = client_with_lists(&self.kinds, responses);
        let target = FluxAutomationTarget {
            api_version: format!("{}/v1", group_of(kind).expect("Flux kind")),
            kind: kind.into(),
            namespace: namespace.into(),
            name: name.into(),
            uid: Some(format!("uid-{name}")),
        };
        validate("lab", &target).expect("supported target");
        super::trace(&client, "lab", &target).await.expect("trace")
    }
}

fn list(items: Vec<Value>) -> Value {
    json!({ "apiVersion": "v1", "kind": "List", "metadata": {}, "items": items })
}

fn ready(status: &str, reason: &str, message: &str, at: &str) -> Value {
    json!([{ "type": "Ready", "status": status, "reason": reason, "message": message, "lastTransitionTime": at, "observedGeneration": 1 }])
}

fn image(tag: &str) -> Value {
    json!({ "name": IMAGE, "tag": tag })
}

/// A policy that selected 1.1.0, with an automation in the given state.
fn selected(automation: Value) -> Cluster {
    Cluster::new()
        .with(
            "ImageRepository",
            "apps/web",
            json!({ "image": IMAGE }),
            json!({ "lastScanResult": { "scanTime": SELECTED, "tagCount": 12 }, "conditions": ready("True", "Succeeded", "scanned", SELECTED) }),
        )
        .with(
            "ImagePolicy",
            "apps/web",
            json!({ "imageRepositoryRef": { "name": "web" }, "policy": { "semver": { "range": ">=1.0.0" } } }),
            json!({
                "observedGeneration": 1,
                "latestRef": image("1.1.0"),
                "observedPreviousRef": image("1.0.0"),
                "conditions": ready("True", "Succeeded", &format!("Latest image tag for {IMAGE} resolved to 1.1.0 (previously {IMAGE}:1.0.0)"), SELECTED),
            }),
        )
        .with(
            "ImageUpdateAutomation",
            "apps/updates",
            json!({ "sourceRef": { "kind": "GitRepository", "name": "fleet" }, "git": { "push": { "branch": "main" } } }),
            automation,
        )
}

fn pushed(tag: &str, at: &str) -> Value {
    json!({
        "lastAutomationRunTime": LATER,
        "lastPushCommit": NEW,
        "lastPushTime": at,
        "observedPolicies": { "web": image(tag) },
        "conditions": ready("True", "Succeeded", "repository up-to-date", LATER),
    })
}

fn source(cluster: Cluster, commit: &str, at: &str) -> Cluster {
    cluster.with(
        "GitRepository",
        "apps/fleet",
        json!({ "url": "https://token@git.example.com/fleet", "ref": { "branch": "main" } }),
        json!({ "artifact": { "revision": format!("main@sha1:{commit}"), "lastUpdateTime": at }, "conditions": ready("True", "Succeeded", "stored", at) }),
    )
}

fn pod(name: &str, image: &str) -> Value {
    json!({
        "metadata": { "name": name, "namespace": "shop", "uid": format!("uid-{name}") },
        "spec": { "containers": [{ "name": "web", "image": image }] },
        "status": {
            "phase": "Running",
            "containerStatuses": [{
                "name": "web", "ready": true, "restartCount": 0, "image": image,
                "imageID": format!("{IMAGE}@sha256:live"),
                "state": { "running": {} },
            }],
        },
    })
}

fn states(path: &FluxImagePath) -> [State_; 4] {
    assert_eq!(
        path.steps.iter().map(|step| step.kind).collect::<Vec<_>>(),
        [Kind::Selection, Kind::Commit, Kind::Fetch, Kind::Deployment]
    );
    [0, 1, 2, 3].map(|index| path.steps[index].state)
}

fn only(trace: &FluxAutomationTrace) -> &FluxImagePath {
    assert_eq!(trace.image_paths.len(), 1, "{trace:#?}");
    &trace.image_paths[0]
}

fn value<'a>(object: &'a FluxTraceObject, label: &str) -> &'a str {
    &object
        .facts
        .iter()
        .find(|fact| fact.label == label)
        .unwrap_or_else(|| panic!("no {label} in {object:#?}"))
        .value
}

#[tokio::test]
async fn a_selected_tag_that_never_reaches_the_branch_stops_at_commit() {
    let failed = json!({
        "observedPolicies": { "web": image("1.0.0") },
        "lastPushCommit": OLD,
        "lastPushTime": EARLIER,
        "conditions": ready("False", "GitOperationFailed", "failed to push to https://bot:secret@git.example.com/fleet?token=secret: denied", LATER),
    });
    let cluster =
        source(selected(failed), OLD, EARLIER).pods(vec![pod("web-1", &format!("{IMAGE}:1.0.0"))]);
    let trace = cluster.trace("ImagePolicy", "apps/web").await;
    let path = only(&trace);
    assert_eq!(
        states(path),
        [
            State_::Done,
            State_::NotDone,
            State_::NotDone,
            State_::NotDone
        ]
    );
    assert_eq!(path.first_missing, Some(Kind::Commit));
    assert!(
        path.steps[1].message.contains("It last processed 1.0.0."),
        "{path:#?}"
    );
    assert!(
        path.steps[1].message.contains("GitOperationFailed"),
        "{path:#?}"
    );
    assert!(
        !serde_json::to_string(&trace)
            .expect("json")
            .contains("secret"),
        "{trace:#?}"
    );
}

#[tokio::test]
async fn a_processed_tag_without_a_push_names_both_possible_reasons() {
    let trace = selected(json!({ "observedPolicies": { "web": image("1.1.0") } }))
        .trace("ImagePolicy", "apps/web")
        .await;
    let path = only(&trace);
    assert_eq!(path.first_missing, Some(Kind::Commit));
    assert!(
        path.steps[1].message.contains("no update marker"),
        "{path:#?}"
    );
}

#[tokio::test]
async fn every_step_is_done_only_with_a_named_commit_and_running_pods() {
    let trace = source(selected(pushed("1.1.0", LATER)), NEW, LATER)
        .pods(vec![
            pod("web-1", &format!("{IMAGE}:1.1.0")),
            pod("db", "postgres:16"),
        ])
        .trace("ImageRepository", "apps/web")
        .await;
    let path = only(&trace);
    assert_eq!(states(path), [State_::Done; 4], "{path:#?}");
    assert_eq!(path.first_missing, None);
    assert_eq!(path.objects.len(), 4);
    assert_eq!(value(&path.objects[1], "Previous tag"), "1.0.0");
    assert_eq!(path.pods.len(), 1);
    assert_eq!(
        path.pods[0].containers[0].image_id.as_deref(),
        Some("registry.example.com:5000/shop/web@sha256:live")
    );
}

// Flux records whole seconds. A push for another tag can share the second of this selection.
#[tokio::test]
async fn a_push_in_the_second_of_the_selection_is_not_called_later() {
    let trace = source(selected(pushed("1.1.0", SELECTED)), NEW, LATER)
        .trace("ImagePolicy", "apps/web")
        .await;
    let step = &only(&trace).steps[1];
    assert_eq!(step.state, State_::Unknown);
    assert!(
        step.message.contains("is not known to be newer"),
        "{step:#?}"
    );
}

// The spec names the new tag while the old container still runs.
#[tokio::test]
async fn a_pod_updated_in_place_is_not_done_before_its_container_restarts() {
    let new = format!("{IMAGE}:1.1.0");
    let state = async |reported: &str| {
        let mut updating = pod("web-1", &new);
        updating["status"]["containerStatuses"][0]["image"] = json!(reported);
        let trace = source(selected(pushed("1.1.0", LATER)), NEW, LATER)
            .pods(vec![updating])
            .trace("ImagePolicy", "apps/web")
            .await;
        states(only(&trace))[3]
    };
    assert_eq!(state(&new).await, State_::Done);
    assert_eq!(state(&format!("{IMAGE}:1.0.0")).await, State_::Unknown);
    // A runtime can report only an image ID.
    assert_eq!(state("sha256:0a1b").await, State_::Unknown);
}

#[tokio::test]
async fn a_pinned_image_is_matched_by_the_digest_the_runtime_reports() {
    let mut pinned = pod("web-1", &format!("{IMAGE}:1.1.0@sha256:live"));
    pinned["status"]["containerStatuses"][0]["image"] = json!(format!("{IMAGE}@sha256:live"));
    let trace = selected(pushed("1.1.0", LATER))
        .pods(vec![pinned])
        .trace("ImagePolicy", "apps/web")
        .await;
    assert_eq!(states(only(&trace))[3], State_::Done);
}

#[tokio::test]
async fn an_init_container_is_evidenced_by_its_own_status_field() {
    let mut init = pod("web-1", &format!("{IMAGE}:1.1.0"));
    init["spec"]["initContainers"] = init["spec"]["containers"].take();
    init["spec"]["containers"] = json!([]);
    let mut statuses = init["status"]["containerStatuses"].take();
    statuses[0]["state"] = json!({ "terminated": { "exitCode": 0 } });
    init["status"]["initContainerStatuses"] = statuses;
    let trace = selected(pushed("1.1.0", LATER))
        .pods(vec![init])
        .trace("ImagePolicy", "apps/web")
        .await;
    let step = &only(&trace).steps[3];
    assert_eq!(step.state, State_::Done);
    let fields: Vec<_> = step.evidence.iter().map(|item| &item.field).collect();
    assert_eq!(fields, ["status.initContainerStatuses"]);
}

// `v1beta2` status from before `observedPolicies` names the push only.
#[tokio::test]
async fn a_missing_policy_report_does_not_hide_a_fetched_push() {
    let mut old = pushed("1.1.0", LATER);
    old.as_object_mut()
        .expect("status")
        .remove("observedPolicies");
    let trace = source(selected(old), NEW, LATER)
        .trace("ImagePolicy", "apps/web")
        .await;
    let path = only(&trace);
    assert_eq!(states(path)[1..3], [State_::Unknown, State_::Done]);
    assert_eq!(path.first_missing, None);
}

#[tokio::test]
async fn a_merge_is_required_only_when_the_artifact_predates_the_push() {
    let message = async |push: Value, fetched_at: &str| {
        let mut cluster = source(selected(pushed("1.1.0", LATER)), OLD, fetched_at);
        cluster.objects[2].1["spec"]["git"]["push"] = push;
        let trace = cluster.trace("ImagePolicy", "apps/web").await;
        only(&trace).steps[2].message.clone()
    };
    assert!(
        message(json!({ "branch": "updates" }), SELECTED)
            .await
            .contains("only after a merge")
    );
    // This artifact can be the merge commit.
    let merged = message(json!({ "branch": "updates" }), "2026-12-01T11:00:00Z").await;
    assert!(!merged.contains("merge"), "{merged}");
    assert!(merged.contains("does not report whether"), "{merged}");
    let both = json!({ "branch": "updates", "refspec": "HEAD:refs/heads/main" });
    assert!(!message(both, SELECTED).await.contains("only after a merge"));
}

#[tokio::test]
async fn text_images_of_older_policies_give_both_tags() {
    let mut cluster = selected(pushed("1.1.0", LATER));
    cluster.objects[1].1["status"] = json!({
        "latestImage": format!("{IMAGE}:1.1.0"),
        "observedPreviousImage": format!("{IMAGE}:1.0.0"),
    });
    let trace = cluster.trace("ImagePolicy", "apps/web").await;
    let policy = &only(&trace).objects[1];
    assert_eq!(value(policy, "Selected tag"), "1.1.0");
    assert_eq!(value(policy, "Previous tag"), "1.0.0");
    let previous = policy
        .facts
        .iter()
        .find(|fact| fact.label == "Previous tag")
        .expect("previous tag");
    assert_eq!(previous.evidence.field, "status.observedPreviousImage");
}

/// Answers the first Pod page with one finished and one running Pod, then an expired token.
fn expiring_pods(denied_everywhere: bool) -> Client {
    let (service, mut handle) = tower_test::mock::pair::<
        http::Request<kube::client::Body>,
        http::Response<kube::client::Body>,
    >();
    tokio::spawn(async move {
        while let Some((request, respond)) = handle.next_request().await {
            let uri = request.uri();
            let failure = |code: u16, reason: &str| {
                let body = json!({ "kind": "Status", "apiVersion": "v1", "status": "Failure", "reason": reason, "message": reason, "code": code });
                (code, body)
            };
            let (code, body) = if denied_everywhere && uri.path() == "/api/v1/pods" {
                failure(403, "Forbidden")
            } else if uri.query().unwrap_or_default().contains("continue=") {
                failure(410, "Expired")
            } else {
                let mut finished = pod("job", IMAGE);
                finished["status"]["phase"] = json!("Succeeded");
                let mut page = list(vec![finished, pod("web-1", IMAGE)]);
                page["metadata"]["continue"] = json!("next");
                (200, page)
            };
            respond.send_response(
                http::Response::builder()
                    .status(code)
                    .body(serde_json::to_vec(&body).expect("body").into())
                    .expect("response"),
            );
        }
    });
    Client::new(service, "default")
}

#[tokio::test]
async fn an_expired_page_reports_how_many_pods_were_read() {
    for (denied, namespace) in [(false, None), (true, Some("apps"))] {
        let mut gaps = Vec::new();
        let read = pods::read(&expiring_pods(denied), "lab", "apps", &mut gaps)
            .await
            .expect("partial read");
        assert!(!read.complete);
        let gap = gaps.last().expect("gap");
        assert_eq!(gap.reason, DeliveryGapReason::Truncated);
        assert!(gap.message.starts_with("The first 2 Pods were read, then"));
        let object = gap.object.as_ref().expect("object");
        assert_eq!(object.namespace.as_deref(), namespace);
    }
}

#[tokio::test]
async fn an_older_push_does_not_prove_that_this_tag_was_committed() {
    let trace = source(selected(pushed("1.1.0", EARLIER)), NEW, EARLIER)
        .trace("ImagePolicy", "apps/web")
        .await;
    assert_eq!(states(only(&trace))[1], State_::Unknown);
}

#[tokio::test]
async fn a_newer_artifact_with_another_commit_leaves_fetch_unknown() {
    let later = "2026-12-01T11:00:00Z";
    let trace = source(selected(pushed("1.1.0", LATER)), OLD, later)
        .trace("ImagePolicy", "apps/web")
        .await;
    assert_eq!(states(only(&trace))[2], State_::Unknown);

    let trace = source(selected(pushed("1.1.0", LATER)), OLD, SELECTED)
        .trace("ImagePolicy", "apps/web")
        .await;
    assert_eq!(states(only(&trace))[2], State_::NotDone);
    assert_eq!(only(&trace).first_missing, Some(Kind::Fetch));
}

#[tokio::test]
async fn a_policy_outside_the_selector_has_no_automation() {
    let mut cluster = selected(pushed("1.1.0", LATER));
    cluster.objects[2].1["spec"]["policySelector"] = json!({ "matchLabels": { "app": "api" } });
    let trace = cluster.trace("ImagePolicy", "apps/web").await;
    let path = only(&trace);
    assert_eq!(path.first_missing, Some(Kind::Commit));
    assert!(
        path.steps[1]
            .message
            .contains("No ImageUpdateAutomation in apps covers"),
        "{path:#?}"
    );
}

#[tokio::test]
async fn denied_reads_stay_unknown_and_are_named() {
    let trace = selected(pushed("1.1.0", LATER))
        .denied("/apis/image.toolkit.fluxcd.io/v1/namespaces/apps/imageupdateautomations")
        .denied("/api/v1/pods")
        .denied("/api/v1/namespaces/apps/pods")
        .trace("ImagePolicy", "apps/web")
        .await;
    let path = only(&trace);
    assert_eq!(
        states(path),
        [
            State_::Done,
            State_::Unknown,
            State_::Unknown,
            State_::Unknown
        ]
    );
    assert_eq!(path.first_missing, None);
    let denied = trace
        .gaps
        .iter()
        .filter(|gap| gap.reason == DeliveryGapReason::Denied)
        .count();
    assert_eq!(denied, 2, "{:#?}", trace.gaps);
}

#[tokio::test]
async fn a_refused_cross_namespace_reference_is_a_gap_and_is_not_followed() {
    let trace = Cluster::new()
        .with(
            "ImagePolicy",
            "apps/web",
            json!({ "imageRepositoryRef": { "name": "web", "namespace": "other" }, "policy": { "numerical": {} } }),
            json!({ "observedGeneration": 1, "conditions": ready("False", "AccessDenied", "access denied", SELECTED) }),
        )
        .with("ImageRepository", "other/web", json!({ "image": IMAGE }), json!({}))
        .trace("ImagePolicy", "apps/web")
        .await;
    let path = only(&trace);
    assert_eq!(path.first_missing, Some(Kind::Selection));
    assert_eq!(path.objects.len(), 1, "{path:#?}");
    assert_eq!(value(&path.objects[0], "Rule"), "Numerical asc");
    assert!(
        trace
            .gaps
            .iter()
            .any(|gap| gap.message.contains("Flux refuses")),
        "{trace:#?}"
    );
}

#[tokio::test]
async fn a_refusal_of_an_older_spec_does_not_stop_the_current_reference() {
    let mut cluster = Cluster::new()
        .with(
            "ImagePolicy",
            "apps/web",
            json!({ "imageRepositoryRef": { "name": "web", "namespace": "other" }, "policy": { "numerical": {} } }),
            json!({ "observedGeneration": 1, "conditions": ready("False", "AccessDenied", "access denied", SELECTED) }),
        )
        .with("ImageRepository", "other/web", json!({ "image": IMAGE }), json!({}));
    cluster.objects[0].1["metadata"]["generation"] = json!(2);
    let trace = cluster.trace("ImagePolicy", "apps/web").await;
    assert_eq!(only(&trace).objects.len(), 2, "{trace:#?}");
    assert_eq!(trace.gaps, []);
}

#[tokio::test]
async fn a_missing_controller_or_an_unknown_version_is_not_interpreted() {
    let mut cluster = selected(pushed("1.1.0", LATER));
    cluster.kinds.retain(|kind| kind.group != IMAGE_GROUP);
    cluster.objects.clear();
    let trace = cluster.trace("ImagePolicy", "apps/web").await;
    assert_eq!(trace.support, FluxAutomationSupport::NotInstalled);

    let mut cluster = Cluster::new();
    cluster.kinds = vec![kind(IMAGE_GROUP, "v2", "ImagePolicy", "imagepolicies")];
    let trace = cluster.trace("ImagePolicy", "apps/web").await;
    assert_eq!(trace.support, FluxAutomationSupport::UnknownVersion);
    assert_eq!(trace.image_paths, []);
}

#[tokio::test]
async fn an_alert_follows_its_provider_without_its_address() {
    let mut cluster = Cluster::new();
    for kind in &mut cluster.kinds {
        if kind.kind == "Provider" || kind.kind == "Alert" {
            kind.version = "v1beta2";
        }
    }
    let trace = cluster
        .with(
            "Alert",
            "apps/on-call",
            json!({
                "providerRef": { "name": "chat" },
                "eventSources": [
                    { "kind": "Kustomization", "name": "web" },
                    { "kind": "GitRepository", "name": "gone" },
                ],
            }),
            json!({}),
        )
        .with(
            "Provider",
            "apps/chat",
            json!({ "type": "slack", "address": "https://hooks.example.com/services/T0/B0/tokentoken", "secretRef": { "name": "chat-secret" } }),
            json!({ "conditions": ready("True", "Succeeded", "posts to https://hooks.example.com/services/T0/B0/tokentoken", SELECTED) }),
        )
        .with(
            "Kustomization",
            "apps/web",
            json!({}),
            json!({ "lastAppliedRevision": "main@sha1:aaaa", "conditions": ready("False", "BuildFailed", "bad path", SELECTED) }),
        )
        .trace("Alert", "apps/on-call")
        .await;
    let roles: Vec<_> = trace.notification.iter().map(|found| found.role).collect();
    assert_eq!(
        roles,
        [
            FluxTraceRole::Alert,
            FluxTraceRole::EventSource,
            FluxTraceRole::Provider
        ]
    );
    assert_eq!(value(&trace.notification[0], "Ready"), "Not reported");
    assert_eq!(value(&trace.notification[1], "Ready"), "False");
    assert_eq!(value(&trace.notification[2], "Ready"), "True");
    assert_eq!(trace.gaps.len(), 1);
    assert_eq!(trace.gaps[0].reason, DeliveryGapReason::Missing);
    assert!(
        trace
            .notes
            .iter()
            .any(|note| note.contains("does not show that a message was delivered"))
    );
    let text = serde_json::to_string(&trace).expect("json");
    assert!(
        !text.contains("tokentoken") && !text.contains("chat-secret"),
        "{text}"
    );
}

#[tokio::test]
async fn a_receiver_follows_named_and_wildcard_resources_without_its_path() {
    let trace = Cluster::new()
        .with(
            "Receiver",
            "apps/github",
            json!({
                "type": "github",
                "events": ["push"],
                "secretRef": { "name": "webhook-token" },
                "resources": [
                    { "apiVersion": "source.toolkit.fluxcd.io/v1", "kind": "GitRepository", "name": "fleet" },
                    { "kind": "ImageRepository", "name": "*", "namespace": "other" },
                    { "apiVersion": "example.com/v1", "kind": "GitRepository", "name": "fleet" },
                ],
            }),
            json!({ "webhookPath": "/hook/0a1b2c", "conditions": ready("True", "Succeeded", "Receiver initialized for path: /hook/0a1b2c", SELECTED) }),
        )
        .with("GitRepository", "apps/fleet", json!({}), json!({ "conditions": ready("True", "Succeeded", "stored", SELECTED) }))
        .with("ImageRepository", "other/web", json!({ "image": IMAGE }), json!({}))
        .trace("Receiver", "apps/github")
        .await;
    let names: Vec<_> = trace
        .notification
        .iter()
        .map(|found| (found.role, found.object.name.as_str()))
        .collect();
    assert_eq!(
        names,
        [
            (FluxTraceRole::Receiver, "github"),
            (FluxTraceRole::Requested, "fleet"),
            (FluxTraceRole::Requested, "web"),
        ]
    );
    assert_eq!(trace.gaps.len(), 1, "{:#?}", trace.gaps);
    let text = serde_json::to_string(&trace).expect("json");
    assert!(
        !text.contains("0a1b2c") && !text.contains("webhook-token"),
        "{text}"
    );
}

// Failure mode: a moved tag confirms a digest that the runtime does not report.
#[tokio::test]
async fn a_tag_does_not_confirm_a_selected_digest() {
    let state = async |image: &str, image_id: &str| {
        let mut cluster = selected(pushed("1.1.0", LATER));
        cluster.objects[1].1["status"]["latestRef"]["digest"] = json!("sha256:new");
        let mut pod = pod("web-1", image);
        pod["status"]["containerStatuses"][0]["imageID"] = json!(image_id);
        let trace = cluster
            .pods(vec![pod])
            .trace("ImagePolicy", "apps/web")
            .await;
        states(only(&trace))[3]
    };
    let tagged = format!("{IMAGE}:1.1.0");
    assert_eq!(state(&tagged, "sha256:0a1b").await, State_::Unknown);
    assert_eq!(
        state(&tagged, &format!("{IMAGE}@sha256:new")).await,
        State_::Done
    );
    // Another tag still shows that the selection does not run.
    let other = format!("{IMAGE}:1.0.0");
    assert_eq!(state(&other, "sha256:0a1b").await, State_::NotDone);
}

// Failure mode: a branch cites a field that is not set, or Flux's default reads as declared.
#[tokio::test]
async fn each_branch_cites_the_field_that_names_it() {
    let branches = async |git: Value, reference: Value| {
        let mut cluster = source(selected(pushed("1.1.0", LATER)), NEW, LATER);
        cluster.objects[2].1["spec"]["git"] = git;
        cluster.objects[3].1["spec"]["ref"] = reference;
        let trace = cluster.trace("ImagePolicy", "apps/web").await;
        ["Reads branch", "Pushes to"].map(|label| {
            let fact = only(&trace).objects[2]
                .facts
                .iter()
                .find(|fact| fact.label == label)
                .expect("branch");
            let evidence = &fact.evidence;
            format!(
                "{} {:?} {} {}",
                fact.value, evidence.basis, evidence.object.kind, evidence.field
            )
        })
    };
    let followed = "main Declared GitRepository spec.ref.branch";
    assert_eq!(
        branches(json!({}), json!({ "branch": "main" })).await,
        [followed, followed]
    );
    let default = "master Inferred GitRepository spec.ref.branch";
    assert_eq!(branches(json!({}), json!({})).await, [default, default]);
    let git = json!({ "checkout": { "ref": { "branch": "dev" } }, "push": { "branch": "bot" } });
    assert_eq!(
        branches(git, json!({ "branch": "main" })).await,
        [
            "dev Declared ImageUpdateAutomation spec.git.checkout.ref.branch",
            "bot Declared ImageUpdateAutomation spec.git.push.branch",
        ]
    );
}

#[test]
fn image_names_compare_after_docker_hub_and_port_normalization() {
    let name = |image: &str| pods::parse_image(image).name;
    assert_eq!(name("nginx:1"), name("docker.io/library/nginx"));
    assert_eq!(name("grafana/grafana"), name("docker.io/grafana/grafana:9"));
    let ported = pods::parse_image("localhost:5000/web");
    assert_eq!(
        (ported.name.as_str(), ported.tag),
        ("localhost:5000/web", None)
    );
}
