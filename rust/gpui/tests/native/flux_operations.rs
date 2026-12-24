//! Failure modes: a second write from a double click or after a lost answer, a review that is
//! confirmed for another object, a result that is lost with its detail, a wait for a lost request
//! that never ends, and operations that are older than the object.
use super::argo::{scroll, step};
use super::*;
use gpui_kit::test::TestEventExt;
use gpui_kit::{AnyWindowHandle, MouseButton};
use kubecove_lib::models::{
    FluxOperationConfirmation, FluxOperationPreview, FluxOperationRequest, FluxOperationResult,
    FluxOperationState, FluxOperationTarget, StreamMessage, WatchResourceTarget,
};
use std::sync::atomic::AtomicUsize;
use tokio::sync::oneshot;

const WAITING: &str = "Waiting to see whether Kubernetes stored the request.";
const REFUSED: &str = "Nothing was written. Kustomization flux-system/apps changed since the review. Review the operation again.";

#[derive(Default)]
pub(super) struct FluxOperationControls {
    enabled: AtomicBool,
    /// How often the operations were read.
    states: AtomicUsize,
    previews: Mutex<Vec<FluxOperationRequest>>,
    /// The review IDs that were confirmed.
    submitted: Mutex<Vec<String>>,
    /// Holds the answer to the next submission.
    gate: Mutex<Option<oneshot::Receiver<()>>>,
    /// The error of the next submission.
    failure: Mutex<Option<AppError>>,
}

fn observation(target: &FluxOperationTarget) -> serde_json::Value {
    json!({
        "target": {
            "apiVersion": target.api_version, "kind": target.kind,
            "namespace": target.namespace, "name": target.name, "uid": target.uid,
        },
        "action": "fluxReconcile",
        "requestToken": "2026-06-29T10:00:00.123456789Z",
        "intendedRevisions": [],
    })
}

impl FluxOperationControls {
    pub(super) fn rows(&self, context: &str) -> Option<Vec<ResourceSummary>> {
        self.enabled.load(Ordering::SeqCst).then(|| {
            [
                ("Kustomization", "kustomize", "apps"),
                ("Kustomization", "kustomize", "infrastructure"),
                ("GitRepository", "source", "platform"),
            ]
            .map(|(kind, group, name)| {
                serde_json::from_value::<ResourceSummary>(json!({
                    "kind": kind, "apiVersion": format!("{group}.toolkit.fluxcd.io/v1"),
                    "cluster": context, "name": name, "namespace": "flux-system", "age": "1d",
                    "dynamic": true, "uid": format!("uid-{name}"),
                }))
                .unwrap()
            })
            .into()
        })
    }

    /// A detail read names the live object, also when the page that opened it did not know its UID.
    pub(super) fn live(&self, mut summary: ResourceSummary) -> ResourceSummary {
        if self.enabled.load(Ordering::SeqCst) && summary.uid.is_none() {
            summary.uid = Some(format!("uid-{}", summary.name));
        }
        summary
    }

    pub(super) fn state(&self, target: FluxOperationTarget) -> Read<FluxOperationState> {
        self.states.fetch_add(1, Ordering::SeqCst);
        let item = |operation: &str, available: bool| {
            json!({
                "operation": operation, "available": available,
                "permission": { "allowed": true, "reason": "Allowed", "requiredPermission": "patch kustomizations.kustomize.toolkit.fluxcd.io" },
            })
        };
        let state = json!({
            "target": target, "resourceVersion": "41", "suspended": false,
            "operations": [item("reconcile", true), item("suspend", true), item("resume", false)],
        });
        Box::pin(async move { Ok(serde_json::from_value(state).unwrap()) })
    }

    pub(super) fn preview(&self, request: FluxOperationRequest) -> Read<FluxOperationPreview> {
        let mut previews = self.previews.lock().unwrap();
        previews.push(request.clone());
        let preview = json!({
            "reviewId": format!("review-{}", previews.len()),
            "target": request.target, "operation": request.operation, "resourceVersion": "41",
            "effect": "Ask Flux to reconcile this object now.",
            "changes": [], "warnings": [], "owners": [], "dependencies": [], "sources": [],
            "revisions": [], "blockers": [], "gaps": [],
            "observation": observation(&request.target),
        });
        Box::pin(async move { Ok(serde_json::from_value(preview).unwrap()) })
    }

