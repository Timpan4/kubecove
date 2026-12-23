//! The detail-tab part of the browser-mock fixture: log streams, Deployment
//! revisions, action state with its dry-run previews and executions, and the
//! YAML apply review. Requests must equal the ones `export-detail-tabs.ts`
//! sent, so a wrong target, action, draft or missing guard reads as an error.

use kubecove_gpui::backend::{LogStream, LogTarget, Read};
use kubecove_lib::models::{
    AppError, AppErrorKind, ClusterOperationResult, ClusterOperationTarget, DeploymentRevision,
    KubernetesYamlLintResult, ResourceActionConfirmation, ResourceActionKind,
    ResourceActionPreview, ResourceActionRequest, ResourceActionState, ResourceActionStateRequest,
    ResourceSummary, StatefulSetRevisions, StreamMessage, YamlApplyPreview, YamlApplyRequest,
    YamlApplyResult, YamlEncoding, YamlViewMode,
};
use serde::Deserialize;
use std::sync::atomic::{AtomicU64, Ordering};

struct PendingReview {
    issued_id: String,
    fixture_id: String,
}

#[derive(Deserialize)]
pub struct DetailTabs {
    #[serde(rename = "compareSides")]
    pub(super) compare_sides: Vec<kubecove_lib::models::ResourceCompareSide>,
    #[serde(default)]
    pub(super) diagnoses: Vec<super::diagnosis::Case>,
    #[serde(skip)]
    log_sender: std::sync::Mutex<
        Option<(
            tokio::sync::mpsc::UnboundedSender<StreamMessage>,
            StreamMessage,
        )>,
    >,
    #[serde(skip)]
    paused: std::sync::Mutex<bool>,
    /// The one review the last preview issued, consumed by the execution that names it.
    #[serde(skip)]
    pending_review: std::sync::Mutex<Option<PendingReview>>,
    #[serde(skip)]
    review_sequence: AtomicU64,
    logs: Logs,
    #[serde(rename = "statefulSets", default)]
    stateful_sets: Vec<StatefulSetCase>,
    #[serde(rename = "requestPaths", default)]
    request_paths: Vec<kubecove_lib::models::RequestPath>,
    #[serde(rename = "yamlReads")]
    yaml_reads: Vec<YamlRead>,
    revisions: Vec<DeploymentRevision>,
    /// Revisions of named Deployments. Every other Deployment reads `revisions`.
    #[serde(rename = "revisionCases", default)]
    revision_cases: Vec<RevisionCase>,
    actions: Actions,
    #[serde(rename = "yamlApply")]
    yaml_apply: Vec<YamlApply>,
    /// Lint results for the drafts the scenarios edit. Fixtures exported before
    /// the lint existed have none, so every lint read reports it missing.
    #[serde(rename = "yamlLint", default)]
    yaml_lint: Vec<YamlLint>,
}

#[derive(Deserialize)]
struct YamlLint {
    request: YamlApplyRequest,
    result: KubernetesYamlLintResult,
}

#[derive(Deserialize)]
struct YamlRead {
    target: ClusterOperationTarget,
    mode: YamlViewMode,
    encoding: YamlEncoding,
    yaml: String,
}

#[derive(Deserialize)]
struct Logs {
    pod: Vec<StreamMessage>,
    /// The failed Job's container.
    #[serde(default)]
    export: Vec<StreamMessage>,
    #[serde(default)]
    previous: Vec<StreamMessage>,
    aggregate: Vec<StreamMessage>,
    #[serde(default)]
    cases: Vec<LogCase>,
}

#[derive(Deserialize)]
struct StatefulSetCase {
    cluster: String,
    namespace: String,
    name: String,
    logs: Vec<StreamMessage>,
    recent: Vec<StreamMessage>,
    revisions: StatefulSetRevisions,
}

#[derive(Deserialize)]
struct RevisionCase {
    name: String,
    namespace: String,
    revisions: Vec<DeploymentRevision>,
}

#[derive(Deserialize)]
struct LogCase {
    script: String,
    request: serde_json::Value,
    messages: Vec<StreamMessage>,
    next: Option<StreamMessage>,
}

#[derive(Deserialize)]
struct Actions {
    states: Vec<ResourceActionState>,
    #[serde(rename = "pausedState")]
    paused_state: Option<ResourceActionState>,
    previews: Vec<Previewed>,
    executions: Vec<Executed>,
}

#[derive(Deserialize)]
struct Previewed {
    request: ResourceActionRequest,
    preview: ResourceActionPreview,
}

#[derive(Deserialize)]
struct Executed {
    confirmation: ResourceActionConfirmation,
    action: ResourceActionKind,
    result: ClusterOperationResult,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct YamlApply {
    request: YamlApplyRequest,
    preview: YamlApplyPreview,
    apply_error: String,
}

pub(super) fn ready<T: Send + 'static>(result: Result<T, AppError>) -> Read<T> {
    Box::pin(async move { result })
}

