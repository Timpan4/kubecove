//! Reviewed container file transfer (ADR 0049).
//!
//! Failure modes: a command in a container that nobody asked to browse, a second copy from a double
//! click or after a lost answer, a file replaced without consent, a copy that starts although the
//! save dialog was dismissed, one that ends with its tab, and one that outlives its Pod's detail.
//! An upload that is called cancelled while Rust still puts its file in place, a download button
//! outside a narrow pane, a refused review that can still be confirmed, and a read that overwrites the path being typed.
use super::super::argo::{scroll, step};
use super::super::*;
use gpui_kit::test::TestEventExt;
use gpui_kit::{AnyWindowHandle, MouseButton};
use kubecove_lib::models::{
    ContainerFilesListing, ContainerFilesRequest, ContainerTransfer, ContainerTransferDirection,
    ContainerTransferRequest, ContainerTransferReview, ContainerUploadSource,
};
use std::{path::PathBuf, sync::atomic::AtomicUsize, time::Duration};
use tokio::sync::oneshot;

#[derive(Default)]
pub(in super::super) struct ContainerFileControls {
    enabled: AtomicBool,
    /// Another Pod took the name `api-0`.
    replaced: AtomicBool,
    /// The upload target exists already.
    existing: AtomicBool,
    /// The save dialog is dismissed.
    dismissed: AtomicBool,
    /// Why Rust refuses the next review.
    refusal: Mutex<Option<String>>,
    reads: Mutex<Vec<String>>,
    reviews: Mutex<Vec<ContainerTransferRequest>>,
    /// The review IDs whose copy started.
    started: Mutex<Vec<String>>,
    /// Holds the answer of the next directory read.
    read_gate: Mutex<Option<oneshot::Receiver<()>>>,
    /// Holds the end of the next copy.
    gate: Mutex<Option<oneshot::Receiver<()>>>,
    /// Ends the held copy.
    release: Mutex<Option<oneshot::Sender<()>>>,
    /// Rust puts the file in place, so it refuses every cancel.
    committed: AtomicBool,
    cancels: AtomicUsize,
    /// A cancel was accepted, which the copy then reports.
    cancelled: Arc<AtomicBool>,
    /// The error of the next copy.
    failure: Mutex<Option<AppError>>,
    /// What a progress read answers. `None` for a copy that never started.
    known: Mutex<Option<ContainerTransfer>>,
    /// The copies that were dropped before they ended.
    dropped: Arc<AtomicUsize>,
}

/// Counts a copy whose future is dropped, which is what cancels it in the native backend.
struct Running {
    dropped: Arc<AtomicUsize>,
    ended: bool,
}

impl Drop for Running {
    fn drop(&mut self) {
        if !self.ended {
            self.dropped.fetch_add(1, Ordering::SeqCst);
        }
    }
}

impl ContainerFileControls {
    pub(in super::super) fn rows(&self, context: &str) -> Option<Vec<ResourceSummary>> {
        let replaced = self.replaced.load(Ordering::SeqCst);
        self.enabled.load(Ordering::SeqCst).then(|| {
            ["api-0", "api-1"]
                .map(|name| {
                    let new = replaced && name == "api-0";
                    let uid = format!("uid-{name}{}", if new { "-new" } else { "" });
                    serde_json::from_value::<ResourceSummary>(json!({
                        "kind": "Pod", "apiVersion": "v1", "cluster": context, "name": name,
                        "namespace": "payments", "age": "1d", "uid": uid,
                    }))
                    .unwrap()
                })
                .into()
        })
    }

    pub(in super::super) fn status(&self) -> Option<serde_json::Value> {
        self.enabled
            .load(Ordering::SeqCst)
            .then(|| json!({ "containerStatuses": [{ "name": "app" }, { "name": "sidecar" }] }))
    }

    pub(in super::super) fn list(
        &self,
        request: ContainerFilesRequest,
    ) -> Read<ContainerFilesListing> {
        assert_eq!(request.target.pod_uid, "uid-api-0");
        self.reads.lock().unwrap().push(request.path.clone());
        let path = match request.path.trim_end_matches('/') {
            "" => "/",
            path => path,
        };
        let gate = self.read_gate.lock().unwrap().take();
        let listing = json!({
            "path": path, "truncated": false,
            "entries": [{ "name": "notes.txt", "kind": "file", "size": 12 }],
        });
        Box::pin(async move {
            if let Some(gate) = gate {
                let _ = gate.await;
            }
            Ok(serde_json::from_value(listing).unwrap())
        })
    }

