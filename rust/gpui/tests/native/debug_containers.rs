//! Reviewed ephemeral debug containers (ADR 0048).
//!
//! Failure modes: a second write from a double click or after a lost answer, a result that is lost
//! with its detail, a wait that never ends or never sees the container start, an attach to a Pod
//! that took over the name, and a failed attach that says nothing or cannot be repeated.
use super::super::argo::{scroll, step};
use super::super::*;
use gpui_kit::test::TestEventExt;
use gpui_kit::{AnyWindowHandle, MouseButton};
use kubecove_gpui::backend::ExecStream;
use kubecove_lib::models::{
    DebugAttachRequest, DebugContainerObservation, DebugContainerPreview, DebugContainerRequest,
    DebugContainerResult, DebugContainerState, DebugContainerStatusRequest, DebugPodTarget,
    PodExecSessionMessage,
};
use std::sync::atomic::AtomicUsize;
use tokio::sync::{mpsc, oneshot};

const CONTAINER: &str = "kubecove-debug-7f3a1";
const ATTACH: &str = "debug-attach:kubecove-debug-7f3a1";
/// The ID of an attached session.
const SESSION: &str = "attached";
const STATUS: &str = "debug-status:kubecove-debug-7f3a1";

#[derive(Default)]
pub(in super::super) struct DebugControls {
    enabled: AtomicBool,
    /// What the kubelet reports about the added container.
    phase: Mutex<&'static str>,
    replaced: AtomicBool,
    /// How often the status of the submitted container was read.
    statuses: AtomicUsize,
    previews: Mutex<Vec<DebugContainerRequest>>,
    /// The review IDs that were confirmed.
    submitted: Mutex<Vec<String>>,
    /// Holds the answer to the next submission.
    gate: Mutex<Option<oneshot::Receiver<()>>>,
    /// The error of the next submission.
    failure: Mutex<Option<AppError>>,
    attached: Mutex<Vec<DebugAttachRequest>>,
    attach_failure: Mutex<Option<AppError>>,
    /// The terminal of the last attach.
    terminal: Mutex<Option<mpsc::UnboundedSender<PodExecSessionMessage>>>,
}

impl DebugControls {
    /// A detail read names the live Pod, whose UID the list did not report.
    pub(in super::super) fn live(&self, mut summary: ResourceSummary) -> ResourceSummary {
        if self.enabled.load(Ordering::SeqCst) && summary.uid.is_none() {
            summary.uid = Some("uid-api".into());
        }
        summary
    }

    /// The container once its write was sent.
    fn container(&self) -> Option<serde_json::Value> {
        let phase = *self.phase.lock().unwrap();
        (self.sent() > 0).then(|| {
            json!({
                "name": CONTAINER, "image": "busybox:1", "targetContainer": "app",
                "phase": if phase.is_empty() { "pending" } else { phase },
                "failing": false, "attachable": phase == "running",
            })
        })
    }

    pub(in super::super) fn state(&self, target: DebugPodTarget) -> Read<DebugContainerState> {
        let state = json!({
            "target": target, "available": true, "sharesProcessNamespace": false,
            "permissions": [{ "allowed": true, "reason": "Allowed", "requiredPermission": "patch pods/ephemeralcontainers" }],
            "images": [{ "reference": "busybox:1", "purpose": "Basic tools", "shells": ["sh"] }],
            "targetContainers": [{ "name": "app", "running": true }], "defaultTargetContainer": "app",
            "debugContainers": self.container().into_iter().collect::<Vec<_>>(),
        });
        Box::pin(async move { Ok(serde_json::from_value(state).unwrap()) })
    }

    pub(in super::super) fn preview(
        &self,
        request: DebugContainerRequest,
    ) -> Read<DebugContainerPreview> {
        let mut previews = self.previews.lock().unwrap();
        previews.push(request.clone());
        let preview = json!({
            "reviewId": format!("review-{}", previews.len()), "target": request.target,
            "resourceVersion": "41", "container": CONTAINER, "image": request.image,
            "command": ["/bin/sh"], "profile": request.profile, "targetContainer": "app",
            "effect": "Add the ephemeral container.", "persistence": "It stays in the Pod.",
            "security": [], "admissionChanges": [], "warnings": [], "permissions": [],
        });
        Box::pin(async move { Ok(serde_json::from_value(preview).unwrap()) })
    }

