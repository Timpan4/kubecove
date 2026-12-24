//! Reviewed Flux operations, exported from `tauri-dev-mock-flux-operations.ts`, with that mock's
//! own script: what the object allows, what the next submission meets and what the controller did.
use super::*;
use kubecove_lib::models::{
    FluxOperationConfirmation, FluxOperationPreview, FluxOperationRequest, FluxOperationResult,
    FluxOperationState, FluxOperationTarget, FluxSubmission, RecoveryAction, RecoveryReport,
    RecoveryRequest, RecoverySnapshot, RecoveryTarget,
};

#[derive(Default, Deserialize)]
pub struct FluxOperationsFixture {
    #[serde(default)]
    objects: Vec<FluxObject>,
    /// Answers to a submission, for any object and operation.
    accepted: Option<FluxOperationResult>,
    unconfirmed: Option<FluxOperationResult>,
    #[serde(skip)]
    script: Mutex<Script>,
}

#[derive(Deserialize)]
struct FluxObject {
    active: FluxOperationState,
    suspended: FluxOperationState,
    denied: FluxOperationState,
    /// Absent for an object without operations.
    snapshot: Option<RecoverySnapshot>,
    operations: Vec<Operation>,
}

#[derive(Deserialize)]
struct Operation {
    /// Whether the object is suspended when the operation is reviewed.
    suspended: bool,
    preview: FluxOperationPreview,
    changed: AppError,
    refused: AppError,
    reports: Reports,
}

#[derive(Deserialize)]
struct Reports {
    offline: RecoveryReport,
    handled: RecoveryReport,
    superseded: RecoveryReport,
    /// The answer to the submission was lost, and no controller handled it since.
    lost: RecoveryReport,
}

#[derive(Default)]
struct Script {
    /// A scenario configured the object, so its details report a UID.
    configured: bool,
    suspended: bool,
    denied: bool,
    controller: Controller,
    refusal: Option<Refusal>,
    lose_answer: bool,
    no_baseline: bool,
    lost: bool,
    submissions: u64,
    reviews: u64,
    pending: Option<FluxOperationPreview>,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Controller {
    Offline,
    #[default]
    Handled,
    Superseded,
}

#[derive(Clone, Copy)]
enum Refusal {
    Changed,
    Denied,
}

fn answer<T: Send + 'static>(result: Result<T, AppError>) -> Read<T> {
    Box::pin(async move { result })
}

fn missing(what: &str) -> AppError {
    AppError::new(
        format!("No exported Flux operation: {what}"),
        AppErrorKind::NotFound,
    )
}

// The visual and frame harnesses share the fixture but run no scenarios.
#[allow(dead_code)]
impl FluxOperationsFixture {
    /// `configureFluxOperations` of the web mock.
    pub fn configure(&self, state: &str) {
        let mut script = self.script.lock().unwrap();
        match state {
            "base" | "active" | "suspended" | "denied" => {
                *script = Script {
                    configured: state != "base",
                    suspended: state == "suspended",
                    denied: state == "denied",
                    controller: if state == "base" {
                        Controller::Handled
                    } else {
                        Controller::Offline
                    },
                    reviews: script.reviews,
                    ..Default::default()
                }
            }
            "changed-after-review" => script.refusal = Some(Refusal::Changed),
            "denied-after-review" => script.refusal = Some(Refusal::Denied),
            "lost-answer" => script.lose_answer = true,
            "no-baseline" => script.no_baseline = true,
            "handled" | "superseded" => {
                script.controller = if state == "handled" {
                    Controller::Handled
                } else {
                    Controller::Superseded
                };
                script.lost = false;
            }
            other => panic!("unknown Flux operation state {other}"),
        }
    }

    pub fn submissions(&self) -> u64 {
        self.script.lock().unwrap().submissions
    }
}

impl FluxOperationsFixture {
    /// Adds the UID that a details read reports for a configured object.
    pub(super) fn identify(&self, read: Read<ResourceDetailsFull>) -> Read<ResourceDetailsFull> {
        if !self.script.lock().unwrap().configured {
            return read;
        }
        Box::pin(async move {
            let mut details = read.await?;
            let version = details.summary.api_version.as_deref().unwrap_or_default();
            if version.contains(".toolkit.fluxcd.io/") && details.summary.namespace.is_some() {
                let mut fields = details.summary.into_fields();
                let kind = fields.kind.to_lowercase();
                fields.uid = Some(format!("mock-uid-flux-{kind}-{}", fields.name));
                details.summary = fields.into();
            }
            Ok(details)
        })
    }

    fn object(&self, kind: &str, namespace: &str, name: &str) -> Result<&FluxObject, AppError> {
        self.objects
            .iter()
            .find(|object| {
                let target = &object.active.target;
                target.kind == kind && target.namespace == namespace && target.name == name
            })
            .ok_or_else(|| missing(&format!("{kind} {namespace}/{name}")))
    }

    pub(super) fn state(&self, target: FluxOperationTarget) -> Read<FluxOperationState> {
        let script = self.script.lock().unwrap();
        answer(
            self.object(&target.kind, &target.namespace, &target.name)
                .map(|object| {
                    let state = if script.denied {
                        &object.denied
                    } else if script.suspended {
                        &object.suspended
                    } else {
                        &object.active
                    };
                    FluxOperationState {
                        target: target.clone(),
                        ..state.clone()
                    }
                }),
        )
    }