    pub(in super::super) fn review(
        &self,
        request: ContainerTransferRequest,
    ) -> Read<ContainerTransferReview> {
        let mut reviews = self.reviews.lock().unwrap();
        reviews.push(request.clone());
        if let Some(message) = self.refusal.lock().unwrap().take() {
            let refused = AppError::new(message, AppErrorKind::Validation);
            return Box::pin(async move { Err(refused) });
        }
        let existing = self.existing.load(Ordering::SeqCst);
        let id = format!("review-{}", reviews.len());
        let review = json!({
            "reviewId": (!existing || request.overwrite).then_some(id),
            "target": request.target, "direction": request.direction, "path": request.path,
            "archive": false, "fileName": "notes.txt", "size": 12,
            "sha256": request.source.map(|source| source.sha256),
            "existing": existing.then(|| json!({ "name": "notes.txt", "kind": "file", "size": 9 })),
            "overwrite": request.overwrite, "maxBytes": 536_870_912_u64,
            "effect": "Copy one file.", "warnings": [],
        });
        Box::pin(async move { Ok(serde_json::from_value(review).unwrap()) })
    }

    fn transfer(&self, id: &str, state: &str) -> ContainerTransfer {
        let request = self.reviews.lock().unwrap().last().unwrap().clone();
        serde_json::from_value(json!({
            "id": id, "target": request.target, "direction": request.direction,
            "path": request.path, "archive": false, "state": state, "transferredBytes": 6,
            "totalBytes": 12, "warnings": [], "startedAt": "2026-06-29T10:00:00Z",
        }))
        .unwrap()
    }

    pub(in super::super) fn progress(&self) -> Read<ContainerTransfer> {
        let known = self.known.lock().unwrap().clone();
        Box::pin(async move {
            known.ok_or_else(|| {
                AppError::new("This transfer has not started.", AppErrorKind::NotFound)
            })
        })
    }

    pub(in super::super) fn destination(&self) -> Read<Option<PathBuf>> {
        let dismissed = self.dismissed.load(Ordering::SeqCst);
        Box::pin(async move { Ok((!dismissed).then(|| PathBuf::from("notes.txt"))) })
    }

    pub(in super::super) fn source(&self) -> Read<ContainerUploadSource> {
        Box::pin(async {
            Ok(ContainerUploadSource {
                file_name: "notes.txt".into(),
                size: 12,
                sha256: "ab".repeat(32),
            })
        })
    }

    pub(in super::super) fn run(&self, id: String) -> Read<ContainerTransfer> {
        let completed = self.transfer(&id, "completed");
        let stopped = self.transfer(&id, "cancelled");
        let cancelled = self.cancelled.clone();
        let failure = self.failure.lock().unwrap().take();
        let gate = self.gate.lock().unwrap().take();
        if gate.is_some() {
            *self.known.lock().unwrap() = Some(self.transfer(&id, "copying"));
        }
        self.started.lock().unwrap().push(id);
        let running = Running {
            dropped: self.dropped.clone(),
            ended: false,
        };
        Box::pin(async move {
            // Moves the whole guard in, so it drops with the read.
            let mut running = running;
            if let Some(gate) = gate {
                let _ = gate.await;
            }
            running.ended = true;
            if cancelled.load(Ordering::SeqCst) {
                return Ok(stopped);
            }
            failure.map_or(Ok(completed), Err)
        })
    }

    /// Holds the next copy until `release` or an accepted cancel.
    fn hold(&self) {
        let (send, gate) = oneshot::channel();
        *self.gate.lock().unwrap() = Some(gate);
        *self.release.lock().unwrap() = Some(send);
    }

    fn release(&self) {
        let held = self.release.lock().unwrap().take();
        held.expect("a held copy").send(()).unwrap();
    }

    pub(in super::super) fn cancel(&self) -> Read<bool> {
        self.cancels.fetch_add(1, Ordering::SeqCst);
        let accepted = !self.committed.load(Ordering::SeqCst);
        if accepted {
            self.cancelled.store(true, Ordering::SeqCst);
            self.release();
        }
        Box::pin(async move { Ok(accepted) })
    }

    fn cancels(&self) -> usize {
        self.cancels.load(Ordering::SeqCst)
    }

    fn fail(&self, message: &str, kind: AppErrorKind) {
        *self.failure.lock().unwrap() = Some(AppError::new(message, kind));
    }

    fn started(&self) -> Vec<String> {
        self.started.lock().unwrap().clone()
    }

    fn dropped(&self) -> usize {
        self.dropped.load(Ordering::SeqCst)
    }
}

