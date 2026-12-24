//! Recorded-sync retry, termination, resource actions and recovery evidence of one Application.
//! `export-argo-recovery.ts` plays the web mock and records what it answers after each event, so
//! this fixture only follows the same events.
use kubecove_gpui::backend::{ArgoInspection, Read};
use kubecove_lib::models::*;
use serde::Deserialize;
use serde_json::Value;
use std::{collections::HashMap, sync::Mutex};

#[derive(Default, Deserialize)]
pub struct ArgoRecovery {
    application: String,
    /// The kind whose reported actions the scenarios script.
    resource: String,
    /// Answers for the Applications whose operations `argo.rs` scripts.
    observed: Vec<Observed>,
    nodes: HashMap<String, Node>,
    /// The events since the last setup, joined by `/`. Empty while no scenario scripts it.
    #[serde(skip)]
    path: Mutex<String>,
    #[serde(skip)]
    pub(super) unexpected: super::unexpected::Unexpected,
}

#[derive(Deserialize)]
struct Observed {
    snapshot: RecoverySnapshot,
    report: RecoveryReport,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Node {
    operation_state: Option<Value>,
    actions: Vec<Value>,
    yaml: String,
    submissions: u64,
    /// The workload that the reviewed operation is about.
    workload: Option<DeliveryObjectRef>,
    snapshot: RecoverySnapshot,
    review: Option<Review>,
    run: Option<Answer<ArgoOperationResult>>,
    /// The submission that `report` is about.
    followed: Option<RecoveryRequest>,
    report: Option<RecoveryReport>,
}

#[derive(Deserialize)]
struct Review {
    request: ArgoOperationRequest,
    answer: Answer<ArgoOperationPreflight>,
}

#[derive(Clone, Deserialize)]
struct Answer<T> {
    value: Option<T>,
    error: Option<AppError>,
}

impl<T: Send + 'static> Answer<T> {
    fn read(self) -> Read<T> {
        let answer = match (self.value, self.error) {
            (Some(value), _) => Ok(value),
            (None, Some(error)) => Err(error),
            (None, None) => panic!("an exported answer has a value or an error"),
        };
        Box::pin(async move { answer })
    }
}

fn ready<T: Send + 'static>(value: T) -> Read<T> {
    Box::pin(async move { Ok(value) })
}

/// The request without what depends on the workspace or the connection, which are checked apart.
fn comparable(request: &ArgoOperationRequest) -> Value {
    let mut request = request.clone();
    request.application.workspace_id = None;
    request.connection_id = None;
    serde_json::to_value(request).unwrap()
}

impl ArgoRecovery {
    /// `configureArgoRecovery`.
    // Only the parity harness configures it.
    #[allow(dead_code)]
    pub fn configure(&self, state: &str) {
        let mut path = self.path.lock().unwrap();
        match state {
            "base" => path.clear(),
            "blocked" | "running" | "several-workloads" => *path = state.into(),
            _ => *path = joined(&path, state),
        }
        assert!(
            path.is_empty() || self.nodes.contains_key(path.as_str()),
            "export-argo-recovery.ts does not play {path}"
        );
    }

    #[allow(dead_code)]
    pub fn submissions(&self) -> u64 {
        self.node().map_or(0, |node| node.submissions)
    }

    fn node(&self) -> Option<&Node> {
        self.nodes.get(self.path.lock().unwrap().as_str())
    }

    fn scripted(&self, application: &str) -> Option<&Node> {
        self.node().filter(|_| application == self.application)
    }

    /// Moves to the node after `event`.
    fn advance(&self, event: &str) -> Option<&Node> {
        let mut path = self.path.lock().unwrap();
        let next = joined(&path, event);
        let node = self.nodes.get(&next)?;
        *path = next;
        Some(node)
    }

