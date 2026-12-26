//! Failure modes: a Plan that starts twice, an earlier run that is taken for a lost one, a run that
//! moves backwards or claims more than the backend said, picks that outlive their object or scope,
//! and a dialog that the keyboard cannot use or leave.
use super::super::argo::step;
use super::super::*;
use gpui_kit::test::TestEventExt;
use gpui_kit::{AnyWindowHandle, Modifiers, MouseButton};
use kubecove_lib::models::{PlanConfirmation, PlanIntent, PlanPreview, PlanRequest, PlanRun};
use std::collections::VecDeque;
use tokio::sync::oneshot;

const START_LOST: &str = "The answer was lost, so this Plan may or may not have started. KubeCove does not start it again. Check again, and check the objects before you start a new review.";
const REFUSED: &str = "Nothing was started. The Plan review expired.";

/// A Pod's name and UID.
type PodName = (&'static str, Option<&'static str>);

#[derive(Default)]
pub(in super::super) struct PlanControls {
    /// The names and UIDs of the listed Pods.
    rows: Mutex<Option<Vec<PodName>>>,
    previews: Mutex<Vec<PlanRequest>>,
    /// The review IDs that were sent to start.
    started: Mutex<Vec<String>>,
    /// Holds the answer to the next start.
    gate: Mutex<Option<oneshot::Receiver<()>>>,
    /// The error of the next start, which then leaves no run.
    failure: Mutex<Option<AppError>>,
    /// What the session has, the newest first.
    runs: Mutex<Vec<PlanRun>>,
    /// The next reads of a run. After them a read answers from `runs`.
    reads: Mutex<VecDeque<PlanRun>>,
}

fn answer<T: Send + 'static>(result: Result<T, AppError>) -> Read<T> {
    Box::pin(async move { result })
}

fn run(id: &str, state: &str, items: &[&str]) -> PlanRun {
    let items: Vec<_> = items
        .iter()
        .enumerate()
        .map(|(index, state)| {
            json!({
                "id": format!("item-{index}"), "operation": "delete", "state": state,
                "target": {"apiVersion": "v1", "kind": "Pod", "namespace": "web", "name": format!("pod-{index}")},
            })
        })
        .collect();
    serde_json::from_value(json!({
        "runId": id, "kind": "bulkAction", "clusterContext": "mock-dev", "inputDigest": "digest",
        "state": state, "items": items, "startedAt": "2026-06-29T10:00:00Z",
    }))
    .unwrap()
}

impl PlanControls {
    pub(in super::super) fn rows(&self, context: &str) -> Option<Vec<ResourceSummary>> {
        let rows = self.rows.lock().unwrap().clone()?;
        let summaries = rows.into_iter().map(|(name, uid)| {
            serde_json::from_value(json!({
                "kind": "Pod", "apiVersion": "v1", "cluster": context, "name": name,
                "namespace": "web", "age": "1d", "uid": uid,
            }))
            .unwrap()
        });
        Some(summaries.collect())
    }

    pub(in super::super) fn preview(&self, request: PlanRequest) -> Read<PlanPreview> {
        let mut previews = self.previews.lock().unwrap();
        // Other intents get a Plan without steps.
        let (kind, targets) = match &request.intent {
            PlanIntent::BulkAction { targets, .. } => ("bulkAction", targets.as_slice()),
            PlanIntent::Manifests { .. } => ("manifests", [].as_slice()),
            _ => panic!("this intent is not scripted"),
        };
        let items: Vec<_> = targets
            .iter()
            .enumerate()
            .map(|(index, target)| {
                json!({
                    "id": format!("item-{index}"), "operation": "delete", "review": "ready",
                    "target": target.object, "effect": "Delete it.", "uid": target.uid,
                    "notices": [],
                })
            })
            .collect();
        let preview = json!({
            "reviewId": format!("review-{}", previews.len() + 1), "kind": kind,
            "clusterContext": request.cluster_context, "inputDigest": "digest",
            "onFailure": request.on_failure, "items": items, "notices": [],
        });
        previews.push(request);
        answer(Ok(serde_json::from_value(preview).unwrap()))
    }