/// The `Backend` methods of `Controlled` that these controls answer.
macro_rules! controlled {
    () => {
        fn container_files(
            &self,
            request: kubecove_lib::models::ContainerFilesRequest,
        ) -> Read<kubecove_lib::models::ContainerFilesListing> {
            self.container_files.list(request)
        }
        fn review_container_transfer(
            &self,
            request: kubecove_lib::models::ContainerTransferRequest,
        ) -> Read<kubecove_lib::models::ContainerTransferReview> {
            self.container_files.review(request)
        }
        fn container_transfer(&self, _: String) -> Read<kubecove_lib::models::ContainerTransfer> {
            self.container_files.progress()
        }
        fn cancel_container_transfer(&self, _: String) -> Read<bool> {
            self.container_files.cancel()
        }
        fn pick_container_upload(&self) -> Read<Option<std::path::PathBuf>> {
            Box::pin(async { Ok(Some("notes.txt".into())) })
        }
        fn pick_container_download(&self, _: String) -> Read<Option<std::path::PathBuf>> {
            self.container_files.destination()
        }
        fn container_upload_source(
            &self,
            _: std::path::PathBuf,
        ) -> Read<kubecove_lib::models::ContainerUploadSource> {
            self.container_files.source()
        }
        fn download_container_file(
            &self,
            review_id: String,
            _: std::path::PathBuf,
        ) -> Read<kubecove_lib::models::ContainerTransfer> {
            self.container_files.run(review_id)
        }
        fn upload_container_file(
            &self,
            review_id: String,
            _: std::path::PathBuf,
        ) -> Read<kubecove_lib::models::ContainerTransfer> {
            self.container_files.run(review_id)
        }
    };
}
pub(in super::super) use controlled;

const DOWNLOAD: &str = "container-file-download:notes.txt";
const PATH: &str = "container-files-path";
const UPLOAD: &str = "container-files-upload";
const CONFIRM: &str = "container-review-confirm";
const STATUS: &str = "container-transfer-status";

fn click(cx: &mut TestAppContext, h: AnyWindowHandle, id: &'static str) {
    step(cx, h, |w, cx| {
        scroll::reveal(w, "detail-body", id, cx);
        w.click(id, cx);
    });
}

/// Clicks a control of the review dialog.
fn answer(cx: &mut TestAppContext, h: AnyWindowHandle, id: &'static str) {
    step(cx, h, |w, cx| w.click(id, cx));
}

fn show(cx: &mut TestAppContext, h: AnyWindowHandle, name: &str) {
    let row = format!("resource:Pod:payments:{name}:mock-dev");
    step(cx, h, |w, cx| w.click(row, cx));
}

fn opened(cx: &mut TestAppContext) -> (Arc<Controlled>, AnyWindowHandle) {
    let backend = Arc::new(Controlled::default());
    backend
        .container_files
        .enabled
        .store(true, Ordering::SeqCst);
    let h = open(cx, backend.clone());
    show(cx, h, "api-0");
    (backend, h)
}

fn browsed(cx: &mut TestAppContext) -> (Arc<Controlled>, AnyWindowHandle) {
    let (backend, h) = opened(cx);
    click(cx, h, "container-files-open");
    (backend, h)
}

fn expect_label(cx: &mut TestAppContext, h: AnyWindowHandle, id: &'static str, label: &str) {
    step(cx, h, |w, _| assert_eq!(w.find(id).label(), Some(label)));
}

fn expect_shown(cx: &mut TestAppContext, h: AnyWindowHandle, id: &'static str, shown: bool) {
    step(cx, h, |w, _| {
        assert_eq!(w.try_find(id).is_some(), shown, "{id}");
    });
}

#[gpui_kit::test]
fn nothing_runs_in_a_container_before_the_user_browses(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx);
    step(cx, h, |w, cx| w.click("show-yaml", cx));
    step(cx, h, |w, cx| w.click("show-details", cx));
    assert!(backend.container_files.reads.lock().unwrap().is_empty());
    click(cx, h, "container-files-open");
    assert_eq!(*backend.container_files.reads.lock().unwrap(), ["/"]);
}

#[gpui_kit::test]
fn a_double_click_starts_one_upload(cx: &mut TestAppContext) {
    let (backend, h) = browsed(cx);
    click(cx, h, UPLOAD);
    step(cx, h, |w, cx| {
        let position = w.find(CONFIRM).bounds().center();
        w.pointer_move(position, None, cx);
        for _ in 0..2 {
            w.pointer_down(position, MouseButton::Left, cx);
            w.pointer_up(position, MouseButton::Left, cx);
        }
    });
    assert_eq!(backend.container_files.started(), ["review-1"]);
    // The fixture returns no checksum verification with the completed transfer.
    expect_label(cx, h, STATUS, "Completed, unverified");
    // The open directory now holds the new file.
    assert_eq!(*backend.container_files.reads.lock().unwrap(), ["/", "/"]);
}

