//! Failure modes: a capacity read that nobody asked for or that outlives its detail, an older
//! answer that passes for a new one, and a decision that outlives the denial it explained.
use super::super::argo::{scroll, step};
use super::super::*;
use gpui_kit::AnyWindowHandle;
use kubecove_lib::models::{
    AccessExplanation, AccessExplanationRequest, CapacityChain, CapacityChainRequest,
};
use std::sync::atomic::AtomicUsize;
use tokio::sync::oneshot;

const PAYMENTS: &str = "resource:Deployment:payments:payments-api:mock-dev";

#[derive(Default)]
pub struct AccessCapacityControls {
    deny_details: AtomicBool,
    capacity: Mutex<Vec<CapacityChainRequest>>,
    access: Mutex<Vec<AccessExplanationRequest>>,
    /// Holds the next answer.
    gate: Mutex<Option<oneshot::Receiver<()>>>,
    /// The error of the next answer.
    failure: Mutex<Option<AppError>>,
    /// Reads that were dropped before they answered.
    cancelled: Arc<AtomicUsize>,
}

/// Counts a read that is dropped before it answers.
struct Pending(Arc<AtomicUsize>, bool);

impl Pending {
    fn answered(&mut self) {
        self.1 = true;
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if !self.1 {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
}

impl AccessCapacityControls {
    pub fn denied_details(&self) -> Option<Read<ResourceDetailsFull>> {
        self.deny_details.load(Ordering::SeqCst).then(|| {
            let denied = AppError::new("deployments.apps is forbidden", AppErrorKind::Forbidden);
            Box::pin(async { Err(denied) }) as Read<_>
        })
    }

    fn answer<T: serde::de::DeserializeOwned + Send + 'static>(
        &self,
        value: serde_json::Value,
    ) -> Read<T> {
        let gate = self.gate.lock().unwrap().take();
        let failure = self.failure.lock().unwrap().take();
        let mut pending = Pending(self.cancelled.clone(), false);
        Box::pin(async move {
            if let Some(gate) = gate {
                let _ = gate.await;
            }
            pending.answered();
            match failure {
                Some(failure) => Err(failure),
                None => Ok(serde_json::from_value(value).unwrap()),
            }
        })
    }

    pub fn capacity(&self, request: CapacityChainRequest) -> Read<CapacityChain> {
        let chain = json!({
            "cluster": request.cluster_context, "readAt": "2026-06-29T10:00:00Z",
            "object": {"cluster": request.cluster_context, "kind": request.kind, "namespace": request.namespace, "name": request.name},
            "owners": [], "requests": [], "constraints": [], "providers": [], "gaps": [],
            "findings": [{"kind": "atMaximum", "summary": "The autoscaler is at its maximum."}],
        });
        self.capacity.lock().unwrap().push(request);
        self.answer(chain)
    }

    pub fn access(&self, request: AccessExplanationRequest) -> Read<AccessExplanation> {
        let explanation = json!({
            "cluster": request.cluster_context, "readAt": "2026-06-29T10:00:00Z",
            "target": request.target, "decision": {"outcome": "allowed"},
            "summary": "Kubernetes allows this now.",
            "bindings": [], "omittedBindings": 0, "unboundRoles": [], "omittedRoles": 0, "gaps": [],
        });
        self.access.lock().unwrap().push(request);
        self.answer(explanation)
    }

    fn fail_next(&self) {
        *self.failure.lock().unwrap() = Some(AppError::new("timed out", AppErrorKind::Network));
    }

    fn hold_next(&self) -> oneshot::Sender<()> {
        let (send, gate) = oneshot::channel();
        *self.gate.lock().unwrap() = Some(gate);
        send
    }

    fn cancelled(&self) -> usize {
        self.cancelled.load(Ordering::SeqCst)
    }
}

/// The `Backend` methods of `Controlled` that these controls answer.
macro_rules! controlled {
    () => {
        fn capacity_chain(
            &self,
            request: kubecove_lib::models::CapacityChainRequest,
        ) -> Read<kubecove_lib::models::CapacityChain> {
            self.access_capacity.capacity(request)
        }
        fn access_explanation(
            &self,
            request: kubecove_lib::models::AccessExplanationRequest,
        ) -> Read<kubecove_lib::models::AccessExplanation> {
            self.access_capacity.access(request)
        }
    };
}
pub(crate) use controlled;

fn opened(cx: &mut TestAppContext, denied: bool) -> (Arc<Controlled>, AnyWindowHandle) {
    let backend = Arc::new(Controlled::default());
    let controls = &backend.access_capacity;
    controls.deny_details.store(denied, Ordering::SeqCst);
    if denied {
        // Listed rows name their API version. Without one there is no exact operation to explain.
        let row = ResourceSummary::from(ResourceFields {
            api_version: Some("apps/v1".into()),
            ..resource("mock-dev").into_fields()
        });
        *backend.workspace.rows.lock().unwrap() = Some(vec![row]);
        backend.workspace.enabled.store(true, Ordering::SeqCst);
    }
    let h = open(cx, backend.clone());
    step(cx, h, |w, cx| w.click(PAYMENTS, cx));
    (backend, h)
}

fn click(cx: &mut TestAppContext, h: AnyWindowHandle, id: &'static str) {
    step(cx, h, |w, cx| {
        scroll::reveal(w, "detail-body", id, cx);
        w.click(id, cx);
    });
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

#[gpui_kit::test]
fn capacity_is_read_on_request_and_cancelled_with_its_detail(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx, false);
    let controls = &backend.access_capacity;
    assert!(controls.capacity.lock().unwrap().is_empty());
    let _held = controls.hold_next();
    click(cx, h, "capacity-read");
    {
        let requests = controls.capacity.lock().unwrap();
        let [request] = requests.as_slice() else {
            panic!("one read, not {requests:?}");
        };
        assert_eq!(
            (
                request.cluster_context.as_str(),
                request.kind.as_str(),
                request.name.as_str()
            ),
            ("mock-dev", "Deployment", "payments-api")
        );
    }
    assert_eq!(controls.cancelled(), 0);
    step(cx, h, |w, cx| w.click("close-detail", cx));
    assert_eq!(controls.cancelled(), 1);
    // The next detail starts over.
    step(cx, h, |w, cx| w.click(PAYMENTS, cx));
    let button = label(cx, h, "capacity-read");
    assert_eq!(button.as_deref(), Some("Explain capacity"));
}

#[gpui_kit::test]
fn a_failed_capacity_read_can_be_retried_and_keeps_an_older_answer(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx, false);
    backend.access_capacity.fail_next();
    click(cx, h, "capacity-read");
    let failure = label(cx, h, "capacity-failure");
    assert_eq!(failure.as_deref(), Some("Capacity unavailable: timed out"));
    let button = label(cx, h, "capacity-read");
    assert_eq!(button.as_deref(), Some("Refresh capacity"));
    // The button keeps the keyboard focus, so Enter repeats the read.
    step(cx, h, |w, cx| w.press("enter", cx));
    assert_eq!(label(cx, h, "capacity-failure"), None);
    let finding = "The autoscaler is at its maximum.";
    let shown = label(cx, h, "capacity-value:0:0");
    assert_eq!(shown.as_deref(), Some(finding));
    backend.access_capacity.fail_next();
    click(cx, h, "capacity-read");
    let failure = label(cx, h, "capacity-failure");
    assert_eq!(
        failure.as_deref(),
        Some("Capacity refresh failed: timed out")
    );
    let shown = label(cx, h, "capacity-value:0:0");
    assert_eq!(shown.as_deref(), Some(finding));
}

