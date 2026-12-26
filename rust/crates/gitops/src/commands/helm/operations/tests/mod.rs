//! Operations against a small fake API server that stores objects and records every live write, with
//! a renderer that stands in for the engine.
mod review;
mod runs;
mod server;

use super::{
    objects::{flatten, parse_yaml},
    record::RecordStore,
    *,
};
use crate::commands::{
    FixedClusterAccess,
    helm::{
        charts::HeldChart,
        engine::{
            ManifestObject, PatchInput, RenderFailure, RenderRequest, Rendered, ThreeWayPatch,
        },
    },
};
use crate::models::{
    HelmChartDependency, HelmChartDetails, HelmChartIdentity, HelmEngineStatus,
    HelmOperationIntent, HelmValuesMode,
};
use futures_util::future::BoxFuture;
use kube::Client;
use serde_json::{Map, Value, json};
use server::{Api, Reply, path_of};
use std::{
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

const NAMESPACE: &str = "apps";
const DIGEST: &str = "chart-digest";
/// Must never leave Rust, in plain text or in base64.
const MARKER: &str = "hunter2-marker-value";
const MARKER_BASE64: &str = "aHVudGVyMi1tYXJrZXItdmFsdWU=";

const SETTINGS: &str = "/api/v1/namespaces/apps/configmaps/settings";
const CREDENTIALS: &str = "/api/v1/namespaces/apps/secrets/credentials";
const RETIRED: &str = "/api/v1/namespaces/apps/configmaps/retired";
const SECRETS: &str = "/api/v1/namespaces/apps/secrets";
const JOBS: &str = "/apis/batch/v1/namespaces/apps/jobs";

/// What the engine would render. A call that a test does not expect is an error.
struct FakeRenderer {
    available: bool,
    objects: Vec<Value>,
    hooks: Vec<Value>,
    crds: Vec<Value>,
    config: Value,
    refusal: Option<(crate::commands::helm::engine::Refusal, String)>,
    looked_up: Vec<Value>,
    missing_dependency: bool,
    calls: Mutex<Vec<&'static str>>,
}

impl Default for FakeRenderer {
    fn default() -> Self {
        Self {
            available: true,
            objects: vec![settings("new"), credentials(MARKER)],
            hooks: Vec::new(),
            crds: Vec::new(),
            config: json!({ "mode": "new", "label": MARKER }),
            refusal: None,
            looked_up: Vec::new(),
            missing_dependency: false,
            calls: Mutex::default(),
        }
    }
}

fn manifests(objects: Vec<Value>) -> Vec<ManifestObject> {
    objects
        .into_iter()
        .map(|object| ManifestObject { object })
        .collect()
}

impl FakeRenderer {
    fn called(&self, name: &'static str) {
        self.calls.lock().unwrap().push(name);
    }

    fn calls(&self) -> Vec<&'static str> {
        self.calls.lock().unwrap().clone()
    }
}

