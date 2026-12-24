//! Failure modes: a second write after a lost answer, a termination of an operation that already
//! ended or was replaced, an action Argo CD withdrew, a result that is lost with its detail, and a
//! recovery that is about another workload than the one the user came from.
use super::argo::{connect, open_argo, scroll, step};
use super::*;
use gpui_kit::AnyWindowHandle;
use kubecove_lib::models::{
    ArgoActiveOperation, ArgoOperationPreflight, ArgoRecordedSync, DeliveryObjectRef,
    DeliveryTrace, RecoveryAction, RecoveryReport, RecoveryRequest, RecoverySnapshot,
    RecoveryTarget,
};
use serde_json::Value;
use std::sync::atomic::AtomicUsize;

const RETRY: &str = "argo-operation:Retry recorded sync";
const TERMINATE: &str = "argo-operation:Terminate operation";
const SYNC: &str = "argo-operation:Sync";
const REFRESH: &str = "argo-operation:Refresh";
const COMMIT: &str = "9b7e4d2c81f05a3e6d9c2b1a0f8e7d6c5b4a3921";
const WAITING: &str = "Waiting to see whether Argo CD stored the operation.";

#[derive(Default)]
pub struct RecoveryControls {
    /// `status.operationState` of the next inspections.
    pub operation: Mutex<Option<Value>>,
    /// How the next submissions fail, before `ArgoControls::accept` is asked.
    pub failure: Mutex<Option<AppError>>,
    pub actions: Mutex<Vec<Value>>,
    /// Leaves the recorded sync and the running operation out of the review.
    withhold_evidence: AtomicBool,
    pub snapshot_fail: AtomicBool,
    /// Reports do not show the submitted request.
    pub lost: AtomicBool,
    /// `None` answers `inProgress`.
    verdict: Mutex<Option<&'static str>>,
    reports: Mutex<Vec<RecoveryRequest>>,
    snapshots: AtomicUsize,
    /// The workload each snapshot was asked for.
    workloads: Mutex<Vec<Option<DeliveryObjectRef>>>,
    /// What the Delivery section reads.
    pub trace: Mutex<Option<DeliveryTrace>>,
}