#[gpui_kit::test]
fn an_older_decision_never_passes_for_a_failed_new_one(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx, true);
    let controls = &backend.access_capacity;
    assert!(controls.access.lock().unwrap().is_empty());
    click(cx, h, "detail-error:explain");
    assert_eq!(label(cx, h, "access-decision").as_deref(), Some("Allowed"));
    let operation = label(cx, h, "access-operation");
    assert_eq!(
        operation.as_deref(),
        Some("get deployments.apps payments-api in payments")
    );
    controls.fail_next();
    click(cx, h, "access-read");
    let failure = label(cx, h, "access-failure");
    assert_eq!(failure.as_deref(), Some("Access check failed: timed out"));
    // The older decision stays, with the time it was read.
    assert_eq!(
        label(cx, h, "access-decision").as_deref(),
        Some("Previous decision: Allowed")
    );
    assert_eq!(
        label(cx, h, "access-summary").as_deref(),
        Some("The last check failed. Current access is unknown.")
    );
    let read_at = label(cx, h, "access-read-at").expect("the time shows");
    assert!(
        read_at.starts_with("The decision above is older. It was read 2026-"),
        "{read_at}"
    );
    assert_eq!(controls.access.lock().unwrap().len(), 2);
}

#[gpui_kit::test]
fn a_decision_ends_with_the_denial_it_explains(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx, true);
    let controls = &backend.access_capacity;
    // The button closes its own explanation, and closing the detail does too.
    for close in ["detail-error:explain", "close-detail"] {
        let before = controls.cancelled();
        let _held = controls.hold_next();
        click(cx, h, "detail-error:explain");
        assert_eq!(controls.cancelled(), before);
        step(cx, h, |w, cx| w.click(close, cx));
        assert_eq!(controls.cancelled(), before + 1);
    }
    step(cx, h, |w, cx| w.click(PAYMENTS, cx));
    assert_eq!(label(cx, h, "access-decision"), None);
}
