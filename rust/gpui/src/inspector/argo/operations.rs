//! One Rust-owned, single-use review per selected Application.
use super::super::{Inspector, detail::Detail, recovery::Subject, request::InFlight};
use super::observed;
use gpui_kit::{Context, Task, Window};
use kubecove_lib::models::{
    AppError, ArgoActiveOperation, ArgoApplicationInspector, ArgoOperationConfirmation,
    ArgoOperationPreflight, ArgoOperationRequest, ArgoRecordedSync, DeliveryObjectRef,
};
use std::rc::Rc;

/// One review's lifecycle. Each step carries what it needs, and a step that runs a
/// read owns it, so leaving the step cancels the read.
#[derive(Default)]
pub(super) enum Phase {
    #[default]
    Idle,
    /// Reads the Application and the preflight for `action`.
    Checking {
        action: String,
        _read: InFlight,
    },
    Review(Box<Reviewed>),
    Submitting(Submission),
    /// Retry reviews `retry` again. `outcome` tells whether the request was sent.
    Failed {
        outcome: &'static str,
        message: String,
        retry: Box<ArgoOperationRequest>,
    },
}
/// The check failed, so the operation was never sent.
const NOT_SUBMITTED: &str = "Nothing was submitted.";
/// The request was sent and the answer says that it was not accepted.
pub(super) const REFUSED: &str = "The operation was refused.";

impl Phase {
    /// The action whose operation is in flight, which disables the operation buttons
    /// and spins the one that started it.
    pub(super) fn in_flight(&self) -> Option<&str> {
        match self {
            Phase::Checking { action, .. } => Some(action),
            Phase::Submitting(submission) => Some(&submission.action),
            Phase::Idle | Phase::Review(_) | Phase::Failed { .. } => None,
        }
    }
}

/// What the backend read from the live Application for this review.
pub(super) enum Evidence {
    /// The request's own settings are all there is to review.
    Settings,
    RecordedSync(Box<ArgoRecordedSync>),
    ActiveOperation(ArgoActiveOperation),
    ResourceAction,
}

/// An allowed preflight, parsed once when it arrives.
pub(super) struct Reviewed {
    pub(super) session_id: String,
    /// The canonical request the backend reviewed. The panel shows it and the
    /// outcome observer watches it.
    pub(super) request: ArgoOperationRequest,
    pub(super) action: String,
    pub(super) transport: String,
    /// The Application as it was before the operation, which tells the observer
    /// whether Argo CD has acted on it since.
    pub(super) baseline: ArgoApplicationInspector,
    /// The request the user asked for, which a refused submission retries.
    pub(super) asked: ArgoOperationRequest,
    pub(super) evidence: Evidence,
    /// Every option a sync runs with, the Application's own included.
    pub(super) sync_options: Option<Vec<String>>,
    /// What the recovery panel observes afterwards. `None` for a refresh.
    pub(super) subject: Option<Subject>,
    /// Why the state before the operation could not be read. The user confirms again without it.
    pub(super) unobserved: Option<AppError>,
}

impl Reviewed {
    /// The review, or why this operation is not available.
    fn new(
        review: ArgoOperationPreflight,
        baseline: ArgoApplicationInspector,
        asked: ArgoOperationRequest,
        origin: Option<DeliveryObjectRef>,
        epoch: u64,
    ) -> Result<Self, String> {
        let (true, Some(session_id), Some(request)) =
            (review.allowed, review.session_id, review.reviewed_request)
        else {
            return Err(review
                .reason
                .unwrap_or_else(|| "Operation unavailable".into()));
        };
        // Nobody may confirm a retry or a termination without seeing what it acts on.
        let evidence = match asked.action.as_str() {
            "retry" => Evidence::RecordedSync(Box::new(review.recorded_sync.ok_or(
                "The recorded sync settings are missing from the review, so it cannot be confirmed.",
            )?)),
            "terminate" => Evidence::ActiveOperation(review.active_operation.ok_or(
                "The running operation is missing from the review, so it cannot be confirmed.",
            )?),
            "resourceAction" => Evidence::ResourceAction,
            _ => Evidence::Settings,
        };
        let subject = observed::subject(&request, &evidence, &baseline, origin, epoch)?;
        Ok(Self {
            session_id,
            request,
            action: review.action,
            transport: review.transport,
            baseline,
            asked,
            evidence,
            sync_options: review.sync_options,
            subject,
            unobserved: None,
        })
    }
}

/// A confirmed review whose submission runs. Closing the detail moves it to
/// `ArgoState::submissions`, so an accepted outcome is still observed.
pub(super) struct Submission {
    pub(super) id: Rc<()>,
    /// The Application's outcome key. A kept submission keeps a reopened detail
    /// from starting a second operation on it.
    pub(super) application: String,
    action: String,
    _read: InFlight,
}

impl Submission {
    pub(super) fn new(id: Rc<()>, application: String, action: String, task: Task<()>) -> Self {
        Self {
            id,
            application,
            action,
            _read: task.into(),
        }
    }
}