    pub(in super::super) fn start(&self, confirmation: PlanConfirmation) -> Read<PlanRun> {
        let mut started = self.started.lock().unwrap();
        started.push(confirmation.review_id.clone());
        let gate = self.gate.lock().unwrap().take();
        let result = match self.failure.lock().unwrap().take() {
            Some(error) => Err(error),
            None => {
                let run = run(&confirmation.review_id, "running", &["running", "pending"]);
                self.runs.lock().unwrap().insert(0, run.clone());
                Ok(run)
            }
        };
        Box::pin(async move {
            if let Some(gate) = gate {
                let _ = gate.await;
            }
            result
        })
    }

    pub(in super::super) fn run(&self, id: &str) -> Read<PlanRun> {
        if let Some(run) = self.reads.lock().unwrap().pop_front() {
            return answer(Ok(run));
        }
        let runs = self.runs.lock().unwrap();
        let found = runs.iter().find(|run| run.run_id == id).cloned();
        answer(found.ok_or_else(|| {
            AppError::new("This session has no such Plan run.", AppErrorKind::NotFound)
        }))
    }

    pub(in super::super) fn runs(&self) -> Read<Vec<PlanRun>> {
        answer(Ok(self.runs.lock().unwrap().clone()))
    }

    fn starts(&self) -> usize {
        self.started.lock().unwrap().len()
    }
}

macro_rules! controlled {
    () => {
        fn preview_plan(
            &self,
            request: kubecove_lib::models::PlanRequest,
        ) -> Read<kubecove_lib::models::PlanPreview> {
            self.plans.preview(request)
        }
        fn start_plan(
            &self,
            confirmation: kubecove_lib::models::PlanConfirmation,
        ) -> Read<kubecove_lib::models::PlanRun> {
            self.plans.start(confirmation)
        }
        fn plan_run(
            &self,
            request: kubecove_lib::models::PlanRunRequest,
        ) -> Read<kubecove_lib::models::PlanRun> {
            self.plans.run(&request.run_id)
        }
        fn plan_runs(&self) -> Read<Vec<kubecove_lib::models::PlanRun>> {
            self.plans.runs()
        }
    };
}
pub(crate) use controlled;

fn select_id(name: &str) -> String {
    format!("select:Pod:web:{name}:mock-dev")
}

fn click(cx: &mut TestAppContext, h: AnyWindowHandle, id: impl Into<String>) {
    let id = id.into();
    step(cx, h, |w, cx| w.click(id, cx));
}

fn press(cx: &mut TestAppContext, h: AnyWindowHandle, key: &str) {
    step(cx, h, |w, cx| w.press(key, cx));
}

fn wait(cx: &mut TestAppContext, h: AnyWindowHandle, seconds: u64) {
    cx.background_executor
        .advance_clock(std::time::Duration::from_secs(seconds));
    cx.run_until_parked();
    step(cx, h, |_, _| {});
}

fn expect_label(cx: &mut TestAppContext, h: AnyWindowHandle, id: &'static str, label: &str) {
    step(cx, h, |w, _| {
        let element = w.try_find(id).unwrap_or_else(|| panic!("{id} is missing"));
        assert_eq!(element.label(), Some(label), "{id}");
    });
}

fn expect_missing(cx: &mut TestAppContext, h: AnyWindowHandle, id: &'static str) {
    step(cx, h, |w, _| {
        assert!(w.try_find(id).is_none(), "{id} shows");
    });
}

fn focused(cx: &mut TestAppContext, h: AnyWindowHandle) -> Option<String> {
    let mut id = None;
    step(cx, h, |w, cx| {
        id = kubecove_gpui::focused_control(w, cx).map(|id| id.to_string());
    });
    id
}

fn tab_to(cx: &mut TestAppContext, h: AnyWindowHandle, target: &str) {
    let mut passed = Vec::new();
    loop {
        press(cx, h, "tab");
        let id = focused(cx, h);
        if id.as_deref() == Some(target) {
            return;
        }
        assert!(passed.len() < 250, "Tab never reached {target}: {passed:?}");
        passed.push(id);
    }
}

/// A table with four Pods. The third has no UID.
fn opened(cx: &mut TestAppContext) -> (Arc<Controlled>, AnyWindowHandle) {
    let backend = Arc::new(Controlled::default());
    *backend.plans.rows.lock().unwrap() = Some(vec![
        ("pod-0", Some("uid-0")),
        ("pod-1", Some("uid-1")),
        ("pod-2", None),
        ("pod-3", Some("uid-3")),
    ]);
    let h = open(cx, backend.clone());
    (backend, h)
}