fn missing<T>(what: &str) -> Result<T, AppError> {
    Err(AppError::new(
        format!("No fixture {what} for this request"),
        AppErrorKind::NotFound,
    ))
}

/// The request as JSON without the kubeconfig source, which the clients name differently.
fn comparable(request: &ResourceActionRequest) -> serde_json::Value {
    let mut request = request.clone();
    request.kubeconfig_env_var = None;
    serde_json::to_value(request).expect("requests serialize")
}

impl DetailTabs {
    // Other fixture harnesses do not inject a subsequent log message.
    #[allow(dead_code)]
    pub fn emit_log(&self) {
        let sender = self.log_sender.lock().unwrap();
        let (sender, message) = sender.as_ref().expect("active controlled stream");
        sender
            .send(message.clone())
            .expect("controlled log receiver");
    }
    pub fn resource_yaml(
        &self,
        resource: ResourceSummary,
        mode: YamlViewMode,
        encoding: YamlEncoding,
    ) -> Read<String> {
        let target = ClusterOperationTarget {
            cluster_context: resource.cluster.clone(),
            kind: resource.kind.clone(),
            name: resource.name.clone(),
            namespace: resource.namespace.clone(),
            api_version: resource.api_version.clone(),
        };
        eprintln!(
            "Fixture YAML {} mode={mode:?} encoding={encoding:?}",
            target.name
        );
        let found = self.yaml_reads.iter().find(|e| {
            serde_json::to_value(&e.target).unwrap() == serde_json::to_value(&target).unwrap()
                && e.mode == mode
                && e.encoding == encoding
        });
        ready(found.map_or_else(
            || {
                eprintln!(
                    "No fixture YAML target={}",
                    serde_json::to_string(&target).unwrap()
                );
                missing("YAML shape and encoding")
            },
            |e| Ok(e.yaml.clone()),
        ))
    }

    pub fn log_stream(&self, target: LogTarget, script: &str) -> Read<LogStream> {
        if script.starts_with("logs-") {
            let mut request = match target {
                LogTarget::Pod(request) => serde_json::to_value(request).unwrap(),
                LogTarget::Aggregate(request) => serde_json::to_value(request).unwrap(),
            };
            request
                .as_object_mut()
                .unwrap()
                .retain(|key, value| key != "kubeconfigEnvVar" && !value.is_null());
            return ready(
                self.logs
                    .cases
                    .iter()
                    .find(|entry| entry.script == script && entry.request == request)
                    .map(|entry| {
                        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
                        for message in &entry.messages {
                            sender.send(message.clone()).unwrap();
                        }
                        if let Some(next) = &entry.next {
                            *self.log_sender.lock().unwrap() = Some((sender.clone(), next.clone()));
                        }
                        LogStream::new(receiver, sender)
                    })
                    .ok_or_else(|| {
                        AppError::new("No exact log fixture request", AppErrorKind::NotFound)
                    }),
            );
        }
        let messages = match target {
            LogTarget::Pod(request) if request.previous => self.logs.previous.clone(),
            LogTarget::Pod(request) if request.container.as_deref() == Some("export") => {
                self.logs.export.clone()
            }
            LogTarget::Pod(_) => self.logs.pod.clone(),
            LogTarget::Aggregate(request) if request.target_kind == "StatefulSet" => {
                let Some(case) = self.stateful_sets.iter().find(|case| {
                    case.cluster == request.cluster_context
                        && case.namespace == request.namespace
                        && case.name == request.target_name
                }) else {
                    return ready(missing("StatefulSet logs"));
                };
                match (
                    request.tail_lines,
                    request.since_seconds,
                    request.time_range,
                ) {
                    (Some(200), Some(300), None) => case.recent.clone(),
                    (Some(200), None, None) => case.logs.clone(),
                    _ => return ready(missing("StatefulSet log window")),
                }
            }
            LogTarget::Aggregate(_) => self.logs.aggregate.clone(),
        };
        ready(Ok(LogStream::replay(messages)))
    }

    pub fn stateful_set_revisions(&self, resource: ResourceSummary) -> Read<StatefulSetRevisions> {
        let case = self.stateful_sets.iter().find(|case| {
            resource.kind == "StatefulSet"
                && case.cluster == resource.cluster
                && Some(&case.namespace) == resource.namespace.as_ref()
                && case.name == resource.name
        });
        ready(case.map_or_else(
            || missing("StatefulSet revisions"),
            |case| Ok(case.revisions.clone()),
        ))
    }

    pub fn request_path(
        &self,
        resource: &ResourceSummary,
    ) -> Read<kubecove_lib::models::RequestPath> {
        let path = self.request_paths.iter().find(|path| {
            path.cluster_context == resource.cluster
                && path.kind == resource.kind
                && Some(&path.namespace) == resource.namespace.as_ref()
                && path.name == resource.name
        });
        ready(path.map_or_else(|| missing("request path"), |path| Ok(path.clone())))
    }