    pub(super) fn preview(&self, request: FluxOperationRequest) -> Read<FluxOperationPreview> {
        let target = &request.target;
        let mut script = self.script.lock().unwrap();
        let found = self
            .object(&target.kind, &target.namespace, &target.name)
            .and_then(|object| {
                object
                    .operations
                    .iter()
                    .find(|item| {
                        item.preview.operation == request.operation
                            && item.suspended == script.suspended
                    })
                    .ok_or_else(|| missing(&format!("{:?}", request.operation)))
            });
        answer(found.map(|item| {
            script.reviews += 1;
            let mut preview = item.preview.clone();
            preview.review_id = format!("fixture-flux-review-{}", script.reviews);
            // The review names the UID the client opened. A list row and the details can differ.
            preview.target.clone_from(target);
            preview.observation.target.uid.clone_from(&target.uid);
            // A new review replaces the last one, as in Rust.
            script.pending = Some(preview.clone());
            preview
        }))
    }

    pub(super) fn execute(
        &self,
        confirmation: &FluxOperationConfirmation,
    ) -> Read<FluxOperationResult> {
        answer(self.submit(confirmation))
    }

    fn submit(
        &self,
        confirmation: &FluxOperationConfirmation,
    ) -> Result<FluxOperationResult, AppError> {
        use kubecove_lib::models::FluxOperationKind::{Resume, Suspend};
        let mut script = self.script.lock().unwrap();
        let review = script
            .pending
            .take()
            .filter(|review| review.review_id == confirmation.review_id)
            .ok_or_else(|| {
                AppError::new(
                    "Nothing was written. Flux operation review is missing, superseded, or already used",
                    AppErrorKind::ConfirmationRequired,
                )
            })?;
        if let Some(refusal) = script.refusal.take() {
            let target = &review.target;
            let object = self.object(&target.kind, &target.namespace, &target.name)?;
            let item = object
                .operations
                .iter()
                .find(|item| item.preview.operation == review.operation)
                .ok_or_else(|| missing("refusal"))?;
            return Err(match refusal {
                Refusal::Changed => item.changed.clone(),
                Refusal::Denied => {
                    script.denied = true;
                    item.refused.clone()
                }
            });
        }
        script.submissions += 1;
        let submission = if std::mem::take(&mut script.lose_answer) {
            script.lost = true;
            FluxSubmission::Unconfirmed
        } else {
            match review.operation {
                Suspend => script.suspended = true,
                Resume => script.suspended = false,
                _ => {}
            }
            FluxSubmission::Accepted
        };
        let sample = match submission {
            FluxSubmission::Accepted => &self.accepted,
            FluxSubmission::Unconfirmed => &self.unconfirmed,
        };
        let sample = sample.clone().ok_or_else(|| missing("result"))?;
        Ok(FluxOperationResult {
            target: review.target,
            operation: review.operation,
            observation: review.observation,
            ..sample
        })
    }

    pub(super) fn snapshot(&self, target: &RecoveryTarget) -> Read<RecoverySnapshot> {
        if self.script.lock().unwrap().no_baseline {
            return answer(Err(AppError::new(
                "Kubernetes denied list pods.",
                AppErrorKind::Forbidden,
            )));
        }
        answer(
            self.object(&target.kind, &target.namespace, &target.name)
                .and_then(|object| object.snapshot.clone().ok_or_else(|| missing("snapshot"))),
        )
    }

    pub(super) fn report(&self, request: &RecoveryRequest) -> Read<RecoveryReport> {
        let script = self.script.lock().unwrap();
        let target = &request.target;
        answer(
            self.object(&target.kind, &target.namespace, &target.name)
                .and_then(|object| {
                    let action: RecoveryAction = request.action;
                    let item = object
                        .operations
                        .iter()
                        .find(|item| item.preview.observation.action == action)
                        .ok_or_else(|| missing(&format!("report of {action:?}")))?;
                    let reports = &item.reports;
                    Ok(match script.controller {
                        _ if script.lost => &reports.lost,
                        Controller::Offline => &reports.offline,
                        Controller::Handled => &reports.handled,
                        Controller::Superseded => &reports.superseded,
                    }
                    .clone())
                }),
        )
    }
}

/// The `Backend` methods of `Fixture` that these operations answer.
macro_rules! fixture {
    () => {
        fn flux_operation_state(
            &self,
            request: kubecove_lib::models::FluxOperationStateRequest,
        ) -> Read<kubecove_lib::models::FluxOperationState> {
            self.flux_operations.state(request.target)
        }
        fn preview_flux_operation(
            &self,
            request: kubecove_lib::models::FluxOperationRequest,
        ) -> Read<kubecove_lib::models::FluxOperationPreview> {
            self.flux_operations.preview(request)
        }
        fn execute_flux_operation(
            &self,
            confirmation: kubecove_lib::models::FluxOperationConfirmation,
        ) -> Read<kubecove_lib::models::FluxOperationResult> {
            self.flux_operations.execute(&confirmation)
        }
    };
}
pub(super) use fixture;
