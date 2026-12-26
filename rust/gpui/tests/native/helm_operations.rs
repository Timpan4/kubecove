//! Failure modes of Helm operations that the shared scenarios cannot see: a start that is sent
//! twice, a lost or refused start that passes for something else, a review or a password that
//! outlives its form, and a run that ends out of sight.
use super::super::argo::{scroll, step};
use super::super::*;
use gpui_kit::AnyWindowHandle;
use kubecove_lib::models::{
    HelmChartSource, HelmChartSourceApproval, HelmOperationConfirmation, HelmOperationPreview,
    HelmOperationRequest, HelmOperationRun, HelmOperationRunRequest, HelmOperationState,
};
use std::sync::atomic::AtomicUsize;
use std::time::Duration;
use tokio::sync::oneshot;

const UNINSTALL: &str = "helm-operation-open:Uninstall";

#[derive(Default)]
pub struct HelmOperationControls {
    /// Whether the release list has a release.
    enabled: AtomicBool,
    state_reads: AtomicUsize,
    /// The error of the next state read.
    state_error: Mutex<Option<AppError>>,
    reviews: AtomicUsize,
    /// Holds the next review.
    review_gate: Mutex<Option<oneshot::Receiver<()>>>,
    /// Reviews that were dropped before they were answered.
    cancelled: Arc<AtomicUsize>,
    /// The review ID of every start.
    starts: Mutex<Vec<String>>,
    /// The run that the next start makes. Without one the start did not arrive.
    next_run: Mutex<Option<HelmOperationRun>>,
    /// The error that answers the next start, whether it arrived or not.
    start_error: Mutex<Option<AppError>>,
    runs: Mutex<Vec<HelmOperationRun>>,
    approvals: Mutex<Vec<HelmChartSourceApproval>>,
}

/// Counts a review that is dropped before it answers.
struct Pending(Arc<AtomicUsize>, bool);

impl Drop for Pending {
    fn drop(&mut self) {
        if !self.1 {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
}

fn answer<T: Send + 'static>(result: Result<T, AppError>) -> Read<T> {
    Box::pin(async move { result })
}

fn target() -> serde_json::Value {
    json!({"clusterContext": "mock-dev", "namespace": "web", "name": "api"})
}

fn service() -> serde_json::Value {
    json!({"apiVersion": "v1", "kind": "Service", "namespace": "web", "name": "api"})
}

/// An uninstall whose only object has the state `item`.
fn run(state: &str, item: &str, message: &str) -> HelmOperationRun {
    let record = if item == "applied" {
        "applied"
    } else {
        "notStarted"
    };
    serde_json::from_value(json!({
        "runId": "run-1", "target": target(), "operation": "uninstall", "state": state,
        "message": message, "startedAt": "2026-06-29T10:00:00Z", "hooks": [], "crds": [],
        "record": {"status": "uninstalled", "state": record},
        "items": [{"id": "service", "operation": "delete", "target": service(), "state": item}],
    }))
    .unwrap()
}

impl HelmOperationControls {
    pub fn releases(&self) -> Vec<HelmReleaseSummary> {
        if !self.enabled.load(Ordering::SeqCst) {
            return Vec::new();
        }
        serde_json::from_value(json!([{
            "cluster": "mock-dev", "name": "api", "namespace": "web", "age": "1d", "revision": 1,
            "chart": "api-0.1.0", "status": "deployed", "storageKind": "Secret",
            "storageName": "sh.helm.release.v1.api.v1",
        }]))
        .unwrap()
    }

    pub fn state(&self) -> Read<HelmOperationState> {
        self.state_reads.fetch_add(1, Ordering::SeqCst);
        if let Some(error) = self.state_error.lock().unwrap().take() {
            return answer(Err(error));
        }
        answer(Ok(serde_json::from_value(json!({
            "target": target(), "storageKind": "Secret", "status": "deployed",
            "currentRevision": 1, "values": [], "owners": [],
            "revisions": [{"revision": 1, "status": "deployed"}],
            "operations": [{"operation": "uninstall", "available": true}],
            "engine": {"available": true},
        }))
        .unwrap()))
    }