impl RecoveryControls {
    pub fn evidence(&self, action: &str) -> ArgoOperationPreflight {
        if self.withhold_evidence.load(Ordering::SeqCst) {
            return Default::default();
        }
        ArgoOperationPreflight {
            recorded_sync: (action == "retry").then(|| ArgoRecordedSync {
                started_at: "2026-06-29T09:12:00Z".into(),
                phase: "Failed".into(),
                revision: Some(COMMIT.into()),
                prune: true,
                sync_options: vec!["CreateNamespace=true".into()],
                ..Default::default()
            }),
            active_operation: (action == "terminate").then(|| ArgoActiveOperation {
                started_at: "2026-06-29T09:58:00Z".into(),
                phase: "Running".into(),
                initiated_by: Some("alex".into()),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    pub fn snapshot(
        &self,
        cluster: String,
        target: RecoveryTarget,
        workload: Option<DeliveryObjectRef>,
    ) -> Read<RecoverySnapshot> {
        self.snapshots.fetch_add(1, Ordering::SeqCst);
        self.workloads.lock().unwrap().push(workload);
        let fail = self.snapshot_fail.load(Ordering::SeqCst);
        Box::pin(async move {
            if fail {
                return Err(AppError::new(
                    "Fixture baseline unavailable",
                    AppErrorKind::Forbidden,
                ));
            }
            Ok(serde_json::from_value(json!({
                "readAt": "2026-06-29T10:00:00Z",
                "provider": "argo",
                "controller": controller(cluster, &target),
                "resourceVersion": "42",
                "operation": {},
                "appliedRevisions": [],
                "workloads": [],
                "gaps": [],
            }))
            .unwrap())
        })
    }

    pub fn report(&self, request: RecoveryRequest) -> Read<RecoveryReport> {
        let verdict = self.verdict.lock().unwrap().unwrap_or("inProgress");
        let lost = self.lost.load(Ordering::SeqCst);
        let stored = if lost { "unknown" } else { "confirmed" };
        let state = match verdict {
            _ if lost => "unknown",
            "inProgress" => "waiting",
            _ => "confirmed",
        };
        // A resource action leaves no trace on its Application.
        let (accepted, workload) = if request.action == RecoveryAction::ArgoResourceAction {
            ("notApplicable", stored)
        } else {
            (stored, state)
        };
        let workload = if verdict == "notRecovered" {
            "failed"
        } else {
            workload
        };
        let report = json!({
            "readAt": "2026-06-29T10:01:00Z",
            "controller": request.snapshot.controller,
            "verdict": verdict,
            "summary": format!("Fixture reports {verdict}."),
            "stages": [
                {"kind": "accepted", "state": accepted, "message": "Fixture stage.", "evidence": [
                    {"basis": "controllerReport", "object": request.snapshot.controller, "field": "status.operationState"},
                ]},
                {"kind": "finished", "state": state, "message": "Fixture stage.", "evidence": []},
                {"kind": "workload", "state": workload, "message": "Fixture stage.", "evidence": []},
            ],
            "workloads": [],
            "gaps": [],
        });
        self.reports.lock().unwrap().push(request);
        Box::pin(async move { Ok(serde_json::from_value(report).unwrap()) })
    }

    fn reads(&self) -> usize {
        self.reports.lock().unwrap().len()
    }
}

fn controller(cluster: String, target: &RecoveryTarget) -> DeliveryObjectRef {
    DeliveryObjectRef {
        cluster,
        api_version: Some(target.api_version.clone()),
        kind: target.kind.clone(),
        namespace: Some(target.namespace.clone()),
        name: target.name.clone(),
        uid: Some(target.uid.clone()),
    }
}

fn recorded(phase: &str, started_at: &str) -> Option<Value> {
    Some(json!({"phase": phase, "startedAt": started_at, "operation": {"sync": {"prune": true}}}))
}

fn failure(message: &str, kind: AppErrorKind) -> Option<AppError> {
    Some(AppError::new(message, kind))
}

/// The open Argo CD tab of an Application whose last operation is `operation`.
fn opened(cx: &mut TestAppContext, operation: Option<Value>) -> (Arc<Controlled>, AnyWindowHandle) {
    let backend = Arc::new(Controlled::default());
    backend.argo.accept.store(true, Ordering::SeqCst);
    *backend.argo.recovery.operation.lock().unwrap() = operation;
    let h = open_argo(cx, backend.clone());
    connect(cx, h);
    (backend, h)
}

fn click(cx: &mut TestAppContext, h: AnyWindowHandle, id: &str) {
    step(cx, h, |w, cx| {
        scroll::reveal(w, "detail-body", id, cx);
        w.click(id.to_owned(), cx);
    });
}

fn label(w: &mut gpui_kit::Window, id: &str) -> String {
    w.try_find(id.to_owned())
        .unwrap_or_else(|| panic!("no element {id}"))
        .label()
        .unwrap_or_default()
        .to_owned()
}

fn tick(cx: &mut TestAppContext) {
    cx.background_executor
        .advance_clock(std::time::Duration::from_secs(15));
    cx.run_until_parked();
}

fn reopen(cx: &mut TestAppContext, h: AnyWindowHandle) {
    step(cx, h, |w, cx| w.click("close-detail", cx));
    step(cx, h, |w, cx| {
        w.click("resource:Application:payments:payments-api:mock-dev", cx)
    });
    step(cx, h, |w, cx| w.click("show-argo", cx));
}

fn submitted(backend: &Controlled) -> usize {
    backend.argo.submitted.load(Ordering::SeqCst)
}

fn failed_sync() -> Option<Value> {
    recorded("Failed", "2026-06-29T09:12:00Z")
}

fn running_sync() -> Option<Value> {
    recorded("Running", "2026-06-29T09:58:00Z")
}

#[gpui_kit::test]
fn a_retry_reviews_the_recorded_settings_and_submits_once(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx, failed_sync());
    step(cx, h, |w, _| assert!(w.try_find(TERMINATE).is_none()));
    click(cx, h, RETRY);
    step(cx, h, |w, _| {
        assert_eq!(label(w, "argo-review-facts"), "Recorded sync settings");
        assert_eq!(label(w, "argo-review-fact:1"), "Result: Failed");
        assert_eq!(label(w, "argo-review-fact:3"), "Prune: Enabled");
        assert!(w.try_find("recovery-panel").is_none());
    });
    assert_eq!(submitted(&backend), 0);
    click(cx, h, "argo-review-confirm");
    assert_eq!(submitted(&backend), 1);
    {
        let reports = backend.argo.recovery.reports.lock().unwrap();
        let request = &reports[0];
        assert_eq!(request.action, RecoveryAction::ArgoRetry);
        assert_eq!(request.target.uid, "original");
        assert_eq!(request.intended_revisions, [COMMIT]);
    }
    step(cx, h, |w, _| {
        assert_eq!(label(w, "recovery-panel"), "In progress");
        assert!(label(w, "recovery-operation").starts_with("After Retry recorded sync, "));
    });
    *backend.argo.recovery.verdict.lock().unwrap() = Some("recovered");
    tick(cx);
    step(cx, h, |w, _| {
        assert_eq!(label(w, "recovery-panel"), "Recovered")
    });
    let reads = backend.argo.recovery.reads();
    tick(cx);
    assert_eq!(
        backend.argo.recovery.reads(),
        reads,
        "a settled report is read again"
    );
    assert_eq!(submitted(&backend), 1);
}

#[gpui_kit::test]
fn a_review_without_its_evidence_cannot_be_confirmed(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx, failed_sync());
    backend
        .argo
        .recovery
        .withhold_evidence
        .store(true, Ordering::SeqCst);
    click(cx, h, RETRY);
    step(cx, h, |w, _| {
        assert!(w.try_find("argo-review-confirm").is_none());
        assert!(label(w, "argo-operation-result").contains("recorded sync settings are missing"));
    });
}

#[gpui_kit::test]
fn only_termination_passes_the_operation_in_progress(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx, running_sync());
    step(cx, h, |w, _| assert!(w.try_find(RETRY).is_none()));
    click(cx, h, SYNC);
    step(cx, h, |w, _| {
        assert!(label(w, "argo-operation-result").contains("already has an operation in progress"));
    });
    assert!(backend.argo.reviews.lock().unwrap().is_empty());
    click(cx, h, TERMINATE);
    step(cx, h, |w, _| {
        assert_eq!(label(w, "argo-review-facts"), "Operation to terminate");
        assert_eq!(
            label(w, "argo-review-fact:0"),
            "Started: 2026-06-29T09:58:00Z"
        );
        assert!(label(w, "argo-review-note").contains("already applied may remain"));
    });
    *backend.argo.recovery.operation.lock().unwrap() = recorded("Failed", "2026-06-29T09:58:00Z");
    *backend.argo.recovery.verdict.lock().unwrap() = Some("completed");
    click(cx, h, "argo-review-confirm");
    step(cx, h, |w, _| {
        assert_eq!(label(w, "recovery-panel"), "Completed");
        // Argo CD records a terminated operation as failed. That is not a failed termination.
        assert!(label(w, "argo-outcome").contains("Argo CD ended the operation"));
        assert!(
            w.try_find(TERMINATE).is_none(),
            "nothing is left to terminate"
        );
    });
}

#[gpui_kit::test]
fn an_operation_that_succeeded_first_is_not_reported_as_terminated(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx, running_sync());
    click(cx, h, TERMINATE);
    *backend.argo.recovery.operation.lock().unwrap() =
        recorded("Succeeded", "2026-06-29T09:58:00Z");
    click(cx, h, "argo-review-confirm");
    step(cx, h, |w, _| {
        assert!(label(w, "argo-outcome").contains("succeeded before it was terminated"));
    });
}