    pub(in super::super) fn execute(&self, review_id: String) -> Read<DebugContainerResult> {
        self.submitted.lock().unwrap().push(review_id);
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
                "target": target, "container": CONTAINER, "submission": "accepted",
                "message": "Kubernetes added the container to the Pod.",
                "submittedAt": "2026-06-29T10:00:04Z",
            }))
            .unwrap())
        })
    }

    pub(in super::super) fn status(
        &self,
        request: &DebugContainerStatusRequest,
    ) -> Read<DebugContainerObservation> {
        assert_eq!(request.container, CONTAINER);
        self.statuses.fetch_add(1, Ordering::SeqCst);
        let replaced = self.replaced.load(Ordering::SeqCst);
        let observation = json!({
            "pod": if replaced { "replaced" } else { "current" },
            "container": self.container().filter(|_| !replaced),
            "observedAt": "2026-06-29T10:00:05Z",
        });
        Box::pin(async move { Ok(serde_json::from_value(observation).unwrap()) })
    }

    pub(in super::super) fn attach(&self, request: DebugAttachRequest) -> Read<ExecStream> {
        let summary = json!({
            "id": SESSION, "clusterContext": "mock-dev", "namespace": "payments",
            "podName": "payments-api", "container": request.container, "command": [],
            "attach": true, "stdin": true, "tty": true, "terminalCols": 80, "terminalRows": 24,
            "status": "running", "startedAt": "",
        });
        self.attached.lock().unwrap().push(request);
        if let Some(failure) = self.attach_failure.lock().unwrap().take() {
            return Box::pin(async move { Err(failure) });
        }
        let (sender, messages) = mpsc::unbounded_channel();
        *self.terminal.lock().unwrap() = Some(sender);
        Box::pin(async move {
            Ok(ExecStream::new(
                serde_json::from_value(summary).unwrap(),
                messages,
                (),
            ))
        })
    }

    /// The terminal sends its size once it is attached, and shows a refusal as its error. The
    /// scripted exec sessions of the other tests have no answer, as the `Backend` default.
    pub(in super::super) fn resize(&self, id: &str) -> Read<bool> {
        let attached = id == SESSION;
        Box::pin(async move {
            attached.then_some(true).ok_or_else(|| {
                AppError::new(
                    "Live session controls unavailable",
                    AppErrorKind::UnsupportedOperation,
                )
            })
        })
    }

    fn sent(&self) -> usize {
        self.submitted.lock().unwrap().len()
    }

    fn polls(&self) -> usize {
        self.statuses.load(Ordering::SeqCst)
    }
}

/// The `Backend` methods of `Controlled` that these controls answer.
macro_rules! controlled {
    () => {
        fn debug_container_state(
            &self,
            request: kubecove_lib::models::DebugContainerStateRequest,
        ) -> Read<kubecove_lib::models::DebugContainerState> {
            self.debug_containers.state(request.target)
        }
        fn preview_debug_container(
            &self,
            request: kubecove_lib::models::DebugContainerRequest,
        ) -> Read<kubecove_lib::models::DebugContainerPreview> {
            self.debug_containers.preview(request)
        }
        fn execute_debug_container(
            &self,
            confirmation: kubecove_lib::models::DebugContainerConfirmation,
        ) -> Read<kubecove_lib::models::DebugContainerResult> {
            self.debug_containers.execute(confirmation.review_id)
        }
        fn debug_container_status(
            &self,
            request: kubecove_lib::models::DebugContainerStatusRequest,
        ) -> Read<kubecove_lib::models::DebugContainerObservation> {
            self.debug_containers.status(&request)
        }
        fn attach_debug_container(
            &self,
            request: kubecove_lib::models::DebugAttachRequest,
        ) -> Read<kubecove_gpui::backend::ExecStream> {
            self.debug_containers.attach(request)
        }
        fn exec_resize(
            &self,
            id: String,
            _: kubecove_lib::models::PodExecTerminalSize,
        ) -> Read<bool> {
            self.debug_containers.resize(&id)
        }
    };
}
pub(crate) use controlled;

fn click(cx: &mut TestAppContext, h: AnyWindowHandle, id: &'static str) {
    step(cx, h, |w, cx| {
        scroll::reveal(w, "detail-body", id, cx);
        w.click(id, cx);
    });
}

