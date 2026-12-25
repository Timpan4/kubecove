//! Failure mode: the server ends a session first, so the client signs out of a session that is no
//! longer live and keeps the details that the previous person had open.
use super::argo::step;
use super::*;
use gpui_kit::AnyWindowHandle;
use kubecove_gpui::backend::RemoteConnectionSummary;
use kubecove_host::remote::{RemoteAuthMode, RemoteSessionState};
use tokio::sync::watch;

const ROW: &str = "resource:Deployment:payments:payments-api:mock-dev";

pub(super) struct RemoteControls {
    /// The session state of the selected server. `None` uses the local kubeconfig.
    state: Mutex<Option<RemoteSessionState>>,
    changes: watch::Sender<u64>,
    /// The host selected another server without a change signal.
    moved: AtomicBool,
}

impl Default for RemoteControls {
    fn default() -> Self {
        Self {
            state: Mutex::default(),
            changes: watch::channel(0).0,
            moved: AtomicBool::default(),
        }
    }
}

impl RemoteControls {
    fn summary(&self) -> Option<RemoteConnectionSummary> {
        let session_state = (*self.state.lock().unwrap())?;
        Some(RemoteConnectionSummary {
            server_url: if self.moved.load(Ordering::SeqCst) {
                "https://other.example.com".into()
            } else {
                "https://kubecove.example.com".into()
            },
            server_version: "0.13.0".into(),
            session_grace_seconds: 300,
            connected: session_state == RemoteSessionState::Connected,
            credential_store: None,
            auth_mode: RemoteAuthMode::Oidc,
            session_state,
            sign_in_memory_only: false,
            sign_in_not_deleted: false,
            access_refusal: None,
        })
    }
    pub(super) fn status(&self) -> Read<Option<RemoteConnectionSummary>> {
        let summary = self.summary();
        Box::pin(async move { Ok(summary) })
    }
    pub(super) fn sign_out(&self) -> Read<RemoteConnectionSummary> {
        *self.state.lock().unwrap() = Some(RemoteSessionState::SignInRequired);
        let summary = self.summary().unwrap();
        Box::pin(async move { Ok(summary) })
    }
    pub(super) fn sign_in(&self) -> Read<Option<RemoteConnectionSummary>> {
        *self.state.lock().unwrap() = Some(RemoteSessionState::Connected);
        self.status()
    }
    pub(super) fn changes(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }
    fn signal(&self, state: RemoteSessionState) {
        *self.state.lock().unwrap() = Some(state);
        self.changes.send_modify(|count| *count += 1);
    }
}

/// The `Backend` methods of `Controlled` that these controls answer.
macro_rules! controlled {
    () => {
        fn remote_status(&self) -> Read<Option<kubecove_gpui::backend::RemoteConnectionSummary>> {
            self.remote.status()
        }
        fn remote_sign_out(&self) -> Read<kubecove_gpui::backend::RemoteConnectionSummary> {
            self.remote.sign_out()
        }
        fn remote_sign_in(&self) -> Read<Option<kubecove_gpui::backend::RemoteConnectionSummary>> {
            self.remote.sign_in()
        }
        fn remote_session_changes(&self) -> tokio::sync::watch::Receiver<u64> {
            self.remote.changes()
        }
    };
}
pub(super) use controlled;

fn shows(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) -> bool {
    let id = id.to_owned();
    let mut shown = false;
    step(cx, handle, |window, _| {
        shown = window.try_find(id).is_some();
    });
    shown
}

fn detail_is_open(cx: &mut TestAppContext, handle: AnyWindowHandle) -> bool {
    shows(cx, handle, "close-detail")
}

fn sign_out_after(cx: &mut TestAppContext, ended: RemoteSessionState) {
    let backend = Arc::new(Controlled::default());
    *backend.remote.state.lock().unwrap() = Some(RemoteSessionState::Connected);
    let handle = open(cx, backend.clone());
    // Settings reads the selected server.
    for id in ["open-settings", "settings-back", ROW] {
        step(cx, handle, |window, cx| window.click(id, cx));
    }
    assert!(detail_is_open(cx, handle));

    backend.remote.signal(ended);
    cx.run_until_parked();
    step(cx, handle, |window, cx| {
        window.click("remote-content-notice-button:Sign out", cx)
    });
    step(cx, handle, |window, _| {
        assert!(
            window
                .try_find("remote-content-notice-button:Sign in")
                .is_some()
        );
    });
    assert!(!detail_is_open(cx, handle), "{ended:?} kept the details");
}

#[gpui_kit::test]
fn signing_out_after_an_access_change_closes_the_details(cx: &mut TestAppContext) {
    sign_out_after(cx, RemoteSessionState::AccessChanged);
}

#[gpui_kit::test]
fn signing_out_after_a_refusal_closes_the_details(cx: &mut TestAppContext) {
    sign_out_after(cx, RemoteSessionState::AccessRefused);
}