/// Picks two Pods and reviews their deletion.
fn reviewed(cx: &mut TestAppContext) -> (Arc<Controlled>, AnyWindowHandle) {
    let (backend, h) = opened(cx);
    click(cx, h, select_id("pod-0"));
    click(cx, h, select_id("pod-1"));
    click(cx, h, "bulk-action:delete");
    expect_label(cx, h, "plan-confirm", "Delete 2 objects");
    (backend, h)
}

#[gpui_kit::test]
fn a_double_click_starts_a_plan_once(cx: &mut TestAppContext) {
    let (backend, h) = reviewed(cx);
    let (send, gate) = oneshot::channel();
    *backend.plans.gate.lock().unwrap() = Some(gate);
    step(cx, h, |w, cx| {
        let position = w.find("plan-confirm").bounds().center();
        w.pointer_move(position, None, cx);
        for _ in 0..2 {
            w.pointer_down(position, MouseButton::Left, cx);
            w.pointer_up(position, MouseButton::Left, cx);
        }
    });
    // Leaving now would lose the answer.
    press(cx, h, "escape");
    expect_label(cx, h, "plan-confirm", "Starting");
    send.send(()).unwrap();
    cx.run_until_parked();
    expect_label(cx, h, "plan-dialog", "Bulk delete progress");
    assert_eq!(*backend.plans.started.lock().unwrap(), ["review-1"]);
    // The same objects need a new choice.
    expect_missing(cx, h, "bulk-bar");
}

#[gpui_kit::test]
fn a_lost_start_is_looked_up_and_never_sent_again(cx: &mut TestAppContext) {
    let (backend, h) = reviewed(cx);
    let earlier = run("earlier", "completed", &["applied", "applied"]);
    backend.plans.runs.lock().unwrap().push(earlier);
    let lost = AppError::new("connection closed", AppErrorKind::Network);
    *backend.plans.failure.lock().unwrap() = Some(lost);
    click(cx, h, "plan-confirm");
    // The earlier run has the same input, but it is not the answer.
    expect_label(cx, h, "plan-error", START_LOST);
    expect_missing(cx, h, "plan-confirm");
    expect_missing(cx, h, "plan-review-again");
    click(cx, h, "plan-look-again");
    expect_label(cx, h, "plan-error", START_LOST);
    let concurrent = run("other-review", "running", &["running", "pending"]);
    backend.plans.runs.lock().unwrap().insert(0, concurrent);
    click(cx, h, "plan-look-again");
    expect_label(cx, h, "plan-error", START_LOST);
    let late = run("review-1", "running", &["running", "pending"]);
    backend.plans.runs.lock().unwrap().insert(0, late);
    click(cx, h, "plan-look-again");
    expect_label(cx, h, "plan-status", "In progress");
    assert_eq!(backend.plans.starts(), 1);
}

#[gpui_kit::test]
fn a_refused_start_needs_a_new_review(cx: &mut TestAppContext) {
    let (backend, h) = reviewed(cx);
    let refusal = AppError::new(REFUSED, AppErrorKind::ConfirmationRequired);
    *backend.plans.failure.lock().unwrap() = Some(refusal);
    click(cx, h, "plan-confirm");
    expect_label(cx, h, "plan-error", REFUSED);
    expect_missing(cx, h, "plan-confirm");
    click(cx, h, "plan-review-again");
    click(cx, h, "plan-confirm");
    assert_eq!(
        *backend.plans.started.lock().unwrap(),
        ["review-1", "review-2"]
    );
}

