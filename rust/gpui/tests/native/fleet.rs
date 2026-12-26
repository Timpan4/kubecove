//! Fleet comparison, API compatibility and certificate expiry (ADR 0055).
//!
//! Failure modes: one slow context holds the others, a read outlives the page, TLS Secrets are read
//! without the user's consent or after it ended, and labels look saved when they are not.
use super::super::argo::scroll;
use super::super::*;
use gpui_kit::AnyWindowHandle;
use kubecove_lib::models::{FleetApiReport, FleetContextReport};
use std::collections::HashMap;
use std::sync::atomic::AtomicUsize;
use tokio::sync::oneshot;

#[derive(Default)]
pub(crate) struct FleetControls {
    /// The context of each read, and whether it asked for TLS Secrets.
    reads: Mutex<Vec<(String, bool)>>,
    /// Holds the next read of a context.
    held: Mutex<HashMap<String, oneshot::Receiver<()>>>,
    cancelled: Arc<AtomicUsize>,
}

/// Counts a read that is dropped before it answers.
struct Running(Option<Arc<AtomicUsize>>);

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(cancelled) = self.0.take() {
            cancelled.fetch_add(1, Ordering::SeqCst);
        }
    }
}

impl FleetControls {
    pub(crate) fn context(
        &self,
        context: String,
        include_tls_secrets: bool,
    ) -> Read<FleetContextReport> {
        let read = (context.clone(), include_tls_secrets);
        self.reads.lock().unwrap().push(read);
        let held = self.held.lock().unwrap().remove(&context);
        let running = Running(Some(self.cancelled.clone()));
        let tls = if include_tls_secrets {
            json!({ "area": "tlsSecrets", "state": "complete", "known": 1 })
        } else {
            json!({ "area": "tlsSecrets", "state": "notRequested" })
        };
        let report = json!({
            "cluster": context, "readAt": "2026-06-29T10:00:00Z",
            "version": { "gitVersion": "v1.34.2", "minor": "1.34" },
            "workloads": { "available": 1, "unavailable": 0, "scaledToZero": 0, "unknown": 0 },
            "addOns": [], "certificates": [], "findings": [], "findingsOmitted": 0,
            "certificatesOmitted": 0, "gaps": [],
            "coverage": [{ "area": "workloads", "state": "complete", "known": 1 }, tls],
        });
        Box::pin(async move {
            // Moves the whole guard in, so it drops with the read.
            let mut running = running;
            if let Some(held) = held {
                let _ = held.await;
            }
            running.0 = None;
            Ok(serde_json::from_value(report).unwrap())
        })
    }

    pub(crate) fn apis(&self) -> Read<FleetApiReport> {
        Box::pin(async { Err(AppError::new("No API fixture", AppErrorKind::NotFound)) })
    }

    fn hold(&self, context: &str) -> oneshot::Sender<()> {
        let (release, held) = oneshot::channel();
        self.held.lock().unwrap().insert(context.to_owned(), held);
        release
    }

    fn take_reads(&self) -> Vec<(String, bool)> {
        std::mem::take(&mut self.reads.lock().unwrap())
    }
}

/// The `Backend` methods of `Controlled` that these controls answer.
macro_rules! controlled {
    () => {
        fn fleet_context(
            &self,
            context: String,
            _namespaces: Vec<String>,
            include_tls_secrets: bool,
        ) -> Read<kubecove_lib::models::FleetContextReport> {
            self.fleet.context(context, include_tls_secrets)
        }
        fn fleet_api_compatibility(
            &self,
            _context: String,
            _namespaces: Vec<String>,
            _target_version: Option<String>,
        ) -> Read<kubecove_lib::models::FleetApiReport> {
            self.fleet.apis()
        }
    };
}
pub(crate) use controlled;

fn step<R>(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    act: impl FnOnce(&mut gpui_kit::Window, &mut gpui_kit::App) -> R,
) -> R {
    let result = cx
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            act(window, cx)
        })
        .unwrap();
    cx.run_until_parked();
    result
}

fn click(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) {
    step(cx, handle, |window, cx| {
        if !window.find(id.to_owned()).visible() {
            scroll::reveal(window, "page", id, cx);
        }
        window.click(id.to_owned(), cx);
    });
}

fn label(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) -> Option<String> {
    step(cx, handle, |window, _| {
        let element = window.try_find(id.to_owned())?;
        element.label().map(str::to_owned)
    })
}