impl Renderer for FakeRenderer {
    fn status(&self) -> BoxFuture<'_, HelmEngineStatus> {
        Box::pin(async move {
            HelmEngineStatus {
                available: self.available,
                helm_version: None,
                reason: None,
            }
        })
    }

    fn held(&self, digest: &str) -> Option<Arc<HeldChart>> {
        (digest == DIGEST).then(|| {
            Arc::new(HeldChart {
                archive: Vec::new(),
                details: HelmChartDetails {
                    digest: DIGEST.into(),
                    origin: "web.tgz".into(),
                    digest_verified: false,
                    chart: HelmChartIdentity {
                        name: "web".into(),
                        version: "2.0.0".into(),
                        app_version: None,
                    },
                    description: None,
                    kube_version: None,
                    deprecated: false,
                    default_values_yaml: String::new(),
                    has_schema: true,
                    dependencies: vec![HelmChartDependency {
                        name: "common".into(),
                        version: Some("2.x.x".into()),
                        repository: None,
                        missing: self.missing_dependency,
                    }],
                    crds: Vec::new(),
                    uses_lookup: false,
                },
            })
        })
    }

    fn render<'a>(
        &'a self,
        _client: &'a Client,
        _request: RenderRequest<'a>,
    ) -> BoxFuture<'a, Result<Rendered, RenderFailure>> {
        self.called("render");
        Box::pin(async move {
            if let Some((reason, message)) = &self.refusal {
                return Err(RenderFailure::Refused {
                    reason: *reason,
                    message: message.clone(),
                    looked_up: self.looked_up.clone(),
                });
            }
            Ok(Rendered {
                chart: json!({ "metadata": { "name": "web", "version": "2.0.0" } }),
                config: self.config.as_object().unwrap().clone(),
                manifest: manifest(&self.objects),
                hooks: self.hooks.clone(),
                notes: String::new(),
                objects: manifests(self.objects.clone()),
                hook_objects: manifests(self.hooks.iter().map(hook_object).collect()),
                crds: manifests(self.crds.clone()),
                lookups: Vec::new(),
                lookup_objects: Vec::new(),
                unavailable_apis: Vec::new(),
                warnings: vec![format!("the template used {MARKER}")],
            })
        })
    }

    fn decode<'a>(
        &'a self,
        stored: &'a [&'a str],
    ) -> BoxFuture<'a, Result<Vec<Vec<ManifestObject>>, AppError>> {
        self.called("decode");
        Box::pin(async move {
            stored
                .iter()
                .map(|yaml| parse_yaml(yaml).map(manifests))
                .collect()
        })
    }

    /// Good enough for a server that merges: the new object without its name.
    fn three_way_patches<'a>(
        &'a self,
        objects: &'a [PatchInput<'a>],
    ) -> BoxFuture<'a, Result<Vec<Result<ThreeWayPatch, AppError>>, AppError>> {
        self.called("patch");
        Box::pin(async move {
            Ok(objects
                .iter()
                .map(|input| {
                    Ok(ThreeWayPatch {
                        strategic: true,
                        patch: input.modified.clone(),
                    })
                })
                .collect())
        })
    }
}

fn manifest(objects: &[Value]) -> String {
    objects
        .iter()
        .map(|object| format!("---\n{}", serde_yaml::to_string(object).unwrap()))
        .collect::<Vec<_>>()
        .concat()
}

fn hook_object(hook: &Value) -> Value {
    flatten(parse_yaml(hook["manifest"].as_str().unwrap()).unwrap()).remove(0)
}

fn config_map(name: &str, mode: &str) -> Value {
    json!({
        "apiVersion": "v1", "kind": "ConfigMap",
        "metadata": { "name": name }, "data": { "mode": mode },
    })
}

fn settings(mode: &str) -> Value {
    config_map("settings", mode)
}

fn credentials(password: &str) -> Value {
    json!({
        "apiVersion": "v1", "kind": "Secret",
        "metadata": { "name": "credentials" },
        "data": { "password": server::base64(password) },
    })
}

fn migration(event: &str, policies: &[&str]) -> Value {
    let object = json!({
        "apiVersion": "batch/v1", "kind": "Job",
        "metadata": { "name": "migrate" }, "spec": { "template": {} },
    });
    json!({
        "name": "migrate", "kind": "Job", "path": "templates/migrate.yaml",
        "manifest": serde_yaml::to_string(&object).unwrap(),
        "events": [event], "last_run": { "phase": "" }, "delete_policies": policies,
    })
}

/// As the cluster holds it: in its namespace and with the marks of release `web`.
fn owned(mut object: Value) -> Value {
    let metadata = &mut object["metadata"];
    metadata["namespace"] = json!(NAMESPACE);
    metadata["labels"]["app.kubernetes.io/managed-by"] = json!("Helm");
    metadata["annotations"]["meta.helm.sh/release-name"] = json!("web");
    metadata["annotations"]["meta.helm.sh/release-namespace"] = json!(NAMESPACE);
    object
}