#[gpui_kit::test]
fn a_hidden_run_is_followed_and_never_moves_back(cx: &mut TestAppContext) {
    let (backend, h) = reviewed(cx);
    click(cx, h, "plan-confirm");
    click(cx, h, "plan-close");
    expect_missing(cx, h, "plan-dialog");
    expect_label(cx, h, "plan-notice-state", "In progress");
    backend.plans.reads.lock().unwrap().extend([
        run("review-1", "stopping", &["applied", "running"]),
        run("review-1", "running", &["running", "pending"]),
    ]);
    wait(cx, h, 1);
    expect_label(cx, h, "plan-notice-counts", "1 applied, 1 in progress");
    // An answer that was read earlier arrives later.
    wait(cx, h, 1);
    expect_label(cx, h, "plan-notice-counts", "1 applied, 1 in progress");
    expect_label(
        cx,
        h,
        "plan-notice-state",
        "Stopping after the current object",
    );
    let ended = run("review-1", "stopped", &["applied", "notStarted"]);
    *backend.plans.runs.lock().unwrap() = vec![ended];
    wait(cx, h, 1);
    expect_label(cx, h, "plan-notice-state", "Stopped before the end");
    click(cx, h, "plan-notice-show");
    expect_label(cx, h, "plan-dialog", "Bulk delete result");
}

#[gpui_kit::test]
fn a_run_that_the_backend_lost_leaves_open_objects_unconfirmed(cx: &mut TestAppContext) {
    let (backend, h) = reviewed(cx);
    click(cx, h, "plan-confirm");
    let read = run("review-1", "running", &["applied", "running"]);
    backend.plans.reads.lock().unwrap().push_back(read);
    wait(cx, h, 1);
    backend.plans.runs.lock().unwrap().clear();
    wait(cx, h, 1);
    expect_label(cx, h, "plan-status", "Result not known");
    expect_label(cx, h, "plan-counts", "1 applied, 1 unconfirmed");
    assert_eq!(backend.plans.starts(), 1);
}

#[gpui_kit::test]
fn a_pick_ends_with_its_object_and_its_scope(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx);
    // The row without a UID stays out of the range.
    click(cx, h, select_id("pod-0"));
    step(cx, h, |w, cx| {
        assert_eq!(w.find(select_id("pod-2")).disabled(), Some(true));
        let shift = Modifiers {
            shift: true,
            ..Default::default()
        };
        w.click_with_modifiers(select_id("pod-3"), shift, cx);
    });
    expect_label(cx, h, "bulk-count", "3 selected");
    // Another object took the name of the first one, and the last one is gone.
    *backend.plans.rows.lock().unwrap() =
        Some(vec![("pod-0", Some("uid-new")), ("pod-1", Some("uid-1"))]);
    refresh(cx, h);
    cx.run_until_parked();
    expect_label(cx, h, "bulk-count", "1 selected");
    click(cx, h, "bulk-action:delete");
    {
        let previews = backend.plans.previews.lock().unwrap();
        let PlanIntent::BulkAction { targets, .. } = &previews[0].intent else {
            panic!("a bulk action was reviewed");
        };
        let uids: Vec<_> = targets.iter().map(|target| target.uid.as_str()).collect();
        assert_eq!(uids, ["uid-1"]);
    }
    click(cx, h, "plan-cancel");
    expect_label(cx, h, "bulk-count", "1 selected");
    click(cx, h, "nav:Workloads");
    expect_missing(cx, h, "bulk-bar");
}

#[gpui_kit::test]
fn the_keyboard_picks_rows_and_stays_in_the_dialog(cx: &mut TestAppContext) {
    let (_backend, h) = opened(cx);
    tab_to(cx, h, &select_id("pod-0"));
    press(cx, h, "space");
    press(cx, h, "shift-down");
    expect_label(cx, h, "bulk-count", "2 selected");
    // The arrow passes the row that cannot be picked.
    press(cx, h, "down");
    assert_eq!(focused(cx, h), Some(select_id("pod-3")));
    tab_to(cx, h, "bulk-action:delete");
    press(cx, h, "enter");
    for stop in ["plan-cancel", "plan-confirm", "plan-cancel"] {
        tab_to(cx, h, stop);
    }
    press(cx, h, "escape");
    expect_missing(cx, h, "plan-dialog");
}

/// Failure mode: a run of the previous person stays on screen for the next one.
#[gpui_kit::test]
fn the_next_person_does_not_see_an_earlier_run(cx: &mut TestAppContext) {
    let (backend, h) = reviewed(cx);
    click(cx, h, "plan-confirm");
    click(cx, h, "plan-close");
    expect_label(cx, h, "plan-notice-state", "In progress");
    // Another session has none of this one's runs.
    backend.plans.runs.lock().unwrap().clear();
    crate::remote_account::another_person(cx, h, &backend);
    expect_missing(cx, h, "plan-notice-state");
}