#[gpui_kit::test]
fn a_dismissed_save_dialog_starts_nothing_and_keeps_the_review(cx: &mut TestAppContext) {
    let (backend, h) = browsed(cx);
    let files = &backend.container_files;
    files.dismissed.store(true, Ordering::SeqCst);
    click(cx, h, DOWNLOAD);
    answer(cx, h, CONFIRM);
    assert!(files.started().is_empty());
    files.dismissed.store(false, Ordering::SeqCst);
    answer(cx, h, CONFIRM);
    assert_eq!(files.started(), ["review-1"]);
    assert_eq!(files.reviews.lock().unwrap().len(), 1);
    expect_shown(cx, h, "container-review-title", false);
}

#[gpui_kit::test]
fn a_refused_download_cannot_be_confirmed(cx: &mut TestAppContext) {
    let (backend, h) = browsed(cx);
    let files = &backend.container_files;
    let reason = "/etc contains Secret volume credentials (/etc/credentials). KubeCove does not copy Secret values out of a container. Download a narrower directory instead.";
    *files.refusal.lock().unwrap() = Some(reason.to_owned());
    click(cx, h, DOWNLOAD);
    step(cx, h, |w, _| {
        let error = w.find("container-review-error");
        assert_eq!(error.description(), Some(reason));
    });
    expect_shown(cx, h, CONFIRM, false);
    expect_shown(cx, h, "container-review-overwrite", false);
    answer(cx, h, "container-review-cancel");
    assert!(files.started().is_empty());
    // The refusal belongs to that path only.
    click(cx, h, DOWNLOAD);
    answer(cx, h, CONFIRM);
    assert_eq!(files.started(), ["review-2"]);
}

fn type_path(cx: &mut TestAppContext, h: AnyWindowHandle, path: &'static str) {
    click(cx, h, PATH);
    step(cx, h, |w, cx| {
        w.press("secondary-a", cx);
        w.input(path, cx);
    });
}

fn expect_path(cx: &mut TestAppContext, h: AnyWindowHandle, path: &str) {
    step(cx, h, |w, _| assert_eq!(w.find(PATH).value(), Some(path)));
}

#[gpui_kit::test]
fn the_path_field_shows_the_listed_path_but_keeps_newer_typing(cx: &mut TestAppContext) {
    let (backend, h) = browsed(cx);
    type_path(cx, h, "/app/");
    step(cx, h, |w, cx| w.press("enter", cx));
    expect_path(cx, h, "/app");
    let (answer, gate) = oneshot::channel();
    *backend.container_files.read_gate.lock().unwrap() = Some(gate);
    type_path(cx, h, "/etc/");
    step(cx, h, |w, cx| w.press("enter", cx));
    type_path(cx, h, "/tmp");
    answer.send(()).unwrap();
    cx.run_until_parked();
    expect_label(cx, h, "container-files-list", "Files in /etc");
    expect_path(cx, h, "/tmp");
}

#[gpui_kit::test]
fn an_existing_file_needs_consent_and_a_second_review(cx: &mut TestAppContext) {
    let (backend, h) = browsed(cx);
    let files = &backend.container_files;
    files.existing.store(true, Ordering::SeqCst);
    click(cx, h, UPLOAD);
    expect_label(cx, h, CONFIRM, "Upload and replace");
    answer(cx, h, CONFIRM);
    assert!(files.started().is_empty());
    answer(cx, h, "container-review-overwrite");
    answer(cx, h, CONFIRM);
    assert_eq!(files.started(), ["review-2"]);
    let reviews = files.reviews.lock().unwrap();
    let overwrite: Vec<_> = reviews.iter().map(|review| review.overwrite).collect();
    assert_eq!(overwrite, [false, true]);
    assert_eq!(reviews[1].source, reviews[0].source);
    assert_eq!(reviews[1].direction, ContainerTransferDirection::Upload);
}

#[gpui_kit::test]
fn an_upload_with_a_lost_answer_is_unconfirmed_and_not_sent_again(cx: &mut TestAppContext) {
    let (backend, h) = browsed(cx);
    let files = &backend.container_files;
    files.hold();
    files.fail("The connection closed.", AppErrorKind::Network);
    click(cx, h, UPLOAD);
    answer(cx, h, CONFIRM);
    expect_label(cx, h, STATUS, "Copying, 50%");
    files.release();
    cx.run_until_parked();
    expect_label(cx, h, STATUS, "Not confirmed");
    // The only offer is another look at the directory.
    click(cx, h, "container-transfer-check");
    assert_eq!(*files.reads.lock().unwrap(), ["/", "/"]);
    assert_eq!(files.started(), ["review-1"]);
}