impl Inspector {
    /// Moves a submission in flight out of the tab that is about to close or reload,
    /// so its outcome still reaches the observer.
    pub(in crate::inspector) fn keep_argo_submission(&mut self) {
        if let Detail::Ready(detail) = &mut self.detail
            && let Some(argo) = detail.argo.as_mut()
            && matches!(argo.operation, Phase::Submitting(_))
            && let Phase::Submitting(submission) = std::mem::take(&mut argo.operation)
        {
            self.argo.submissions.push(submission);
        }
    }

    /// A request for `action` on the open Application, without settings of its own.
    pub(super) fn argo_request(&self, action: &str) -> Option<ArgoOperationRequest> {
        let Detail::Ready(detail) = &self.detail else {
            return None;
        };
        let snapshot = detail.argo.as_ref()?.inspector.as_ref()?;
        Some(ArgoOperationRequest {
            kubeconfig_env_var: self.argo_source_key().map(str::to_owned),
            connection_id: (snapshot.transport == "connected")
                .then(|| self.argo_detail_connection_id())
                .flatten(),
            transport: snapshot.transport.clone(),
            application: snapshot.application.clone(),
            action: action.to_owned(),
            resource_version: snapshot.application.resource_version.clone(),
            cluster_context: snapshot.application.context.clone(),
            ..Default::default()
        })
    }