#[gpui_kit::test]
fn a_lost_refresh_blocks_other_operations_across_a_reload(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx, failed_sync());
    *backend.argo.recovery.failure.lock().unwrap() = failure(
        "connection closed before an answer",
        AppErrorKind::Transport,
    );
    click(cx, h, REFRESH);
    click(cx, h, "argo-review-confirm");
    let reviews = || backend.argo.reviews.lock().unwrap().len();
    let reviewed = reviews();
    reopen(cx, h);
    step(cx, h, |w, _| {
        let outcome = label(w, "argo-outcome");
        assert!(outcome.contains(WAITING), "{outcome}");
        assert!(outcome.contains("connection closed"), "{outcome}");
    });
    // A read by hand can start before the refresh must have arrived.
    click(cx, h, "argo-state-retry");
    click(cx, h, REFRESH);
    click(cx, h, SYNC);
    assert_eq!(reviews(), reviewed);
    tick(cx);
    step(cx, h, |w, _| {
        assert!(label(w, "argo-outcome").contains("reports no new operation"));
    });
    click(cx, h, REFRESH);
    assert_eq!(reviews(), reviewed + 1);
    assert_eq!(submitted(&backend), 1);
}

#[gpui_kit::test]
fn reads_that_stopped_say_so_and_start_again_by_hand(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx, failed_sync());
    click(cx, h, RETRY);
    click(cx, h, "argo-review-confirm");
    step(cx, h, |w, _| {
        assert!(w.try_find("recovery-stopped").is_none())
    });
    for _ in 0..120 {
        tick(cx);
    }
    let reads = backend.argo.recovery.reads();
    tick(cx);
    assert_eq!(backend.argo.recovery.reads(), reads);
    step(cx, h, |w, _| {
        assert_eq!(
            label(w, "recovery-stopped"),
            "KubeCove stopped checking. Use Check again to read the current state."
        );
    });
    click(cx, h, "recovery-refresh");
    assert_eq!(backend.argo.recovery.reads(), reads + 1);
    step(cx, h, |w, _| {
        assert!(w.try_find("recovery-stopped").is_none())
    });
}