/// The object of the `migration` hook as an earlier run of release `web` left it.
fn earlier_migration() -> Value {
    json!({
        "apiVersion": "batch/v1", "kind": "Job",
        "metadata": {
            "name": "migrate", "namespace": NAMESPACE,
            "annotations": { "helm.sh/hook": "pre-upgrade" },
            "labels": {
                "app.kubernetes.io/instance": "web", "app.kubernetes.io/managed-by": "Helm",
            },
        },
    })
}

fn stored_release(revision: i32, status: &str, method: &str, objects: &[Value]) -> Value {
    json!({
        "name": "web", "namespace": NAMESPACE, "version": revision,
        "info": {
            "first_deployed": "2026-12-01T10:00:00Z", "last_deployed": "2026-12-01T10:00:00Z",
            "status": status, "description": format!("Set {MARKER}"),
        },
        "chart": { "metadata": { "name": "web", "version": "1.0.0" } },
        "config": { "mode": "old", "label": MARKER, "auth": { "password": MARKER } },
        "manifest": manifest(objects),
        "hooks": [],
        "apply_method": method,
    })
}

struct Lab {
    access: Arc<FixedClusterAccess>,
    client: Client,
    api: Arc<Mutex<Api>>,
    reviews: HelmOperationReviewStore,
    runs: Arc<HelmRunRegistry>,
    renderer: FakeRenderer,
}

impl Lab {
    fn empty() -> Self {
        let api = Arc::new(Mutex::new(Api::default()));
        let client = server::serve(&api);
        let lab = Self {
            access: FixedClusterAccess::new(client.clone()),
            client,
            api,
            reviews: HelmOperationReviewStore::default(),
            runs: Arc::default(),
            renderer: FakeRenderer::default(),
        };
        lab.api().insert(json!({
            "apiVersion": "v1", "kind": "Namespace", "metadata": { "name": NAMESPACE },
        }));
        lab
    }

    /// Release `web` at revision 1 with three objects, applied with `method`.
    fn deployed(method: &str) -> Self {
        let lab = Self::empty();
        let objects = [
            settings("old"),
            credentials(MARKER),
            config_map("retired", "old"),
        ];
        lab.record(&stored_release(1, "deployed", method, &objects));
        for object in objects {
            lab.api().insert(owned(object));
        }
        lab
    }