    pub fn preview(&self, request: &HelmOperationRequest) -> Read<HelmOperationPreview> {
        let number = self.reviews.fetch_add(1, Ordering::SeqCst) + 1;
        let preview = serde_json::from_value(json!({
            "reviewId": format!("review-{number}"), "target": request.target,
            "operation": request.intent.kind(), "effect": "Delete the objects of release web/api.",
            "owners": [], "values": [], "schema": "notApplicable", "missingDependencies": [],
            "hooks": [], "crds": [], "lookups": [], "notices": [],
            "items": [{
                "id": "service", "operation": "delete", "target": service(), "review": "ready",
                "effect": "Deletes the object.", "notices": [],
            }],
        }))
        .unwrap();
        let gate = self.review_gate.lock().unwrap().take();
        let pending = Pending(self.cancelled.clone(), false);
        Box::pin(async move {
            // Moves the whole guard in, so it drops with the read.
            let mut pending = pending;
            if let Some(gate) = gate {
                let _ = gate.await;
            }
            pending.1 = true;
            Ok(preview)
        })
    }

    pub fn start(&self, confirmation: HelmOperationConfirmation) -> Read<HelmOperationRun> {
        self.starts.lock().unwrap().push(confirmation.review_id);
        let run = self.next_run.lock().unwrap().take();
        self.runs.lock().unwrap().extend(run.clone());
        match self.start_error.lock().unwrap().take() {
            Some(error) => answer(Err(error)),
            None => answer(Ok(run.expect("the test sets the run or an error"))),
        }
    }

    pub fn run(&self, request: &HelmOperationRunRequest) -> Read<HelmOperationRun> {
        let runs = self.runs.lock().unwrap();
        let run = runs.iter().find(|run| run.run_id == request.run_id);
        answer(
            run.cloned()
                .ok_or_else(|| AppError::new("No such run", AppErrorKind::NotFound)),
        )
    }

    pub fn runs(&self) -> Read<Vec<HelmOperationRun>> {
        answer(Ok(self.runs.lock().unwrap().clone()))
    }

    pub fn approve(&self, request: HelmChartSourceApproval) -> Read<HelmChartSource> {
        let mut approvals = self.approvals.lock().unwrap();
        let source = json!({
            "id": format!("source-{}", approvals.len()), "name": request.name, "url": request.url,
            "kind": "repository", "hasCredentials": request.password.is_some(),
        });
        approvals.push(request);
        answer(Ok(serde_json::from_value(source).unwrap()))
    }

    fn started(&self) -> usize {
        self.starts.lock().unwrap().len()
    }

    fn next_run(&self, run: HelmOperationRun) {
        *self.next_run.lock().unwrap() = Some(run);
    }