#[gpui_kit::test]
fn a_stale_termination_writes_nothing(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx, running_sync());
    let operation = &backend.argo.recovery.operation;
    // The operation ended while the tab still shows it running.
    *operation.lock().unwrap() = recorded("Succeeded", "2026-06-29T09:58:00Z");
    click(cx, h, TERMINATE);
    step(cx, h, |w, _| {
        assert!(label(w, "argo-operation-result").contains("No operation is running"));
        assert!(w.try_find("argo-review-confirm").is_none());
    });
    assert!(backend.argo.reviews.lock().unwrap().is_empty());
    // Another operation replaced it after the review.
    *operation.lock().unwrap() = running_sync();
    click(cx, h, "argo-operation-retry");
    *backend.argo.recovery.failure.lock().unwrap() = failure(
        "another Argo CD operation replaced the one you reviewed",
        AppErrorKind::ArgoOperationUnavailable,
    );
    click(cx, h, "argo-review-confirm");
    step(cx, h, |w, _| {
        assert!(label(w, "argo-operation-result").contains("replaced the one you reviewed"));
        assert!(
            w.try_find("recovery-panel").is_none(),
            "a refusal is not observed"
        );
    });
    tick(cx);
    assert_eq!(submitted(&backend), 1);
    assert_eq!(backend.argo.recovery.reads(), 0);
}

