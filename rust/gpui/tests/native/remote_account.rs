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
}

impl Default for RemoteControls {
    fn default() -> Self {
        Self {
            state: Mutex::default(),
            changes: watch::channel(0).0,
        }
    }
}

impl RemoteControls {
    fn summary(&self) -> Option<RemoteConnectionSummary> {
        let session_state = (*self.state.lock().unwrap())?;
        Some(RemoteConnectionSummary {
            server_url: "https://kubecove.example.com".into(),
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
        fn remote_session_changes(&self) -> tokio::sync::watch::Receiver<u64> {
            self.remote.changes()
        }
    };
}
pub(super) use controlled;

fn detail_is_open(cx: &mut TestAppContext, handle: AnyWindowHandle) -> bool {
    let mut open = false;
    step(cx, handle, |window, _| {
        open = window.try_find("close-detail").is_some();
    });
    open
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