    fn unexpected<T: Send + 'static>(&self, kind: &str, request: &Value) -> Read<T> {
        let path = self.path.lock().unwrap().clone();
        let message = self
            .unexpected
            .record(&format!("{kind} after {path:?}"), request);
        let error = AppError::new(message, AppErrorKind::ArgoOperationUnavailable);
        Box::pin(async move { Err(error) })
    }

    pub fn details(&self, mut details: ResourceDetailsFull) -> ResourceDetailsFull {
        if details.summary.kind == "Application"
            && let Some(node) = self.scripted(&details.summary.name)
        {
            details.yaml.clone_from(&node.yaml);
        }
        details
    }

    pub fn inspect(
        &self,
        request: &ArgoInspection,
        read: Read<ArgoApplicationInspector>,
    ) -> Read<ArgoApplicationInspector> {
        let Some(node) = self.scripted(&request.application.name) else {
            return read;
        };
        let operation_state = node.operation_state.clone();
        Box::pin(async move {
            let mut inspector = read.await?;
            inspector.operation_state = operation_state;
            Ok(inspector)
        })
    }

    pub fn compare(
        &self,
        request: &ArgoInspection,
        resource: &ArgoManagedResource,
        read: Read<ArgoResourceComparison>,
    ) -> Read<ArgoResourceComparison> {
        let node = self.scripted(&request.application.name);
        let Some(node) = node.filter(|_| resource.kind.as_ref() == Some(&self.resource)) else {
            return read;
        };
        let actions = node.actions.clone();
        Box::pin(async move {
            let mut comparison = read.await?;
            comparison.available_actions = actions;
            Ok(comparison)
        })
    }

    /// `None` when the shared Argo CD fixture answers this review.
    pub fn preflight(
        &self,
        request: &ArgoOperationRequest,
    ) -> Option<Read<ArgoOperationPreflight>> {
        self.scripted(&request.application.name)?;
        let asked = serde_json::to_value(request).unwrap();
        let review = self
            .advance(&format!("review:{}", request.action))
            .and_then(|node| node.review.as_ref())
            .filter(|review| {
                comparable(&review.request) == comparable(request)
                    && request.connection_id.is_some() == (request.transport == "connected")
            });
        let Some(review) = review else {
            return Some(self.unexpected("operation", &asked));
        };
        let mut answer = review.answer.clone();
        if let Some(reviewed) = answer
            .value
            .as_mut()
            .and_then(|review| review.reviewed_request.as_mut())
        {
            reviewed.application = request.application.clone();
            reviewed.connection_id.clone_from(&request.connection_id);
        }
        Some(answer.read())
    }

    /// `None` when the shared Argo CD fixture answers this submission.
    pub fn run(
        &self,
        confirmation: &ArgoOperationConfirmation,
    ) -> Option<Read<ArgoOperationResult>> {
        self.node()?;
        let run = self.advance("run").and_then(|node| node.run.clone());
        Some(match run {
            Some(answer) if confirmation.session_id == "mock-recovery-session" => answer.read(),
            _ => self.unexpected("run", &serde_json::to_value(confirmation).unwrap()),
        })
    }

    /// The answers about an Application that no scenario scripts.
    fn observed(&self, context: &str, target: &RecoveryTarget) -> Option<&Observed> {
        self.observed.iter().find(|observed| {
            let controller = &observed.snapshot.controller;
            controller.cluster == context
                && controller.uid.as_ref() == Some(&target.uid)
                && controller.name == target.name
        })
    }

    pub fn snapshot(
        &self,
        context: &str,
        target: &RecoveryTarget,
        workload: Option<&DeliveryObjectRef>,
    ) -> Read<RecoverySnapshot> {
        let (snapshot, expected) = match self.node() {
            Some(node) => (Some(&node.snapshot), node.workload.as_ref()),
            None => {
                let observed = self.observed(context, target);
                (observed.map(|observed| &observed.snapshot), None)
            }
        };
        match snapshot.filter(|snapshot| {
            snapshot.controller.cluster == context
                && snapshot.controller.uid.as_ref() == Some(&target.uid)
                && workload == expected
        }) {
            Some(snapshot) => ready(snapshot.clone()),
            None => self.unexpected(
                "recovery snapshot",
                &serde_json::json!({"target": target, "workload": workload}),
            ),
        }
    }

    pub fn report(&self, context: &str, request: &RecoveryRequest) -> Read<RecoveryReport> {
        let node = self.node();
        if node.is_none()
            && let Some(observed) = self.observed(context, &request.target)
            && observed.snapshot == request.snapshot
        {
            return ready(observed.report.clone());
        }
        // The client sets the time of the submission and the operation an earlier report found.
        let expected =
            node.and_then(|node| node.followed.clone())
                .map(|followed| RecoveryRequest {
                    submitted_at: request.submitted_at.clone(),
                    request_token: request.request_token.clone(),
                    ..followed
                });
        let report = node.and_then(|node| node.report.as_ref());
        match report.filter(|report| {
            expected.as_ref() == Some(request) && report.controller.cluster == context
        }) {
            Some(report) => ready(report.clone()),
            None => self.unexpected("recovery report", &serde_json::to_value(request).unwrap()),
        }
    }
}

fn joined(path: &str, event: &str) -> String {
    if path.is_empty() {
        event.into()
    } else {
        format!("{path}/{event}")
    }
}