#[gpui_kit::test]
fn a_withdrawn_resource_action_is_refused(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    backend.argo.lazy.store(true, Ordering::SeqCst);
    *backend.argo.recovery.actions.lock().unwrap() = vec![
        json!({"name": "restart", "displayName": "Restart", "disabled": true}),
        json!({"name": "scale", "displayName": "Scale", "params": [{"name": "replicas", "default": "1"}]}),
    ];
    let h = open_argo(cx, backend.clone());
    connect(cx, h);
    click(cx, h, "argo-change:apps:deployment:payments:same-name");
    step(cx, h, |w, _| {
        assert_eq!(
            w.find("argo-resource-action:Restart").description(),
            Some("disabled")
        );
        assert!(label(w, "argo-resource-action-reason:Restart").contains("disabled"));
    });
    click(cx, h, "argo-resource-action:Restart");
    assert!(backend.argo.reviews.lock().unwrap().is_empty());
    click(cx, h, "argo-resource-action:Scale");
    {
        let reviews = backend.argo.reviews.lock().unwrap();
        let request = reviews.last().expect("the action is reviewed");
        assert_eq!(request.action, "resourceAction");
        assert_eq!(request.resource_action.as_deref(), Some("scale"));
        assert_eq!(
            request.resource_action_parameters,
            Some(json!({"replicas": "1"}))
        );
        assert_eq!(request.resources.len(), 1);
        assert_eq!(request.resources[0].kind.as_deref(), Some("Deployment"));
        assert!(request.resources[0].live_state.is_none());
    }
    *backend.argo.recovery.failure.lock().unwrap() = failure(
        "resource action is not reported by Argo CD",
        AppErrorKind::ArgoOperationUnavailable,
    );
    click(cx, h, "argo-review-confirm");
    step(cx, h, |w, _| {
        assert!(label(w, "argo-operation-result").contains("not reported by Argo CD"));
        assert!(w.try_find("recovery-panel").is_none());
    });
}

#[gpui_kit::test]
fn resource_actions_need_a_connected_server(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    backend.argo.lazy.store(true, Ordering::SeqCst);
    let h = open_argo(cx, backend);
    click(cx, h, "argo-change:apps:deployment:payments:same-name");
    step(cx, h, |w, _| {
        let text = label(w, "argo-resource-actions-text");
        assert!(text.contains("need a connected Argo CD profile"), "{text}");
    });
}

#[gpui_kit::test]
fn an_ambiguous_submission_is_observed_and_never_repeated(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx, failed_sync());
    let recovery = &backend.argo.recovery;
    recovery.lost.store(true, Ordering::SeqCst);
    *recovery.failure.lock().unwrap() = failure(
        "connection closed before an answer",
        AppErrorKind::Transport,
    );
    click(cx, h, RETRY);
    click(cx, h, "argo-review-confirm");
    step(cx, h, |w, _| {
        assert_eq!(label(w, "recovery-panel"), "Unconfirmed");
        assert!(label(w, "recovery-unconfirmed").contains("connection closed"));
        assert_eq!(label(w, "recovery-refresh"), "Retry state refresh");
        assert!(w.try_find("argo-operation-retry").is_none());
        // The first report started before the request must have arrived.
        assert_eq!(label(w, "recovery-waiting"), WAITING);
        assert_eq!(w.find(RETRY).description(), Some("disabled"));
    });
    assert_eq!(recovery.reads(), 1);
    // So did a refresh by hand.
    click(cx, h, "recovery-refresh");
    step(cx, h, |w, _| {
        assert_eq!(w.find(RETRY).description(), Some("disabled"));
        assert!(w.try_find("argo-outcome").is_none());
    });
    tick(cx);
    assert_eq!(recovery.reads(), 3);
    step(cx, h, |w, _| {
        assert_eq!(label(w, "recovery-panel"), "Unconfirmed");
        assert!(w.try_find("recovery-waiting").is_none());
        assert_eq!(w.find(RETRY).description(), Some("enabled"));
    });
    click(cx, h, "recovery-refresh");
    step(cx, h, |w, _| {
        assert!(label(w, "argo-outcome").contains("reports no new operation"));
        assert_eq!(label(w, "recovery-panel"), "Unconfirmed");
    });
    // An operation that started since can be someone else's.
    *recovery.operation.lock().unwrap() = recorded("Succeeded", "2026-06-29T10:00:05Z");
    click(cx, h, "recovery-refresh");
    step(cx, h, |w, _| {
        assert!(label(w, "argo-outcome").contains("cannot tell whether it is this one"));
        assert_eq!(label(w, "recovery-panel"), "Unconfirmed");
    });
    assert_eq!(submitted(&backend), 1);
}