#[gpui_kit::test]
fn an_upload_that_rust_refused_to_start_is_not_called_unconfirmed(cx: &mut TestAppContext) {
    let (backend, h) = browsed(cx);
    let refused = "Nothing was copied. The review was already used.";
    let files = &backend.container_files;
    files.fail(refused, AppErrorKind::ConfirmationRequired);
    click(cx, h, UPLOAD);
    answer(cx, h, CONFIRM);
    expect_label(cx, h, STATUS, "Failed");
    expect_label(cx, h, "container-transfer-detail", refused);
    assert_eq!(files.started(), ["review-1"]);
}

#[gpui_kit::test]
fn a_transfer_survives_a_tab_switch_and_ends_with_its_detail(cx: &mut TestAppContext) {
    let (backend, h) = browsed(cx);
    let files = &backend.container_files;
    files.hold();
    click(cx, h, DOWNLOAD);
    answer(cx, h, CONFIRM);
    step(cx, h, |w, cx| w.click("show-yaml", cx));
    step(cx, h, |w, cx| w.click("show-details", cx));
    expect_label(cx, h, STATUS, "Copying, 50%");
    assert_eq!(files.dropped(), 0);
    show(cx, h, "api-1");
    assert_eq!(files.dropped(), 1);
    expect_shown(cx, h, "container-transfer", false);
}

/// Another Pod takes the name of the open one.
fn replace_pod(cx: &mut TestAppContext, backend: &Controlled) {
    backend
        .container_files
        .replaced
        .store(true, Ordering::SeqCst);
    backend.live.change("Pod", "api-0");
    // The watched rows settle, then the next progress read compares the Pod.
    for _ in 0..2 {
        cx.background_executor
            .advance_clock(Duration::from_millis(500));
        cx.run_until_parked();
    }
}

#[gpui_kit::test]
fn a_transfer_stops_when_another_pod_takes_the_name(cx: &mut TestAppContext) {
    let (backend, h) = browsed(cx);
    let files = &backend.container_files;
    files.hold();
    click(cx, h, DOWNLOAD);
    answer(cx, h, CONFIRM);
    replace_pod(cx, &backend);
    // The copy is cancelled and then answers. Dropping it would lose that answer.
    assert_eq!((files.cancels(), files.dropped()), (1, 0));
    expect_label(cx, h, STATUS, "Cancelled");
    let reason = "The Pod was replaced, so this transfer was stopped.";
    expect_label(cx, h, "container-transfer-detail", reason);
    // The section does not offer the new Pod's files under the old one.
    expect_shown(cx, h, "container-files-blocked", true);
    expect_shown(cx, h, UPLOAD, false);
}

#[gpui_kit::test]
fn an_upload_being_put_in_place_shows_its_real_end_after_the_pod_was_replaced(
    cx: &mut TestAppContext,
) {
    let (backend, h) = browsed(cx);
    let files = &backend.container_files;
    files.committed.store(true, Ordering::SeqCst);
    files.hold();
    click(cx, h, UPLOAD);
    answer(cx, h, CONFIRM);
    replace_pod(cx, &backend);
    assert!(files.cancels() > 0);
    assert_eq!(files.dropped(), 0);
    expect_label(cx, h, STATUS, "Copying, 50%");
    files.release();
    cx.run_until_parked();
    expect_label(cx, h, STATUS, "Completed, unverified");
    expect_shown(cx, h, "container-transfer-detail", false);
    // The old Pod's directory is not read again.
    assert_eq!(*files.reads.lock().unwrap(), ["/"]);
}

#[gpui_kit::test]
fn the_download_button_stays_in_the_narrowest_pane(cx: &mut TestAppContext) {
    let (_backend, h) = browsed(cx);
    cx.simulate_window_resize(h, size(px(1280.), px(800.)));
    step(cx, h, |w, cx| {
        w.click("detail-resize", cx);
        w.press("home", cx);
    });
    step(cx, h, |w, cx| {
        scroll::reveal(w, "detail-body", DOWNLOAD, cx);
        let list = w.find("container-files-list").bounds();
        assert!(w.find(DOWNLOAD).bounds().right() <= list.right());
        w.click(DOWNLOAD, cx);
    });
    expect_shown(cx, h, CONFIRM, true);
}