    pub(super) fn execute(
        &self,
        confirmation: FluxOperationConfirmation,
    ) -> Read<FluxOperationResult> {
        self.submitted.lock().unwrap().push(confirmation.review_id);
        let target = self.previews.lock().unwrap().last().unwrap().target.clone();
        let gate = self.gate.lock().unwrap().take();
        let failure = self.failure.lock().unwrap().take();
        Box::pin(async move {
            if let Some(gate) = gate {
                let _ = gate.await;
            }
            if let Some(failure) = failure {
                return Err(failure);
            }
            Ok(serde_json::from_value(json!({
                "observation": observation(&target), "target": target, "operation": "reconcile",
                "submission": "accepted", "message": "Kubernetes stored the request.",
                "submittedAt": "2026-06-29T10:00:04Z",
            }))
            .unwrap())
        })
    }

    fn lose_answer(&self) {
        *self.failure.lock().unwrap() = Some(AppError::new(
            "connection closed before message completed",
            AppErrorKind::Network,
        ));
    }

    fn sent(&self) -> usize {
        self.submitted.lock().unwrap().len()
    }
}

/// The `Backend` methods of `Controlled` that these controls answer.
macro_rules! controlled {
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
            self.flux_operations.execute(confirmation)
        }
    };
}
pub(super) use controlled;

fn click(cx: &mut TestAppContext, h: AnyWindowHandle, id: &'static str) {
    step(cx, h, |w, cx| {
        scroll::reveal(w, "detail-body", id, cx);
        w.click(id, cx);
    });
}

/// Lets discovery report a Flux kind, which is what gives it a watch.
fn serve(backend: &Controlled, group: &str, kind: &str, plural: &str) {
    let group = format!("{group}.toolkit.fluxcd.io");
    let kind = json!({
        "group": group, "version": "v1", "apiVersion": format!("{group}/v1"),
        "kind": kind, "plural": plural, "namespaced": true, "shortNames": [],
    });
    *backend.views.kinds.lock().unwrap() = vec![serde_json::from_value(kind).unwrap()];
}

/// A watch notice for a Flux object, or for the whole list without a name.
fn notice(cx: &mut TestAppContext, backend: &Controlled, kind: &str, name: Option<&str>) {
    backend.live.send(StreamMessage::ResourceChanged {
        stream_id: "native".into(),
        target: WatchResourceTarget {
            cluster: "mock-dev".into(),
            kind: kind.into(),
            namespace: name.map(|_| "flux-system".into()),
            name: name.map(Into::into),
        },
        action: "applied".into(),
    });
    cx.background_executor
        .advance_clock(std::time::Duration::from_millis(250));
    cx.run_until_parked();
}

/// Opens the Actions tab of one of the two Kustomizations.
fn show(cx: &mut TestAppContext, h: AnyWindowHandle, name: &str) {
    let row = format!("resource:Kustomization:flux-system:{name}:mock-dev");
    step(cx, h, |w, cx| w.click(row, cx));
    step(cx, h, |w, cx| w.click("show-actions", cx));
}

fn opened(cx: &mut TestAppContext) -> (Arc<Controlled>, AnyWindowHandle) {
    let backend = Arc::new(Controlled::default());
    backend
        .flux_operations
        .enabled
        .store(true, Ordering::SeqCst);
    let h = open(cx, backend.clone());
    show(cx, h, "apps");
    (backend, h)
}

fn expect_label(cx: &mut TestAppContext, h: AnyWindowHandle, id: &'static str, label: &str) {
    step(cx, h, |w, _| assert_eq!(w.find(id).label(), Some(label)));
}

fn expect_missing(cx: &mut TestAppContext, h: AnyWindowHandle, id: &'static str) {
    step(cx, h, |w, _| {
        assert!(w.try_find(id).is_none(), "{id} shows")
    });
}

#[gpui_kit::test]
fn a_double_click_submits_a_flux_review_once(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx);
    let (send, gate) = oneshot::channel();
    *backend.flux_operations.gate.lock().unwrap() = Some(gate);
    click(cx, h, "flux-review:reconcile");
    step(cx, h, |w, cx| {
        scroll::reveal(w, "detail-body", "flux-review-submit", cx);
        let position = w.find("flux-review-submit").bounds().center();
        w.pointer_move(position, None, cx);
        for _ in 0..2 {
            w.pointer_down(position, MouseButton::Left, cx);
            w.pointer_up(position, MouseButton::Left, cx);
        }
    });
    assert_eq!(
        *backend.flux_operations.submitted.lock().unwrap(),
        ["review-1"]
    );
    send.send(()).unwrap();
    cx.run_until_parked();
    expect_label(cx, h, "flux-submission", "Request accepted");
    assert_eq!(backend.flux_operations.sent(), 1);
}