#[gpui_kit::test]
fn an_operation_that_can_be_the_lost_one_can_still_be_ended(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx, failed_sync());
    let recovery = &backend.argo.recovery;
    recovery.lost.store(true, Ordering::SeqCst);
    let no_answer = || {
        failure(
            "connection closed before an answer",
            AppErrorKind::Transport,
        )
    };
    *recovery.failure.lock().unwrap() = no_answer();
    click(cx, h, RETRY);
    click(cx, h, "argo-review-confirm");
    *recovery.operation.lock().unwrap() = running_sync();
    click(cx, h, "recovery-refresh");
    step(cx, h, |w, _| {
        assert_eq!(label(w, "recovery-waiting"), WAITING);
        assert_eq!(w.find(TERMINATE).description(), Some("enabled"));
    });
    *recovery.failure.lock().unwrap() = no_answer();
    click(cx, h, TERMINATE);
    click(cx, h, "argo-review-confirm");
    assert_eq!(submitted(&backend), 2);
    // A termination that got no answer blocks the next one.
    step(cx, h, |w, _| {
        assert_eq!(w.find(TERMINATE).description(), Some("disabled"));
    });
}

#[gpui_kit::test]
fn the_application_ends_the_wait_when_no_report_can(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx, failed_sync());
    let recovery = &backend.argo.recovery;
    recovery.snapshot_fail.store(true, Ordering::SeqCst);
    *recovery.failure.lock().unwrap() = failure(
        "connection closed before an answer",
        AppErrorKind::Transport,
    );
    click(cx, h, RETRY);
    click(cx, h, "argo-review-confirm");
    click(cx, h, "argo-review-confirm");
    let reviews = backend.argo.reviews.lock().unwrap().len();
    click(cx, h, RETRY);
    click(cx, h, SYNC);
    assert_eq!(backend.argo.reviews.lock().unwrap().len(), reviews);
    // A failed read tells nothing, so the submission still blocks the next one.
    backend.argo.observation.store(3, Ordering::SeqCst);
    tick(cx);
    step(cx, h, |w, _| {
        assert_eq!(label(w, "recovery-panel"), "Unconfirmed");
        assert!(label(w, "recovery-unconfirmed").contains("connection closed"));
        assert!(label(w, "recovery-read-error").contains("Fixture observation unavailable"));
        assert_eq!(w.find(RETRY).description(), Some("disabled"));
    });
    backend.argo.observation.store(0, Ordering::SeqCst);
    // The operation that runs now can be the lost one, also for a refresh by hand.
    *recovery.operation.lock().unwrap() = recorded("Running", "2026-06-29T10:00:05Z");
    tick(cx);
    click(cx, h, "recovery-refresh");
    step(cx, h, |w, _| {
        assert_eq!(label(w, "recovery-waiting"), WAITING);
        assert!(w.try_find("recovery-read-error").is_none());
    });
    *recovery.operation.lock().unwrap() = recorded("Failed", "2026-06-29T10:00:05Z");
    tick(cx);
    assert_eq!(recovery.reads(), 0);
    step(cx, h, |w, _| {
        assert!(w.try_find("recovery-panel").is_none());
        assert_eq!(w.find(RETRY).description(), Some("enabled"));
    });
    assert_eq!(submitted(&backend), 1);
}