    pub fn deployment_revisions(&self, resource: ResourceSummary) -> Read<Vec<DeploymentRevision>> {
        let result = if resource.kind == "Deployment" {
            let case = self.revision_cases.iter().find(|case| {
                case.name == resource.name && resource.namespace.as_ref() == Some(&case.namespace)
            });
            Ok(case.map_or_else(|| self.revisions.clone(), |case| case.revisions.clone()))
        } else {
            missing("revisions")
        };
        ready(result)
    }

    pub fn action_state(&self, request: ResourceActionStateRequest) -> Read<ResourceActionState> {
        let target = request.target;
        if *self.paused.lock().unwrap()
            && let Some(state) = &self.actions.paused_state
            && state.target.cluster_context == target.cluster_context
            && state.target.kind == target.kind
            && state.target.name == target.name
            && state.target.namespace == target.namespace
        {
            return ready(Ok(state.clone()));
        }
        let found = self.actions.states.iter().find(|state| {
            state.target.cluster_context == target.cluster_context
                && state.target.kind == target.kind
                && state.target.name == target.name
                && state.target.namespace == target.namespace
        });
        ready(found.cloned().map_or_else(|| missing("action state"), Ok))
    }

    pub fn preview_action(&self, request: ResourceActionRequest) -> Read<ResourceActionPreview> {
        let request = comparable(&request);
        let found = self
            .actions
            .previews
            .iter()
            .find(|entry| comparable(&entry.request) == request);
        let result = found.map_or_else(
            || {
                *self.pending_review.lock().unwrap() = None;
                missing("action preview")
            },
            |entry| {
                let issued_id = format!(
                    "fixture-resource-action-review-{}",
                    self.review_sequence.fetch_add(1, Ordering::Relaxed)
                );
                *self.pending_review.lock().unwrap() = Some(PendingReview {
                    issued_id: issued_id.clone(),
                    fixture_id: entry.preview.review_id.clone(),
                });
                let mut preview = entry.preview.clone();
                preview.review_id = issued_id;
                Ok(preview)
            },
        );
        ready(result)
    }

    pub fn execute_action(
        &self,
        confirmation: ResourceActionConfirmation,
    ) -> Read<ClusterOperationResult> {
        let issued = self
            .pending_review
            .lock()
            .unwrap()
            .take_if(|review| review.issued_id == confirmation.review_id);
        let Some(issued) = issued else {
            return ready(Err(AppError::new(
                "resource action review is missing, superseded, or already used",
                AppErrorKind::ConfirmationRequired,
            )));
        };
        let found = self
            .actions
            .executions
            .iter()
            .find(|entry| entry.confirmation.review_id == issued.fixture_id);
        if let Some(entry) = found {
            *self.paused.lock().unwrap() =
                entry.action == kubecove_lib::models::ResourceActionKind::Pause;
        }
        ready(found.map_or_else(
            || missing("action execution"),
            |entry| Ok(entry.result.clone()),
        ))
    }

    fn yaml_entry(&self, request: &YamlApplyRequest) -> Option<&YamlApply> {
        self.yaml_apply.iter().find(|entry| {
            let mut actual = request.clone();
            actual.kubeconfig_env_var = None;
            actual.expected_uid = None;
            actual.expected_resource_version = None;
            serde_json::to_value(&entry.request).unwrap() == serde_json::to_value(actual).unwrap()
        })
    }

    pub fn prepare_yaml_apply(&self, request: YamlApplyRequest) -> Read<YamlApplyPreview> {
        let found = self.yaml_entry(&request).map(|entry| entry.preview.clone());
        ready(found.map_or_else(|| missing("YAML dry run"), Ok))
    }

    /// The exported lint for this draft, matched like the dry run. The timing
    /// gate is applied by the caller, as for every other mock read.
    pub fn lint_yaml(
        &self,
        request: &YamlApplyRequest,
    ) -> Result<KubernetesYamlLintResult, AppError> {
        let mut actual = request.clone();
        actual.kubeconfig_env_var = None;
        let actual = serde_json::to_value(actual).unwrap();
        let found = self
            .yaml_lint
            .iter()
            .find(|entry| serde_json::to_value(&entry.request).unwrap() == actual);
        found.map_or_else(|| missing("YAML lint"), |entry| Ok(entry.result.clone()))
    }

    /// The browser mocks refuse every apply; the fixture reports the same error.
    pub fn apply_yaml(&self, request: YamlApplyRequest) -> Read<YamlApplyResult> {
        let result = match self.yaml_entry(&request) {
            Some(entry) => Err(AppError::new(
                entry.apply_error.clone(),
                AppErrorKind::UnsupportedOperation,
            )),
            None => missing("YAML apply"),
        };
        ready(result)
    }
}