    fn fail_start(&self, message: &str, kind: AppErrorKind) {
        *self.start_error.lock().unwrap() = Some(AppError::new(message, kind));
    }
}

/// The `Backend` methods of `Controlled` that these controls answer.
macro_rules! controlled {
    () => {
        fn helm_operation_state(
            &self,
            _: kubecove_lib::models::HelmOperationStateRequest,
        ) -> Read<kubecove_lib::models::HelmOperationState> {
            self.helm_operations.state()
        }
        fn preview_helm_operation(
            &self,
            request: kubecove_lib::models::HelmOperationRequest,
        ) -> Read<kubecove_lib::models::HelmOperationPreview> {
            self.helm_operations.preview(&request)
        }
        fn start_helm_operation(
            &self,
            confirmation: kubecove_lib::models::HelmOperationConfirmation,
        ) -> Read<kubecove_lib::models::HelmOperationRun> {
            self.helm_operations.start(confirmation)
        }
        fn helm_operation_run(
            &self,
            request: kubecove_lib::models::HelmOperationRunRequest,
        ) -> Read<kubecove_lib::models::HelmOperationRun> {
            self.helm_operations.run(&request)
        }
        fn helm_operation_runs(&self) -> Read<Vec<kubecove_lib::models::HelmOperationRun>> {
            self.helm_operations.runs()
        }
        fn helm_chart_sources(&self) -> Read<Vec<kubecove_lib::models::HelmChartSource>> {
            Box::pin(async { Ok(Vec::new()) })
        }
        fn approve_helm_chart_source(
            &self,
            request: kubecove_lib::models::HelmChartSourceApproval,
        ) -> Read<kubecove_lib::models::HelmChartSource> {
            self.helm_operations.approve(request)
        }
    };
}
pub(crate) use controlled;

fn click(cx: &mut TestAppContext, h: AnyWindowHandle, id: &'static str) {
    step(cx, h, |w, cx| w.click(id, cx));
}

/// The label of an element, or `None` when it does not show.
fn label(cx: &mut TestAppContext, h: AnyWindowHandle, id: &'static str) -> Option<String> {
    let mut shown = None;
    step(cx, h, |w, _| {
        shown = w
            .try_find(id)
            .map(|element| element.label().unwrap_or_default().to_owned());
    });
    shown
}

fn status(cx: &mut TestAppContext, h: AnyWindowHandle) -> Option<String> {
    label(cx, h, "helm-run-status")
}

fn wait(cx: &mut TestAppContext, seconds: u64) {
    cx.background_executor
        .advance_clock(Duration::from_secs(seconds));
    cx.run_until_parked();
}

fn release_part(cx: &mut TestAppContext, h: AnyWindowHandle, id: &'static str) {
    step(cx, h, |w, cx| {
        assert!(scroll::seek(w, cx, "helm-list", id), "{id} does not show");
    });
}

/// Opens the only release.
fn release(cx: &mut TestAppContext, backend: &Arc<Controlled>) -> AnyWindowHandle {
    backend
        .helm_operations
        .enabled
        .store(true, Ordering::SeqCst);
    let h = open(cx, backend.clone());
    click(cx, h, "nav:Helm");
    release_part(cx, h, "helm-details:web:api");
    click(cx, h, "helm-details:web:api");
    h
}

/// Opens the uninstall of the release and its review.
fn reviewed(cx: &mut TestAppContext, backend: &Arc<Controlled>) -> AnyWindowHandle {
    let h = release(cx, backend);
    release_part(cx, h, UNINSTALL);
    click(cx, h, UNINSTALL);
    click(cx, h, "helm-review-button");
    h
}

#[gpui_kit::test]
fn a_double_click_starts_one_run_and_it_goes_on_hidden(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    let h = reviewed(cx, &backend);
    let controls = &backend.helm_operations;
    controls.next_run(run("running", "pending", "Deleting the objects."));
    step(cx, h, |w, cx| {
        w.click("helm-confirm", cx);
        w.click("helm-confirm", cx);
    });
    assert_eq!(*controls.starts.lock().unwrap(), ["review-1"]);
    assert_eq!(status(cx, h).as_deref(), Some("Running"));

    // The release details below the dialog have a close button too.
    step(cx, h, |w, cx| {
        w.within("helm-dialog").click("helm-close", cx)
    });
    assert_eq!(label(cx, h, "helm-dialog"), None);
    let notice = label(cx, h, "helm-notice");
    assert_eq!(notice.as_deref(), Some("Uninstall web/api: Running"));
    *controls.runs.lock().unwrap() = vec![run("completed", "applied", "Every object is deleted.")];
    wait(cx, 2);
    let notice = label(cx, h, "helm-notice");
    assert_eq!(notice.as_deref(), Some("Uninstall web/api: Completed"));
    click(cx, h, "helm-notice-show");
    assert_eq!(status(cx, h).as_deref(), Some("Completed"));
    // The release details below the dialog have a close button too.
    step(cx, h, |w, cx| {
        w.within("helm-dialog").click("helm-close", cx)
    });
    assert_eq!(label(cx, h, "helm-notice"), None);
}

#[gpui_kit::test]
fn a_lost_answer_is_looked_up_and_never_sent_again(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    let h = reviewed(cx, &backend);
    let controls = &backend.helm_operations;
    // Neither the answer nor a run shows whether the start arrived.
    controls.fail_start("connection reset", AppErrorKind::Network);
    click(cx, h, "helm-confirm");
    let lost = label(cx, h, "helm-start-lost").expect("the lost start shows");
    assert!(lost.contains("may or may not have started"), "{lost}");
    assert_eq!(label(cx, h, "helm-confirm"), None);
    assert_eq!(label(cx, h, "helm-review-again"), None);
    click(cx, h, "helm-look-again");
    assert!(label(cx, h, "helm-start-lost").is_some());

    // The run turns up late. The backend calls it completed, but one deletion has no answer.
    let found = run("completed", "unconfirmed", "Every object is deleted.");
    controls.runs.lock().unwrap().push(found);
    click(cx, h, "helm-look-again");
    assert_eq!(status(cx, h).as_deref(), Some("Partly done"));
    assert!(label(cx, h, "helm-unconfirmed").is_some());
    assert_eq!(controls.started(), 1);
}

#[gpui_kit::test]
fn only_a_refusal_in_words_counts_as_nothing_written(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    let h = reviewed(cx, &backend);
    // The kind alone does not say that the refusal came before the first write.
    let controls = &backend.helm_operations;
    controls.fail_start("secrets is forbidden", AppErrorKind::Forbidden);
    click(cx, h, "helm-confirm");
    assert!(label(cx, h, "helm-start-lost").is_some());
    assert_eq!(label(cx, h, "helm-review-error"), None);
}

#[gpui_kit::test]
fn a_refused_start_needs_a_new_review_of_the_state_now(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    let h = reviewed(cx, &backend);
    let controls = &backend.helm_operations;
    let refusal = "Nothing was written. Release web/api changed since the review.";
    controls.fail_start(refusal, AppErrorKind::ConfirmationRequired);
    click(cx, h, "helm-confirm");
    assert_eq!(label(cx, h, "helm-review-error").as_deref(), Some(refusal));
    assert_eq!(label(cx, h, "helm-confirm"), None);

    let state_reads = controls.state_reads.load(Ordering::SeqCst);
    click(cx, h, "helm-review-again");
    assert_eq!(controls.state_reads.load(Ordering::SeqCst), state_reads + 1);
    controls.next_run(run("completed", "applied", "Every object is deleted."));
    click(cx, h, "helm-confirm");
    assert_eq!(*controls.starts.lock().unwrap(), ["review-1", "review-2"]);
    assert_eq!(status(cx, h).as_deref(), Some("Completed"));
}

#[gpui_kit::test]
fn leaving_a_review_that_is_being_made_cancels_it(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    let controls = &backend.helm_operations;
    let (_held, gate) = oneshot::channel();
    *controls.review_gate.lock().unwrap() = Some(gate);
    let h = reviewed(cx, &backend);
    assert!(label(cx, h, "helm-checking").is_some());
    assert_eq!(controls.cancelled.load(Ordering::SeqCst), 0);
    click(cx, h, "helm-change");
    assert_eq!(controls.cancelled.load(Ordering::SeqCst), 1);
    assert!(label(cx, h, "helm-review-button").is_some());
    assert_eq!(controls.started(), 0);
}

#[gpui_kit::test]
fn a_run_the_backend_lost_has_no_known_result(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    let h = reviewed(cx, &backend);
    let controls = &backend.helm_operations;
    controls.next_run(run("running", "running", "Deleting the objects."));
    click(cx, h, "helm-confirm");
    controls.runs.lock().unwrap().clear();
    wait(cx, 2);
    assert_eq!(status(cx, h).as_deref(), Some("Result not known"));
    assert!(label(cx, h, "helm-unconfirmed").is_some());
    assert_eq!(label(cx, h, "helm-stop"), None);
}

#[gpui_kit::test]
fn a_denied_release_state_offers_no_operation_until_it_is_read(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    let denied = AppError::new("secrets is forbidden", AppErrorKind::Forbidden);
    *backend.helm_operations.state_error.lock().unwrap() = Some(denied);
    let h = release(cx, &backend);
    release_part(cx, h, "helm-operations-retry");
    assert_eq!(
        label(cx, h, "helm-operations-error").as_deref(),
        Some("Release operations unavailable: secrets is forbidden")
    );
    assert_eq!(label(cx, h, UNINSTALL), None);
    click(cx, h, "helm-operations-retry");
    release_part(cx, h, UNINSTALL);
    assert_eq!(label(cx, h, "helm-operations-error"), None);
}

#[gpui_kit::test]
fn source_credentials_leave_the_form_with_the_approval(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    let h = open(cx, backend.clone());
    click(cx, h, "nav:Helm");
    click(cx, h, "helm-install-chart");
    let press = |cx: &mut TestAppContext, id: &'static str| {
        step(cx, h, |w, cx| {
            scroll::reveal(w, "page", id, cx);
            w.click(id, cx);
        });
    };
    let fields = [
        ("helm-source-name", "charts"),
        ("helm-source-url", "https://charts.example.test"),
        ("helm-source-username", "reader"),
        ("helm-source-password", "example-token"),
    ];
    // The second source gets only a name and an address.
    for fields in [&fields[..], &fields[..2]] {
        press(cx, "helm-add-source");
        for &(id, text) in fields {
            press(cx, id);
            step(cx, h, |w, cx| w.input(text, cx));
        }
        press(cx, "helm-source-approve");
    }
    let approvals = backend.helm_operations.approvals.lock().unwrap();
    let sent: Vec<_> = approvals
        .iter()
        .map(|own| (own.username.as_deref(), own.password.as_deref()))
        .collect();
    assert_eq!(
        sent,
        [(Some("reader"), Some("example-token")), (None, None)]
    );
}

/// Failure mode: an operation of the previous person stays on screen for the next one.
#[gpui_kit::test]
fn the_next_person_does_not_see_an_earlier_operation(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    let h = reviewed(cx, &backend);
    let running = run("running", "pending", "Deleting the objects.");
    backend.helm_operations.next_run(running);
    click(cx, h, "helm-confirm");
    step(cx, h, |w, cx| {
        w.within("helm-dialog").click("helm-close", cx)
    });
    assert!(label(cx, h, "helm-notice").is_some());
    // Another session has none of this one's runs.
    backend.helm_operations.runs.lock().unwrap().clear();
    crate::remote_account::another_person(cx, h, &backend);
    assert_eq!(label(cx, h, "helm-notice"), None);
}