#[gpui_kit::test]
fn a_missing_baseline_asks_again_before_the_write(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx, failed_sync());
    backend
        .argo
        .recovery
        .snapshot_fail
        .store(true, Ordering::SeqCst);
    click(cx, h, RETRY);
    click(cx, h, "argo-review-confirm");
    assert_eq!(submitted(&backend), 0);
    step(cx, h, |w, _| {
        assert!(label(w, "argo-review-unobserved").contains("Fixture baseline unavailable"));
    });
    click(cx, h, "argo-review-confirm");
    assert_eq!(submitted(&backend), 1);
    assert_eq!(backend.argo.recovery.snapshots.load(Ordering::SeqCst), 1);
    step(cx, h, |w, _| {
        assert_eq!(label(w, "recovery-panel"), "Not observed")
    });
    assert_eq!(backend.argo.recovery.reads(), 0);
}

#[gpui_kit::test]
fn an_observation_survives_closing_the_detail(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx, failed_sync());
    click(cx, h, RETRY);
    click(cx, h, "argo-review-confirm");
    step(cx, h, |w, cx| w.click("close-detail", cx));
    let reads = backend.argo.recovery.reads();
    *backend.argo.recovery.verdict.lock().unwrap() = Some("notRecovered");
    tick(cx);
    assert_eq!(backend.argo.recovery.reads(), reads + 1);
    step(cx, h, |w, cx| {
        w.click("resource:Application:payments:payments-api:mock-dev", cx)
    });
    step(cx, h, |w, cx| w.click("show-argo", cx));
    step(cx, h, |w, _| {
        assert_eq!(label(w, "recovery-panel"), "Still failing");
        assert_eq!(
            label(w, "recovery-summary"),
            "Fixture reports notRecovered."
        );
        // The Pod can still start again, so the reads go on.
        assert!(label(w, "recovery-checking").contains("keeps checking"));
        assert!(w.try_find("recovery-stopped").is_none());
    });
    let reads = backend.argo.recovery.reads();
    tick(cx);
    assert_eq!(backend.argo.recovery.reads(), reads + 1);
    assert_eq!(submitted(&backend), 1);
}

#[gpui_kit::test]
fn another_workspace_drops_the_observation(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx, failed_sync());
    click(cx, h, RETRY);
    click(cx, h, "argo-review-confirm");
    step(cx, h, |w, cx| w.click("close-detail", cx));
    workspaces::create_group(cx, h);
    // The next frame applies the new workspace.
    step(cx, h, |_, _| {});
    let reads = backend.argo.recovery.reads();
    tick(cx);
    tick(cx);
    assert_eq!(backend.argo.recovery.reads(), reads);
}

#[gpui_kit::test]
fn a_lost_sync_survives_its_detail_and_is_not_sent_twice(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx, None);
    let recovery = &backend.argo.recovery;
    recovery.lost.store(true, Ordering::SeqCst);
    *recovery.failure.lock().unwrap() = failure(
        "connection closed before an answer",
        AppErrorKind::Transport,
    );
    click(cx, h, SYNC);
    click(cx, h, "argo-review-confirm");
    reopen(cx, h);
    let reviews = backend.argo.reviews.lock().unwrap().len();
    step(cx, h, |w, _| {
        assert_eq!(label(w, "recovery-panel"), "Unconfirmed");
        assert!(label(w, "recovery-operation").starts_with("After Sync, "));
        assert_eq!(label(w, "recovery-waiting"), WAITING);
    });
    click(cx, h, SYNC);
    assert_eq!(backend.argo.reviews.lock().unwrap().len(), reviews);
    assert_eq!(submitted(&backend), 1);
    {
        let reports = recovery.reports.lock().unwrap();
        assert_eq!(reports[0].action, RecoveryAction::ArgoSync);
        assert!(reports[0].submission_unconfirmed);
        assert_eq!(
            reports[0].reviewed_sync,
            Some(json!({"prune": false, "revision": "main"}))
        );
    }
}