fn expect_label(cx: &mut TestAppContext, h: AnyWindowHandle, id: &'static str, label: &str) {
    step(cx, h, |w, _| assert_eq!(w.find(id).label(), Some(label)));
}

fn expect_missing(cx: &mut TestAppContext, h: AnyWindowHandle, id: &'static str) {
    step(cx, h, |w, _| {
        assert!(w.try_find(id).is_none(), "{id} shows")
    });
}

fn wait(cx: &mut TestAppContext, seconds: u64) {
    cx.background_executor
        .advance_clock(std::time::Duration::from_secs(seconds));
    cx.run_until_parked();
}

/// Opens the Exec tab of the Pod.
fn show(cx: &mut TestAppContext, h: AnyWindowHandle) {
    step(cx, h, |w, cx| {
        w.click("resource:Pod:payments:payments-api:mock-dev", cx)
    });
    step(cx, h, |w, cx| w.click("show-exec", cx));
}

fn opened(cx: &mut TestAppContext) -> (Arc<Controlled>, AnyWindowHandle) {
    let backend = Arc::new(Controlled::default());
    backend.sessions.enabled.store(true, Ordering::SeqCst);
    backend
        .debug_containers
        .enabled
        .store(true, Ordering::SeqCst);
    let h = open(cx, backend.clone());
    show(cx, h);
    (backend, h)
}

fn review(cx: &mut TestAppContext, h: AnyWindowHandle) {
    click(cx, h, "debug-open");
    click(cx, h, "debug-review-start");
}

/// Adds a container that already runs.
fn running(cx: &mut TestAppContext) -> (Arc<Controlled>, AnyWindowHandle) {
    let (backend, h) = opened(cx);
    *backend.debug_containers.phase.lock().unwrap() = "running";
    review(cx, h);
    click(cx, h, "debug-review-submit");
    expect_label(cx, h, STATUS, "Running");
    (backend, h)
}

#[gpui_kit::test]
fn a_double_click_adds_one_debug_container(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx);
    let (send, gate) = oneshot::channel();
    *backend.debug_containers.gate.lock().unwrap() = Some(gate);
    review(cx, h);
    step(cx, h, |w, cx| {
        scroll::reveal(w, "detail-body", "debug-review-submit", cx);
        let position = w.find("debug-review-submit").bounds().center();
        w.pointer_move(position, None, cx);
        for _ in 0..2 {
            w.pointer_down(position, MouseButton::Left, cx);
            w.pointer_up(position, MouseButton::Left, cx);
        }
    });
    // No new review can start while the write runs.
    expect_missing(cx, h, "debug-open");
    expect_missing(cx, h, "debug-review-start");
    send.send(()).unwrap();
    cx.run_until_parked();
    expect_label(cx, h, "debug-submission", "Debug container added");
    assert_eq!(
        *backend.debug_containers.submitted.lock().unwrap(),
        ["review-1"]
    );
}

#[gpui_kit::test]
fn a_lost_answer_is_checked_and_never_sent_again(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx);
    *backend.debug_containers.failure.lock().unwrap() = Some(AppError::new(
        "connection closed before message completed",
        AppErrorKind::Network,
    ));
    review(cx, h);
    click(cx, h, "debug-review-submit");
    // The name from the review finds the container without its answer.
    expect_label(cx, h, STATUS, "Pending");
    expect_label(cx, h, "debug-submission", "Debug container found");
    click(cx, h, "debug-check");
    wait(cx, 30);
    assert_eq!(backend.debug_containers.sent(), 1);
}

#[gpui_kit::test]
fn an_answer_shows_after_its_detail_was_closed(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx);
    let (send, gate) = oneshot::channel();
    *backend.debug_containers.gate.lock().unwrap() = Some(gate);
    review(cx, h);
    click(cx, h, "debug-review-submit");
    step(cx, h, |w, cx| w.click("close-detail", cx));
    send.send(()).unwrap();
    cx.run_until_parked();
    show(cx, h);
    expect_label(cx, h, "debug-submission", "Debug container added");
    expect_label(cx, h, STATUS, "Pending");
    assert_eq!(backend.debug_containers.sent(), 1);
}