/// The next person reads nothing on this page, so anything it shows is the previous person's.
fn next_person_sees_nothing(cx: &mut TestAppContext, page: &'static str, item: &str) {
    let backend = Arc::new(Controlled::with_forwards());
    backend.rows.show(live_motion::Rows::After);
    *backend.remote.state.lock().unwrap() = Some(RemoteSessionState::Connected);
    *backend.pages.releases.lock().unwrap() = vec![
        serde_json::from_value(json!({
            "cluster": "mock-dev", "name": "ledger", "namespace": "payments", "age": "1d",
            "storageKind": "Secret", "storageName": "sh.helm.release.v1.ledger.v1",
        }))
        .unwrap(),
    ];
    let handle = open(cx, backend.clone());
    for id in ["open-settings", "settings-back", page] {
        step(cx, handle, |window, cx| window.click(id, cx));
    }
    assert!(shows(cx, handle, item), "{page} shows {item} first");

    backend.pages.fail.store(true, Ordering::SeqCst);
    backend.views.nodes_denied.store(true, Ordering::SeqCst);
    backend.sessions.list_denied.store(true, Ordering::SeqCst);
    // Without contexts no later scope read replaces the Overview's rows.
    let overview = page == "nav:Workspace Overview";
    backend
        .kubeconfig
        .fail_contexts
        .store(overview, Ordering::SeqCst);
    backend.remote.signal(RemoteSessionState::SignInExpired);
    cx.run_until_parked();
    step(cx, handle, |window, cx| {
        window.click("remote-content-notice-button:Sign in", cx)
    });
    assert!(!shows(cx, handle, "remote-content-notice-message"));
    assert!(!shows(cx, handle, item), "{page} kept {item}");
}

#[gpui_kit::test]
fn the_next_person_does_not_see_earlier_cluster_rows(cx: &mut TestAppContext) {
    next_person_sees_nothing(
        cx,
        "nav:Cluster Overview",
        "resource:Node::dev-control-plane:mock-dev",
    );
}

#[gpui_kit::test]
fn the_next_person_does_not_see_earlier_helm_releases(cx: &mut TestAppContext) {
    next_person_sees_nothing(cx, "nav:Helm", "helm-release:payments:ledger");
}

#[gpui_kit::test]
fn the_next_person_does_not_see_earlier_incidents(cx: &mut TestAppContext) {
    next_person_sees_nothing(
        cx,
        "nav:Incidents",
        "incident:mock-dev::Deployment:payments:payments-api",
    );
}

#[gpui_kit::test]
fn the_next_person_does_not_see_earlier_findings(cx: &mut TestAppContext) {
    let mut row = resource("mock-dev");
    row.health_assessment.state = kubecove_lib::models::HealthAssessmentState::Degraded;
    let key = kubecove_gpui::workspaces::overview::identity(&row);
    next_person_sees_nothing(
        cx,
        "nav:Workspace Overview",
        &format!("overview-problem:{key}"),
    );
}

#[gpui_kit::test]
fn the_next_person_does_not_see_earlier_port_forwards(cx: &mut TestAppContext) {
    next_person_sees_nothing(cx, "nav:Port Forwards", "forward:visible");
}

/// Failure mode: the first status read of an open Settings page counts as a change of server.
#[gpui_kit::test]
fn opening_settings_does_not_read_everything_again(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    *backend.remote.state.lock().unwrap() = Some(RemoteSessionState::Connected);
    let handle = open(cx, backend.clone());
    let reads = || backend.default_retry.calls.load(Ordering::SeqCst);
    let before = reads();
    step(cx, handle, |window, cx| window.click("open-settings", cx));
    assert_eq!(reads(), before);
}

/// Failure mode: a failed connect selected another server, and Settings shows it as if it always was.
#[gpui_kit::test]
fn settings_drops_the_rows_of_an_earlier_server(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    *backend.remote.state.lock().unwrap() = Some(RemoteSessionState::Connected);
    let handle = open(cx, backend.clone());
    for id in ["open-settings", "settings-back"] {
        step(cx, handle, |window, cx| window.click(id, cx));
    }
    let reads = || backend.default_retry.calls.load(Ordering::SeqCst);
    let before = reads();
    backend.remote.moved.store(true, Ordering::SeqCst);
    step(cx, handle, |window, cx| window.click("open-settings", cx));
    assert!(reads() > before);
}

/// Failure mode: the previous person's start is refused after the next person signed in.
#[gpui_kit::test]
fn a_late_refusal_is_not_shown_to_the_next_person(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    *backend.remote.state.lock().unwrap() = Some(RemoteSessionState::Connected);
    let (send, receive) = tokio::sync::oneshot::channel();
    *backend.sessions.forward_pending.lock().unwrap() = Some(receive);
    backend
        .sessions
        .forward_refused
        .store(true, Ordering::SeqCst);
    let handle = session_controls::start_forward(cx, backend.clone());
    for id in ["open-settings", "settings-back", "nav:Port Forwards"] {
        step(cx, handle, |window, cx| window.click(id, cx));
    }
    backend.remote.signal(RemoteSessionState::SignInExpired);
    cx.run_until_parked();
    step(cx, handle, |window, cx| {
        window.click("remote-content-notice-button:Sign in", cx)
    });
    send.send(()).unwrap();
    cx.run_until_parked();
    assert!(!shows(cx, handle, "session-action-message"));
}