    pub(super) fn review_argo_operation(
        &mut self,
        label: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let action = match label {
            "Refresh" => "refresh",
            "Hard refresh" => "hardRefresh",
            "Sync" | "Advanced Sync" => "sync",
            "Rollback" => "rollback",
            _ => return,
        };
        let Some(request) = self.argo_request(action) else {
            return;
        };
        if let Detail::Ready(d) = &self.detail
            && let Some(snapshot) = d.argo.as_ref().and_then(|s| s.inspector.as_ref())
            && self.argo_operation_busy(&snapshot.application)
        {
            return;
        }
        let Detail::Ready(detail) = &mut self.detail else {
            return;
        };
        let Some(state) = detail.argo.as_mut() else {
            return;
        };
        if state.operation.in_flight().is_some() {
            return;
        }
        let Some(snapshot) = &state.inspector else {
            return;
        };
        let advanced = label == "Advanced Sync";
        if advanced && state.options.name.read(cx).value().as_str() != snapshot.application.name {
            return;
        }
        let request = ArgoOperationRequest {
            history_id: if action == "rollback" {
                state
                    .options
                    .history
                    .or_else(|| snapshot.history.iter().skip(1).find_map(|h| h.id))
            } else {
                None
            },
            // Rust refuses one revision for several sources, which Argo CD would ignore.
            revision: (advanced && !state.multi_source())
                .then(|| state.options.revision.read(cx).value().trim().to_owned())
                .filter(|s| !s.is_empty()),
            prune: if advanced {
                Some(state.options.prune.unwrap_or(false))
            } else if action == "sync" {
                Some(
                    serde_yaml::from_str::<serde_json::Value>(&detail.data.yaml)
                        .ok()
                        .and_then(|v| {
                            v.pointer("/spec/syncPolicy/automated/prune")
                                .and_then(|v| v.as_bool())
                        })
                        .unwrap_or(false),
                )
            } else {
                None
            },
            dry_run: (action == "sync").then_some(advanced && state.options.dry_run),
            replace: (action == "sync").then_some(advanced && state.options.replace),
            ..request
        };
        state.refresh_options = false;
        state.options.open = false;
        state.options.confirming = false;
        self.start_argo_review(request, window, cx);
    }
    pub(super) fn retry_argo_operation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.argo_tab_state() else {
            return;
        };
        let Phase::Failed { retry, .. } = &state.operation else {
            return;
        };
        let request = ArgoOperationRequest::clone(retry);
        self.start_argo_review(request, window, cx);
    }
    pub(super) fn start_argo_review(
        &mut self,
        request: ArgoOperationRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let backend = self.backend.clone();
        let Some(state) = self.argo_tab_state() else {
            return;
        };
        if state.inspector.as_ref().is_none_or(|s| {
            let app = &s.application;
            app.context != request.application.context
                || app.workspace_id != request.application.workspace_id
                || app.namespace != request.application.namespace
                || app.name != request.application.name
                || app.uid != request.application.uid
        }) {
            return;
        }
        let action = request.action.clone();
        let retry = request.clone();
        let read = async move {
            let before = backend
                .inspect_argo(crate::backend::ArgoInspection {
                    application: request.application.clone(),
                    connection_id: request.connection_id.clone(),
                    source: request.kubeconfig_env_var.clone(),
                })
                .await?;
            if request.application.uid.is_some()
                && request.application.uid != before.application.uid
            {
                return Err(AppError::new(
                    "Application was replaced. Reload before reviewing.",
                    kubecove_lib::models::AppErrorKind::ArgoConnection,
                ));
            }
            // An operation started elsewhere is not in this client's outcomes, and the
            // Kubernetes transport would patch over it, so the fresh read decides. Only
            // termination is for an Application with an operation in progress.
            let refusal = if request.action == "terminate" {
                (!super::outcomes::operation_active(&before))
                    .then_some("No operation is running on this Application.")
            } else {
                super::outcomes::operation_pending(&before).then_some(
                    "This Application already has an operation in progress. Wait for it to finish.",
                )
            };
            if let Some(refusal) = refusal {
                return Err(AppError::new(
                    refusal,
                    kubecove_lib::models::AppErrorKind::ArgoConnection,
                ));
            }
            // Review the Application as it is now, keeping the scope the user chose,
            // so a newer resourceVersion does not fail every submission and retry.
            let mut request = request;
            request.application = kubecove_lib::models::ArgoApplicationRef {
                context: request.application.context.take(),
                workspace_id: request.application.workspace_id.take(),
                ..before.application.clone()
            };
            request.resource_version = before.application.resource_version.clone();
            let review = backend.preflight_argo(request).await?;
            Ok((before, review))
        };
        // Replacing the step cancels an earlier check, and closing the detail drops it,
        // so a running check always belongs to the open review.
        let check = cx.spawn_in(window, async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                let epoch = this.recovery_epoch();
                let origin = this.recovery_origin();
                let Some(state) = this.argo_tab_state() else {
                    return;
                };
                let reviewed =
                    result
                        .map_err(|error| error.message)
                        .and_then(|(baseline, review)| {
                            Reviewed::new(review, baseline, retry.clone(), origin, epoch)
                        });
                state.operation = match reviewed {
                    Ok(reviewed) => Phase::Review(Box::new(reviewed)),
                    Err(message) => Phase::Failed {
                        outcome: NOT_SUBMITTED,
                        message,
                        retry: Box::new(retry),
                    },
                };
                cx.notify();
            });
        });
        state.operation = Phase::Checking {
            action,
            _read: check.into(),
        };
        cx.notify();
    }
    pub(super) fn cancel_argo_review(&mut self, cx: &mut Context<Self>) {
        if let Some(state) = self.argo_tab_state() {
            if matches!(state.operation, Phase::Submitting(_)) {
                return;
            }
            state.operation = Phase::Idle;
            cx.notify();
        }
    }
    pub(super) fn confirm_argo_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.argo_tab_state() else {
            return;
        };
        if !matches!(state.operation, Phase::Review(_)) {
            return;
        }
        // Take the review before issuing a request. A failed submission cannot replay it.
        let Phase::Review(mut review) = std::mem::take(&mut state.operation) else {
            return;
        };
        if let Some(subject) = review.subject.take() {
            self.submit_observed_argo(review, subject, window, cx);
            return;
        }
        let Reviewed {
            session_id,
            request,
            baseline,
            asked,
            ..
        } = *review;
        let id = Rc::new(());
        let current = id.clone();
        let action = asked.action.clone();
        let application = super::outcomes::key(&request.application);
        let read = self.backend.run_argo(ArgoOperationConfirmation {
            confirmation: session_id.clone(),
            session_id,
        });
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                let accepted = result.as_ref().is_ok_and(|r| r.accepted);
                let unconfirmed = result.as_ref().is_err_and(observed::unconfirmed);
                let message = match result {
                    Ok(result) => result.message,
                    Err(error) => error.message,
                };
                // A closed or reopened detail has no matching review to update. Its
                // result goes to the workspace outcomes instead, as the web tracker does.
                let shown = if let Some(state) = this.argo_tab_state()
                    && matches!(&state.operation, Phase::Submitting(s) if Rc::ptr_eq(&s.id, &current))
                {
                    state.operation = if accepted || unconfirmed {
                        Phase::Idle
                    } else {
                        Phase::Failed {
                            outcome: REFUSED,
                            message: message.clone(),
                            retry: Box::new(asked),
                        }
                    };
                    true
                } else {
                    false
                };
                // The submission has finished, so a closed detail's entry is done too.
                this.argo.submissions
                    .retain(|submission| !Rc::ptr_eq(&submission.id, &current));
                if accepted || unconfirmed {
                    // The panel of an earlier operation would read as this one's result.
                    if let Some(key) = observed::recovery_key(&request.application) {
                        this.forget_recovery(&key);
                    }
                }
                if accepted {
                    this.observe_argo_operation(request, baseline, cx);
                } else if unconfirmed {
                    this.observe_lost_refresh(request, baseline, message, cx);
                } else if !shown {
                    this.record_argo_outcome(request, baseline, format!("{REFUSED} {message}"));
                }
                cx.notify();
            });
        });
        if let Some(state) = self.argo_tab_state() {
            state.operation = Phase::Submitting(Submission::new(id, application, action, task));
        }
        cx.notify();
    }
}