#[gpui_kit::test]
fn a_lost_flux_answer_is_observed_and_never_sent_again(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx);
    backend.flux_operations.lose_answer();
    click(cx, h, "flux-review:reconcile");
    click(cx, h, "flux-review-submit");
    // The report found the request, so the shared panel follows it.
    expect_label(cx, h, "flux-submission", "Request accepted");
    expect_label(cx, h, "recovery-panel", "In progress");
    click(cx, h, "recovery-refresh");
    cx.background_executor
        .advance_clock(std::time::Duration::from_secs(30));
    cx.run_until_parked();
    assert_eq!(backend.flux_operations.sent(), 1);
}

#[gpui_kit::test]
fn a_refused_flux_review_cannot_be_submitted_again(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx);
    let refused = AppError::new(REFUSED, AppErrorKind::Validation);
    *backend.flux_operations.failure.lock().unwrap() = Some(refused);
    click(cx, h, "flux-review:reconcile");
    click(cx, h, "flux-review-submit");
    expect_label(cx, h, "flux-review-error", REFUSED);
    expect_missing(cx, h, "flux-review-submit");
    click(cx, h, "flux-review-again");
    click(cx, h, "flux-review-submit");
    expect_label(cx, h, "flux-submission", "Request accepted");
    let submitted = backend.flux_operations.submitted.lock().unwrap().clone();
    assert_eq!(submitted, ["review-1", "review-2"]);
}

#[gpui_kit::test]
fn opening_another_object_drops_the_flux_review(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx);
    click(cx, h, "flux-review:reconcile");
    step(cx, h, |w, _| {
        assert!(w.try_find("flux-review-submit").is_some());
    });
    for name in ["infrastructure", "apps"] {
        show(cx, h, name);
        expect_missing(cx, h, "flux-review");
        step(cx, h, |w, _| {
            assert!(w.try_find("flux-review:reconcile").is_some());
        });
    }
    assert_eq!(backend.flux_operations.sent(), 0);
}

#[gpui_kit::test]
fn a_flux_request_is_observed_after_its_detail_closed(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx);
    let (send, gate) = oneshot::channel();
    *backend.flux_operations.gate.lock().unwrap() = Some(gate);
    click(cx, h, "flux-review:reconcile");
    click(cx, h, "flux-review-submit");
    step(cx, h, |w, cx| w.click("close-detail", cx));
    // A reopened detail still knows that the request runs.
    show(cx, h, "apps");
    click(cx, h, "flux-review:reconcile");
    assert_eq!(backend.flux_operations.previews.lock().unwrap().len(), 1);
    step(cx, h, |w, cx| w.click("close-detail", cx));
    send.send(()).unwrap();
    cx.run_until_parked();
    // The result belongs to its own object.
    show(cx, h, "infrastructure");
    expect_missing(cx, h, "flux-submission");
    expect_missing(cx, h, "recovery-panel");
    show(cx, h, "apps");
    expect_label(cx, h, "flux-submission", "Request accepted");
    expect_label(cx, h, "recovery-panel", "In progress");
    assert_eq!(backend.flux_operations.sent(), 1);
}

/// Runs the wait for a lost request to its end, and expects a new review only after it.
fn wait_out(cx: &mut TestAppContext, backend: &Controlled, h: AnyWindowHandle) {
    let operations = &backend.flux_operations;
    let previews = || operations.previews.lock().unwrap().len();
    let states = operations.states.load(Ordering::SeqCst);
    expect_label(cx, h, "flux-submission", "Request unconfirmed");
    expect_label(cx, h, "recovery-waiting", WAITING);
    click(cx, h, "flux-review:reconcile");
    assert_eq!(previews(), 1);
    for _ in 0..2 {
        cx.background_executor
            .advance_clock(std::time::Duration::from_secs(15));
        cx.run_until_parked();
    }
    expect_missing(cx, h, "recovery-waiting");
    expect_label(cx, h, "flux-submission", "Request unconfirmed");
    // The request can be stored after the first read, and no report finds a suspend.
    assert!(operations.states.load(Ordering::SeqCst) > states);
    click(cx, h, "flux-review:reconcile");
    assert_eq!(previews(), 2);
    assert_eq!(operations.sent(), 1);
}