    fn api(&self) -> MutexGuard<'_, Api> {
        self.api.lock().unwrap()
    }

    fn record(&self, release: &Value) {
        self.record_since(release, None);
    }

    /// A record that Kubernetes stored `age` ago.
    fn record_since(&self, release: &Value, age: Option<Duration>) {
        let target = target();
        let store = RecordStore::new(&self.client, HelmStorageKind::Secret, &target);
        let name = record::record_name(
            "web",
            i32::try_from(release["version"].as_i64().unwrap()).unwrap(),
        );
        let object = store
            .object(&name, &std::collections::BTreeMap::new(), release, None)
            .unwrap();
        let mut object = serde_json::to_value(object).unwrap();
        if let Some(age) = age {
            let created = chrono::Utc::now() - age;
            object["metadata"]["creationTimestamp"] =
                json!(created.to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
        }
        self.api().insert(object);
    }

    /// Lists the `migration` hook in the record of revision 1, and leaves its object with `labels`.
    fn left_behind(&self, labels: Value) {
        let mut release = self.stored(1).unwrap();
        release["hooks"] = json!([migration("pre-upgrade", &[])]);
        self.record(&release);
        let mut object = earlier_migration();
        object["metadata"]["labels"] = labels;
        self.api().insert(object);
    }

    /// The release in the record of `revision`, decoded as Helm would.
    fn stored(&self, revision: i32) -> Option<Value> {
        let name = record::record_name("web", revision);
        let object = self
            .api()
            .objects
            .get(&format!("{SECRETS}/{name}"))?
            .clone();
        Some(server::decode_release(&object))
    }

    fn status(&self, revision: i32) -> Option<String> {
        let release = self.stored(revision)?;
        Some(release["info"]["status"].as_str().unwrap().to_owned())
    }

    fn reply(&self, key: &str, reply: Reply) {
        self.api().replies.push((key.to_owned(), reply));
    }

    fn writes(&self) -> Vec<String> {
        self.api().writes.clone()
    }

    async fn state(&self) -> HelmOperationState {
        let request = HelmOperationStateRequest {
            target: target(),
            storage_kind: HelmStorageKind::Secret,
            kubeconfig_env_var: None,
        };
        self.access
            .scope()
            .run(Box::pin(state::read(request, &self.renderer, &self.runs)))
            .await
            .unwrap()
    }

    async fn preview(&self, intent: HelmOperationIntent) -> Result<HelmOperationPreview, AppError> {
        let request = HelmOperationRequest {
            target: target(),
            storage_kind: HelmStorageKind::Secret,
            intent,
            skip_hooks: false,
            kubeconfig_env_var: None,
        };
        self.access
            .scope()
            .run(Box::pin(preview_with(
                request,
                &self.reviews,
                &self.renderer,
                &self.runs,
            )))
            .await
    }

    /// A review that can be confirmed.
    async fn reviewed(&self, intent: HelmOperationIntent) -> HelmOperationPreview {
        let preview = self.preview(intent).await.unwrap();
        assert_eq!(preview.blocked_reason, None);
        assert_eq!(
            self.writes(),
            Vec::<String>::new(),
            "a review writes nothing"
        );
        preview
    }

    async fn start(&self, preview: &HelmOperationPreview) -> Result<HelmOperationRun, AppError> {
        let confirmation = HelmOperationConfirmation {
            review_id: preview.review_id.clone().unwrap(),
        };
        self.access
            .scope()
            .run(Box::pin(start_helm_operation(
                confirmation,
                State::new(&self.reviews),
                State::new(&self.runs),
            )))
            .await
    }

    /// Confirms and reads the run until it has ended.
    async fn run(&self, preview: &HelmOperationPreview) -> HelmOperationRun {
        let started = self.start(preview).await.unwrap();
        for _ in 0..5_000 {
            let request = HelmOperationRunRequest {
                run_id: started.run_id.clone(),
            };
            let run = get_helm_operation_run(request, State::new(&self.runs)).unwrap();
            if run.finished_at.is_some() {
                return run;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        panic!("the run did not end");
    }

    /// Confirms and expects that nothing is written.
    async fn refused(&self, preview: &HelmOperationPreview) -> AppError {
        let error = self.start(preview).await.unwrap_err();
        assert!(
            error.message.starts_with("Nothing was written. "),
            "{}",
            error.message
        );
        assert_eq!(self.writes(), Vec::<String>::new());
        assert_eq!(
            list_helm_operation_runs(State::new(&self.runs)).unwrap(),
            []
        );
        error
    }
}

fn target() -> HelmOperationTarget {
    HelmOperationTarget {
        cluster_context: "kind-dev".into(),
        namespace: NAMESPACE.into(),
        name: "web".into(),
    }
}

fn install() -> HelmOperationIntent {
    HelmOperationIntent::Install {
        chart_digest: DIGEST.into(),
        values_yaml: String::new(),
        create_namespace: false,
    }
}

fn upgrade() -> HelmOperationIntent {
    HelmOperationIntent::Upgrade {
        chart_digest: DIGEST.into(),
        values_yaml: "mode: new\n".into(),
        values_mode: HelmValuesMode::Merge,
        expected_revision: 1,
    }
}

fn rollback(to_revision: i32, expected_revision: i32) -> HelmOperationIntent {
    HelmOperationIntent::Rollback {
        to_revision,
        expected_revision,
    }
}

fn uninstall() -> HelmOperationIntent {
    HelmOperationIntent::Uninstall {
        expected_revision: 1,
        keep_history: false,
    }
}

fn assert_hidden(what: &str, shown: &impl serde::Serialize) {
    let text = serde_json::to_string(shown).unwrap();
    for secret in [MARKER, MARKER_BASE64] {
        assert!(!text.contains(secret), "{what} shows a secret: {text}");
    }
}

fn config(value: &Value) -> Map<String, Value> {
    value.as_object().unwrap().clone()
}