#[gpui_kit::test]
fn an_answer_that_cannot_be_decoded_is_unconfirmed(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx, None);
    *backend.argo.recovery.failure.lock().unwrap() = failure(
        "the server answer is not valid",
        AppErrorKind::Serialization,
    );
    backend.argo.recovery.lost.store(true, Ordering::SeqCst);
    click(cx, h, SYNC);
    click(cx, h, "argo-review-confirm");
    step(cx, h, |w, _| {
        assert_eq!(label(w, "recovery-panel"), "Unconfirmed");
        assert!(w.try_find("argo-operation-retry").is_none());
    });
}

#[gpui_kit::test]
fn a_changed_workload_does_not_confirm_a_lost_resource_action(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    backend.argo.lazy.store(true, Ordering::SeqCst);
    let recovery = &backend.argo.recovery;
    *recovery.actions.lock().unwrap() = vec![json!({"name": "restart"})];
    recovery.lost.store(true, Ordering::SeqCst);
    *recovery.failure.lock().unwrap() = failure(
        "connection closed before an answer",
        AppErrorKind::Transport,
    );
    let h = open_argo(cx, backend.clone());
    connect(cx, h);
    click(cx, h, "argo-change:apps:deployment:payments:same-name");
    click(cx, h, "argo-resource-action:restart");
    click(cx, h, "argo-review-confirm");
    step(cx, h, |w, _| {
        assert_eq!(label(w, "recovery-panel"), "Unconfirmed");
        assert!(label(w, "recovery-operation").starts_with("After restart, "));
    });
    // The workload changed, but someone else can have changed it.
    recovery.lost.store(false, Ordering::SeqCst);
    *recovery.verdict.lock().unwrap() = Some("recovered");
    tick(cx);
    step(cx, h, |w, _| {
        assert_eq!(label(w, "recovery-panel"), "Unconfirmed");
        assert!(w.try_find("recovery-unconfirmed").is_some());
    });
    assert_eq!(submitted(&backend), 1);
}

#[gpui_kit::test]
fn a_sync_is_about_the_workload_the_user_came_from(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    backend.argo.accept.store(true, Ordering::SeqCst);
    let application = json!({
        "cluster": "mock-dev", "apiVersion": "argoproj.io/v1alpha1", "kind": "Application",
        "namespace": "payments", "name": "payments-api",
    });
    let workload = json!({
        "cluster": "mock-dev", "apiVersion": "apps/v1", "kind": "Deployment",
        "namespace": "payments", "name": "payments-api",
    });
    *backend.argo.recovery.trace.lock().unwrap() = Some(
        serde_json::from_value(json!({
            "cluster": "mock-dev", "readAt": "2026-06-29T10:00:00Z", "target": workload,
            "identity": "nameOnly", "ownerChain": [application], "state": "blocked",
            "summary": "Fixture trace.", "claims": [], "claimsConflict": false,
            "controllers": [], "workloads": [], "gaps": [],
        }))
        .unwrap(),
    );
    let h = open(cx, backend.clone());
    step(cx, h, |w, cx| {
        w.click("resource:Deployment:payments:payments-api:mock-dev", cx)
    });
    click(cx, h, "delivery-evidence");
    click(cx, h, "delivery-open:0:0");
    step(cx, h, |w, cx| w.click("show-argo", cx));
    click(cx, h, SYNC);
    click(cx, h, "argo-review-confirm");
    // Opening the Application from anywhere else is about all of its workloads again.
    *backend.argo.recovery.operation.lock().unwrap() =
        recorded("Succeeded", "2026-06-29T10:00:05Z");
    tick(cx);
    step(cx, h, |w, cx| w.click("close-detail", cx));
    backend.argo.enabled.store(true, Ordering::SeqCst);
    refresh(cx, h);
    cx.run_until_parked();
    step(cx, h, |w, cx| {
        w.click("resource:Application:payments:payments-api:mock-dev", cx)
    });
    step(cx, h, |w, cx| w.click("show-argo", cx));
    click(cx, h, SYNC);
    click(cx, h, "argo-review-confirm");
    let workloads = backend.argo.recovery.workloads.lock().unwrap();
    assert_eq!(
        *workloads,
        [Some(serde_json::from_value(workload).unwrap()), None]
    );
}