#[gpui_kit::test]
fn a_lost_flux_request_that_no_report_shows_ends_its_wait(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx);
    backend.argo.recovery.lost.store(true, Ordering::SeqCst);
    backend.flux_operations.lose_answer();
    click(cx, h, "flux-review:reconcile");
    click(cx, h, "flux-review-submit");
    wait_out(cx, &backend, h);
}

#[gpui_kit::test]
fn a_missing_baseline_returns_the_review_and_its_wait_ends(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx);
    let fail = &backend.argo.recovery.snapshot_fail;
    fail.store(true, Ordering::SeqCst);
    backend.flux_operations.lose_answer();
    click(cx, h, "flux-review:reconcile");
    click(cx, h, "flux-review-submit");
    let unobserved = "The state before this operation could not be read, so its result cannot be followed. Fixture baseline unavailable";
    let returned = format!("Nothing was written yet. {unobserved}");
    expect_label(cx, h, "flux-review-unobserved", &returned);
    assert_eq!(backend.flux_operations.sent(), 0);
    click(cx, h, "flux-review-submit");
    expect_label(cx, h, "flux-submission-unobserved", unobserved);
    wait_out(cx, &backend, h);
}

#[gpui_kit::test]
fn a_change_on_the_gitops_page_reads_the_flux_operations_again(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    backend
        .flux_operations
        .enabled
        .store(true, Ordering::SeqCst);
    let apps = json!({
        "cluster": "mock-dev", "name": "apps", "namespace": "flux-system", "age": "1d", "uid": "uid-apps",
        "resourceKind": {
            "group": "kustomize.toolkit.fluxcd.io", "version": "v1",
            "apiVersion": "kustomize.toolkit.fluxcd.io/v1", "kind": "Kustomization",
            "plural": "kustomizations", "namespaced": true, "category": "Deployments",
        },
        "healthAssessment": {
            "state": "notEvaluated", "completeness": "complete", "winningSources": [], "reasons": [],
            "evidence": [],
        },
    });
    *backend.pages.inventory.lock().unwrap() = Some(GitOpsInventory {
        flux: Some(vec![serde_json::from_value(apps).unwrap()]),
        ..Default::default()
    });
    serve(&backend, "kustomize", "Kustomization", "kustomizations");
    let h = open(cx, backend.clone());
    step(cx, h, |w, cx| w.click("nav:GitOps", cx));
    step(cx, h, |w, cx| {
        w.click("gitops-details:Kustomization:flux-system:apps", cx);
    });
    step(cx, h, |w, cx| w.click("show-actions", cx));
    let states = || backend.flux_operations.states.load(Ordering::SeqCst);
    let before = states();
    assert!(before > 0, "the Actions tab reads the operations");
    let change = |cx: &mut TestAppContext, name: Option<&str>| {
        notice(cx, &backend, "Kustomization", name);
    };
    change(cx, Some("infrastructure"));
    assert_eq!(states(), before, "another object changed");
    change(cx, Some("apps"));
    assert!(states() > before, "the open object changed");
    let before = states();
    change(cx, None);
    assert!(states() > before, "a list was read again after a gap");
}

/// Failure mode: only objects with a delivery trace count as changed, so the operations of an open
/// source stay as they were when someone else suspends it.
#[gpui_kit::test]
fn a_change_of_an_open_source_reads_its_flux_operations_again(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    backend
        .flux_operations
        .enabled
        .store(true, Ordering::SeqCst);
    serve(&backend, "source", "GitRepository", "gitrepositories");
    let h = open(cx, backend.clone());
    step(cx, h, |w, cx| {
        w.click("resource:GitRepository:flux-system:platform:mock-dev", cx)
    });
    step(cx, h, |w, cx| w.click("show-actions", cx));
    let states = || backend.flux_operations.states.load(Ordering::SeqCst);
    let before = states();
    assert!(before > 0, "the Actions tab reads the operations");
    notice(cx, &backend, "GitRepository", Some("other"));
    step(cx, h, |_, _| {});
    assert_eq!(states(), before, "another object changed");
    notice(cx, &backend, "GitRepository", Some("platform"));
    step(cx, h, |_, _| {});
    assert!(states() > before, "the open object changed");
}