/// Opens the page of a workspace with two contexts from its overview.
fn open_fleet(cx: &mut TestAppContext, backend: Arc<Controlled>) -> AnyWindowHandle {
    backend.workspace.enabled.store(true, Ordering::SeqCst);
    backend.argo.document.lock().unwrap().workspaces =
        vec![kubecove_gpui::workspaces::SavedWorkspace {
            id: 1,
            name: "Parity mock workspace".into(),
            context: "mock-dev".into(),
            group: vec!["mock-dev".into(), "mock-other".into()],
            group_name: None,
            namespaces: vec![],
            kinds: vec![],
            updated: 1,
            reviews: vec![],
        }];
    let handle = open(cx, backend);
    click(cx, handle, "nav:Workspace Overview");
    click(cx, handle, "compare-contexts");
    handle
}

fn both(tls: bool) -> Vec<(String, bool)> {
    vec![("mock-dev".into(), tls), ("mock-other".into(), tls)]
}

#[gpui_kit::test]
fn a_slow_context_holds_no_other_and_stops_with_the_page(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    let _release = backend.fleet.hold("mock-other");
    let handle = open_fleet(cx, backend.clone());
    assert_eq!(
        label(cx, handle, "fleet-fact:mock-dev:Kubernetes").as_deref(),
        Some("Kubernetes: v1.34.2")
    );
    assert_eq!(
        label(cx, handle, "fleet-context-state:mock-other").as_deref(),
        Some("Reading mock-other")
    );
    // An unread context is missing from the count, which is no result yet.
    assert_eq!(
        label(cx, handle, "fleet-heading:Findings").as_deref(),
        Some("Findings")
    );
    assert_eq!(backend.fleet.cancelled.load(Ordering::SeqCst), 0);
    click(cx, handle, "area-back");
    assert_eq!(backend.fleet.cancelled.load(Ordering::SeqCst), 1);
}

#[gpui_kit::test]
fn tls_secrets_are_read_only_after_consent_and_until_the_page_closes(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    let handle = open_fleet(cx, backend.clone());
    assert_eq!(backend.fleet.take_reads(), both(false));

    click(cx, handle, "fleet-read-tls");
    assert_eq!(
        label(cx, handle, "fleet-dialog").as_deref(),
        Some("Read TLS Secrets?")
    );
    click(cx, handle, "fleet-dialog-cancel");
    click(cx, handle, "fleet-refresh");
    assert_eq!(backend.fleet.take_reads(), both(false), "cancelled");

    click(cx, handle, "fleet-read-tls");
    click(cx, handle, "fleet-tls-confirm");
    assert_eq!(backend.fleet.take_reads(), both(true), "confirmed");
    click(cx, handle, "fleet-refresh");
    assert_eq!(backend.fleet.take_reads(), both(true), "refreshed");

    click(cx, handle, "area-back");
    click(cx, handle, "compare-contexts");
    assert_eq!(backend.fleet.take_reads(), both(false), "opened again");
}

#[gpui_kit::test]
fn labels_that_were_not_saved_are_not_shown(cx: &mut TestAppContext) {
    const FACT: &str = "fleet-fact:mock-dev:Environment";
    let backend = Arc::new(Controlled::default());
    let handle = open_fleet(cx, backend.clone());
    let stored = || {
        let document = backend.argo.document.lock().unwrap();
        document.context_labels.get("mock-dev").cloned()
    };
    click(cx, handle, "fleet-labels:mock-dev");
    step(cx, handle, |window, cx| {
        window.click("fleet-label-environment", cx);
        window.input(" Production ", cx);
    });
    backend.shell.fail_save.store(true, Ordering::SeqCst);
    click(cx, handle, "fleet-label-save");
    assert!(label(cx, handle, "fleet-label-error").is_some());
    assert_eq!(label(cx, handle, FACT), None);

    backend.shell.fail_save.store(false, Ordering::SeqCst);
    click(cx, handle, "fleet-label-save");
    assert_eq!(label(cx, handle, "fleet-dialog"), None);
    assert_eq!(
        label(cx, handle, FACT).as_deref(),
        Some("Environment: Production")
    );
    let labels = stored().expect("the labels are stored");
    assert_eq!(labels.environment.as_deref(), Some("Production"));

    // A context without a label keeps no entry.
    click(cx, handle, "fleet-labels:mock-dev");
    step(cx, handle, |window, cx| {
        window.click("fleet-label-environment", cx);
        window.press("secondary-a", cx);
        window.press("backspace", cx);
    });
    click(cx, handle, "fleet-label-save");
    assert_eq!(stored(), None);
}