#[gpui_kit::test]
fn a_pending_container_is_followed_until_it_runs(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx);
    review(cx, h);
    click(cx, h, "debug-review-submit");
    expect_label(cx, h, STATUS, "Pending");
    step(cx, h, |w, _| {
        assert_eq!(w.find(ATTACH).disabled(), Some(true));
    });
    *backend.debug_containers.phase.lock().unwrap() = "running";
    wait(cx, 2);
    expect_label(cx, h, STATUS, "Running");
    step(cx, h, |w, _| assert_eq!(w.find(ATTACH).disabled(), None));
    let polls = backend.debug_containers.polls();
    wait(cx, 60);
    assert_eq!(backend.debug_containers.polls(), polls);
}

#[gpui_kit::test]
fn a_replaced_pod_ends_the_wait_and_offers_no_terminal(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx);
    review(cx, h);
    click(cx, h, "debug-review-submit");
    backend
        .debug_containers
        .replaced
        .store(true, Ordering::SeqCst);
    wait(cx, 2);
    expect_label(
        cx,
        h,
        "debug-presence",
        "The Pod was replaced. Open the new Pod to add a debug container.",
    );
    expect_missing(cx, h, ATTACH);
    expect_missing(cx, h, "debug-open");
    let polls = backend.debug_containers.polls();
    wait(cx, 60);
    assert_eq!(backend.debug_containers.polls(), polls);
}

#[gpui_kit::test]
fn a_failed_attach_is_visible_and_can_be_repeated(cx: &mut TestAppContext) {
    let (backend, h) = running(cx);
    let debug = &backend.debug_containers;
    *debug.attach_failure.lock().unwrap() = Some(AppError::new(
        "pods/attach is forbidden",
        AppErrorKind::Forbidden,
    ));
    click(cx, h, ATTACH);
    expect_label(
        cx,
        h,
        "exec-error",
        "KubeCove does not have permission for this",
    );
    step(cx, h, |w, cx| w.click("exec-restart", cx));
    assert_eq!(debug.attached.lock().unwrap().len(), 2);
    expect_missing(cx, h, "exec-error");
    // A second Attach shows the open terminal instead of joining the shell twice.
    click(cx, h, ATTACH);
    let attached = debug.attached.lock().unwrap();
    assert_eq!(attached.len(), 2);
    for request in attached.iter() {
        assert_eq!(request.container, CONTAINER);
        assert_eq!(request.target.pod_uid, "uid-api");
    }
    assert_eq!(debug.sent(), 1);
}

#[gpui_kit::test]
fn an_ended_shell_updates_the_container(cx: &mut TestAppContext) {
    let (backend, h) = running(cx);
    click(cx, h, ATTACH);
    *backend.debug_containers.phase.lock().unwrap() = "terminated";
    // Dropping the sender ends the stream, as the end of the shell does.
    drop(backend.debug_containers.terminal.lock().unwrap().take());
    cx.run_until_parked();
    expect_label(cx, h, STATUS, "Ended");
    step(cx, h, |w, _| {
        assert_eq!(w.find(ATTACH).disabled(), Some(true));
    });
}

#[gpui_kit::test]
fn a_container_without_a_shell_offers_a_debug_container(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx);
    *backend.sessions.exec_failure.lock().unwrap() = Some(AppError::new(
        r#"exec failed: unable to start container process: exec: "/bin/sh": stat /bin/sh: no such file or directory"#,
        AppErrorKind::Session,
    ));
    click(cx, h, "exec-start");
    step(cx, h, |w, cx| {
        assert!(w.try_find("exec-no-shell").is_some());
        w.click("exec-debug-container", cx);
    });
    step(cx, h, |w, _| {
        assert!(w.try_find("debug-review-start").is_some());
    });
    assert_eq!(backend.debug_containers.sent(), 0);
}

#[gpui_kit::test]
fn a_denied_exec_offers_no_debug_container(cx: &mut TestAppContext) {
    let (_, h) = opened(cx);
    click(cx, h, "exec-start");
    step(cx, h, |w, _| {
        assert!(w.try_find("exec-error").is_some());
        assert!(w.try_find("exec-no-shell").is_none());
    });
}

/// Failure mode: the next person sees the request of the previous one on the same Pod.
#[gpui_kit::test]
fn the_next_person_does_not_see_an_earlier_request(cx: &mut TestAppContext) {
    let (backend, h) = running(cx);
    expect_label(cx, h, "debug-submission", "Debug container added");
    crate::remote_account::another_person(cx, h, &backend);
    show(cx, h);
    expect_missing(cx, h, "debug-submission");
}
