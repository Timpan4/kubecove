//! Failure mode: the server ends a session first, so the client signs out of a session that is no
//! longer live and keeps the details that the previous person had open.
use super::argo::step;
use super::watch_burst::common::account::WorkspaceServer;
use super::*;
use gpui_kit::{AnyWindowHandle, test::TestQueryExt as _};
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
    /// What the server keeps for whoever is signed in.
    workspaces: WorkspaceServer,
    refuse_workspaces: AtomicBool,
    /// Saves, but the answer never arrives as one.
    lose_answers: AtomicBool,
    /// Requests wait without reaching the server.
    stall_workspaces: AtomicBool,
}

impl Default for RemoteControls {
    fn default() -> Self {
        Self {
            state: Mutex::default(),
            changes: watch::channel(0).0,
            moved: AtomicBool::default(),
            workspaces: Default::default(),
            refuse_workspaces: AtomicBool::default(),
            lose_answers: AtomicBool::default(),
            stall_workspaces: AtomicBool::default(),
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
    pub(super) fn workspace_answer<T: Send + 'static>(&self, value: impl FnOnce() -> T) -> Read<T> {
        if self.stall_workspaces.load(Ordering::SeqCst) {
            return Box::pin(std::future::pending());
        }
        if self.lose_answers.load(Ordering::SeqCst) {
            value();
            return Box::pin(async { Err(AppError::new("no answer", AppErrorKind::Network)) });
        }
        let answer = if self.refuse_workspaces.load(Ordering::SeqCst) {
            Err(AppError::new("the server is away", AppErrorKind::Network))
        } else {
            Ok(value())
        };
        Box::pin(async move { answer })
    }
    pub(super) fn workspaces(&self) -> &WorkspaceServer {
        &self.workspaces
    }
    /// Another person's sign-in, with one workspace of their own.
    fn keep(&self, name: &str) {
        *self.workspaces.0.lock().unwrap() = Some(vec![
            serde_json::from_value(json!({ "id": format!("id-{name}"), "document": {
                "id": format!("id-{name}"), "name": name,
                "scope": { "clusterContext": "mock-dev", "namespaces": [], "kinds": ["Pod"] },
                "updatedAt": "2026-12-20T08:00:00.000Z",
            }}))
            .unwrap(),
        ]);
    }
    fn kept(&self) -> Vec<String> {
        let kept = self.workspaces.list().workspaces;
        kept.iter()
            .map(|workspace| workspace.document["name"].as_str().unwrap().to_owned())
            .collect()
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
        // One document stands for this computer and the remote host, so it plays the host's.
        fn forget_remote_workspaces(&self) -> Result<(), AppError> {
            self.argo.document.lock().unwrap().forget_workspaces();
            Ok(())
        }
        fn my_workspaces(&self) -> Read<kubecove_lib::models::MyWorkspaces> {
            self.remote
                .workspace_answer(|| self.remote.workspaces().list())
        }
        fn save_my_workspace(
            &self,
            update: kubecove_lib::models::MyWorkspaceUpdate,
        ) -> Read<kubecove_lib::models::MyWorkspaceSaved> {
            self.remote
                .workspace_answer(|| self.remote.workspaces().save(update))
        }
        fn delete_my_workspace(&self, id: String) -> Read<()> {
            self.remote
                .workspace_answer(|| self.remote.workspaces().delete(&id))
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

/// Settings finds a server with a session, which may be another person's.
pub(super) fn another_person(cx: &mut TestAppContext, h: AnyWindowHandle, backend: &Controlled) {
    let visit = |cx: &mut TestAppContext| {
        for id in ["open-settings", "settings-back"] {
            step(cx, h, |window, cx| window.click(id, cx));
        }
    };
    visit(cx);
    *backend.remote.state.lock().unwrap() = Some(RemoteSessionState::Connected);
    visit(cx);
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

fn listed(cx: &mut TestAppContext, handle: AnyWindowHandle, name: &str) -> bool {
    let mut found = false;
    step(cx, handle, |window, _| {
        found = window.try_find_by_label(&format!("Open {name}")).is_some();
    });
    found
}

fn click_label(cx: &mut TestAppContext, handle: AnyWindowHandle, label: &str) {
    step(cx, handle, |window, cx| {
        let button = window.find_by_label(label);
        let id = button.path().last().expect("the button has an ID").clone();
        window.click(id, cx);
    });
}

fn open_listed(cx: &mut TestAppContext, handle: AnyWindowHandle, name: &str) {
    click_label(cx, handle, &format!("Open {name}"));
}

fn settle(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
    step(cx, handle, |_, _| {});
}

/// Shows the launcher with the workspaces of the person who is signed in.
fn signed_in(cx: &mut TestAppContext, backend: &Arc<Controlled>) -> AnyWindowHandle {
    *backend.remote.state.lock().unwrap() = Some(RemoteSessionState::Connected);
    let handle = open(cx, backend.clone());
    for id in ["open-settings", "settings-back"] {
        step(cx, handle, |window, cx| window.click(id, cx));
    }
    settle(cx, handle);
    handle
}

fn create(cx: &mut TestAppContext, handle: AnyWindowHandle, name: &str) {
    step(cx, handle, |window, cx| {
        window.click("workspace-name", cx);
        window.input(name, cx);
    });
    step(cx, handle, |window, cx| {
        window.click("workspace-create", cx)
    });
}

fn rename_first(cx: &mut TestAppContext, handle: AnyWindowHandle, from: &str, to: &str) {
    click_label(cx, handle, &format!("Edit {from}"));
    step(cx, handle, |window, cx| {
        window.click("workspace-name", cx);
        window.press("secondary-a", cx);
        window.input(to, cx);
    });
    step(cx, handle, |window, cx| {
        window.click("workspace-create", cx)
    });
}

#[gpui_kit::test]
fn a_persons_workspaces_never_reach_the_next_person(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    backend.remote.keep("Anna on call");
    let handle = signed_in(cx, &backend);
    assert!(listed(cx, handle, "Anna on call"));
    // The local workspace was in memory before the sign-in. It is nobody's on the server.
    assert_eq!(backend.remote.kept(), ["Anna on call"]);

    // Her last change is still unsaved when the sign-in ends.
    backend
        .remote
        .refuse_workspaces
        .store(true, Ordering::SeqCst);
    rename_first(cx, handle, "Anna on call", "Anna secret");
    settle(cx, handle);
    assert!(shows(cx, handle, "settings-button:Save again"));
    open_listed(cx, handle, "Anna secret");
    backend.remote.signal(RemoteSessionState::SignInExpired);
    cx.run_until_parked();
    backend
        .remote
        .refuse_workspaces
        .store(false, Ordering::SeqCst);
    backend.remote.keep("Bea at work");
    step(cx, handle, |window, cx| {
        window.click("remote-content-notice-button:Sign in", cx)
    });
    settle(cx, handle);
    settle(cx, handle);
    assert!(listed(cx, handle, "Bea at work"), "the launcher opens");
    assert!(!listed(cx, handle, "Anna secret") && !listed(cx, handle, "Anna on call"));
    assert_eq!(backend.remote.kept(), ["Bea at work"]);
}

#[gpui_kit::test]
fn a_failed_read_or_save_of_workspaces_can_be_tried_again(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    backend.remote.keep("Anna on call");
    backend
        .remote
        .refuse_workspaces
        .store(true, Ordering::SeqCst);
    let handle = signed_in(cx, &backend);
    step(cx, handle, |window, cx| {
        window.click("header-workspaces", cx)
    });
    assert!(!listed(cx, handle, "Anna on call"));
    backend
        .remote
        .refuse_workspaces
        .store(false, Ordering::SeqCst);
    step(cx, handle, |window, cx| {
        window.click("settings-button:Load again", cx)
    });
    settle(cx, handle);
    assert!(listed(cx, handle, "Anna on call"));

    backend
        .remote
        .refuse_workspaces
        .store(true, Ordering::SeqCst);
    rename_first(cx, handle, "Anna on call", "Anna renamed");
    settle(cx, handle);
    assert_eq!(backend.remote.kept(), ["Anna on call"]);
    backend
        .remote
        .refuse_workspaces
        .store(false, Ordering::SeqCst);
    step(cx, handle, |window, cx| {
        window.click("settings-button:Save again", cx)
    });
    settle(cx, handle);
    assert_eq!(backend.remote.kept(), ["Anna renamed"]);
    assert!(!shows(cx, handle, "settings-button:Save again"));
}

#[gpui_kit::test]
fn closing_the_window_saves_a_change_that_still_waits(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    backend.remote.keep("Anna on call");
    let handle = signed_in(cx, &backend);
    rename_first(cx, handle, "Anna on call", "Anna renamed");
    assert_eq!(backend.remote.kept(), ["Anna on call"]);
    assert!(!gpui_kit::VisualTestContext::from_window(handle, cx).simulate_close());
    cx.run_until_parked();
    assert_eq!(backend.remote.kept(), ["Anna renamed"]);
    assert!(cx.update_window(handle, |_, _, _| ()).is_err());
}

#[gpui_kit::test]
fn closing_after_a_failed_workspace_save_offers_a_retry(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    backend.remote.keep("Anna on call");
    let handle = signed_in(cx, &backend);
    rename_first(cx, handle, "Anna on call", "Anna renamed");
    backend
        .remote
        .refuse_workspaces
        .store(true, Ordering::SeqCst);
    assert!(!gpui_kit::VisualTestContext::from_window(handle, cx).simulate_close());
    cx.run_until_parked();
    cx.simulate_prompt_answer("Keep open");
    cx.run_until_parked();
    assert_eq!(backend.remote.kept(), ["Anna on call"]);
    backend
        .remote
        .refuse_workspaces
        .store(false, Ordering::SeqCst);
    step(cx, handle, |window, cx| {
        window.click("settings-button:Save again", cx)
    });
    settle(cx, handle);
    assert_eq!(backend.remote.kept(), ["Anna renamed"]);
}

#[gpui_kit::test]
fn a_stalled_workspace_save_allows_an_explicit_close(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    backend.remote.keep("Anna on call");
    let handle = signed_in(cx, &backend);
    rename_first(cx, handle, "Anna on call", "Anna renamed");
    backend
        .remote
        .stall_workspaces
        .store(true, Ordering::SeqCst);
    assert!(!gpui_kit::VisualTestContext::from_window(handle, cx).simulate_close());
    cx.run_until_parked();
    cx.background_executor
        .advance_clock(std::time::Duration::from_secs(6));
    cx.run_until_parked();
    cx.simulate_prompt_answer("Close anyway");
    cx.run_until_parked();
    assert!(cx.update_window(handle, |_, _, _| ()).is_err());
}

/// Failure mode: a change waits for the save delay, and signing out right away drops it.
#[gpui_kit::test]
fn signing_out_saves_a_change_that_still_waits(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    backend.remote.keep("Anna on call");
    let handle = signed_in(cx, &backend);
    rename_first(cx, handle, "Anna on call", "Anna renamed");
    assert_eq!(backend.remote.kept(), ["Anna on call"]);
    for id in [
        "launcher-settings",
        "settings-section:Remote server",
        "settings-button:Sign out",
    ] {
        step(cx, handle, |window, cx| window.click(id, cx));
    }
    cx.run_until_parked();
    assert_eq!(backend.remote.kept(), ["Anna renamed"]);
}

/// Failure mode: workspaces made after a failed read stay in memory for the next person.
#[gpui_kit::test]
fn a_failed_read_leaves_nothing_for_the_next_person(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    backend
        .remote
        .refuse_workspaces
        .store(true, Ordering::SeqCst);
    let handle = signed_in(cx, &backend);
    step(cx, handle, |window, cx| {
        window.click("header-workspaces", cx)
    });
    create(cx, handle, "Anna secret");
    backend.remote.signal(RemoteSessionState::SignInExpired);
    cx.run_until_parked();
    step(cx, handle, |window, cx| {
        window.click("remote-content-notice-button:Sign in", cx)
    });
    settle(cx, handle);
    assert!(shows(cx, handle, "settings-button:Load again"));
    assert!(!listed(cx, handle, "Anna secret"));
}

/// Failure mode: the sign-in ends while the list is still read, first or again after a failure.
#[gpui_kit::test]
fn an_unfinished_read_leaves_nothing_for_the_next_person(cx: &mut TestAppContext) {
    for retried in [false, true] {
        let backend = Arc::new(Controlled::default());
        let refuse = &backend.remote.refuse_workspaces;
        let stall = &backend.remote.stall_workspaces;
        refuse.store(true, Ordering::SeqCst);
        stall.store(!retried, Ordering::SeqCst);
        let handle = signed_in(cx, &backend);
        step(cx, handle, |window, cx| {
            window.click("header-workspaces", cx)
        });
        if retried {
            stall.store(true, Ordering::SeqCst);
            step(cx, handle, |window, cx| {
                window.click("settings-button:Load again", cx)
            });
        }
        create(cx, handle, "Anna secret");
        stall.store(false, Ordering::SeqCst);
        backend.remote.signal(RemoteSessionState::SignInExpired);
        cx.run_until_parked();
        step(cx, handle, |window, cx| {
            window.click("remote-content-notice-button:Sign in", cx)
        });
        settle(cx, handle);
        assert!(shows(cx, handle, "settings-button:Load again"));
        assert!(!listed(cx, handle, "Anna secret"), "retried: {retried}");
    }
}

/// Failure mode: a creation without an answer is sent again after the deletion that followed it.
#[gpui_kit::test]
fn signing_out_does_not_bring_back_a_deleted_workspace(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    backend.remote.keep("Anna on call");
    let handle = signed_in(cx, &backend);
    backend
        .remote
        .stall_workspaces
        .store(true, Ordering::SeqCst);
    create(cx, handle, "Mistake");
    settle(cx, handle);
    step(cx, handle, |window, cx| {
        window.click("header-workspaces", cx)
    });
    click_label(cx, handle, "Delete Mistake");
    step(cx, handle, |window, cx| {
        window.click("workspace-delete-confirm", cx)
    });
    settle(cx, handle);
    assert!(!listed(cx, handle, "Mistake"));
    backend
        .remote
        .stall_workspaces
        .store(false, Ordering::SeqCst);
    for id in [
        "launcher-settings",
        "settings-section:Remote server",
        "settings-button:Sign out",
    ] {
        step(cx, handle, |window, cx| window.click(id, cx));
    }
    cx.run_until_parked();
    assert_eq!(backend.remote.kept(), ["Anna on call"]);
}

/// Failure mode: a saved change whose answer was lost looks like another device's change.
#[gpui_kit::test]
fn a_change_saved_without_an_answer_does_not_conflict_with_the_next(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    backend.remote.keep("Anna on call");
    let handle = signed_in(cx, &backend);
    backend.remote.lose_answers.store(true, Ordering::SeqCst);
    rename_first(cx, handle, "Anna on call", "Second");
    settle(cx, handle);
    assert_eq!(backend.remote.kept(), ["Second"]);
    backend.remote.lose_answers.store(false, Ordering::SeqCst);
    rename_first(cx, handle, "Second", "Third");
    step(cx, handle, |window, cx| {
        window.click("settings-button:Save again", cx)
    });
    settle(cx, handle);
    assert_eq!(backend.remote.kept(), ["Third"]);
    assert!(listed(cx, handle, "Third"));
}

/// Failure mode: workspaces are numbered from one again for the next person, who then gets the
/// page and filters that the previous person had open.
#[gpui_kit::test]
fn the_next_person_does_not_get_earlier_pages(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    backend.remote.keep("Anna on call");
    let handle = signed_in(cx, &backend);
    // Anna's workspace follows the local one, so numbers repeat from the second person on.
    for (person, next) in [
        ("Anna on call", "Bea at work"),
        ("Bea at work", "Cleo at home"),
    ] {
        open_listed(cx, handle, person);
        assert!(shows(cx, handle, "overview-description:Resource Health"));
        for id in [
            "nav:Port Forwards",
            "header-workspaces",
            "launcher-settings",
        ] {
            step(cx, handle, |window, cx| window.click(id, cx));
        }
        backend.remote.signal(RemoteSessionState::SignInExpired);
        cx.run_until_parked();
        backend.remote.keep(next);
        for id in ["settings-section:Remote server", "settings-button:Sign in"] {
            step(cx, handle, |window, cx| window.click(id, cx));
        }
        settle(cx, handle);
        step(cx, handle, |window, cx| window.click("settings-back", cx));
    }
    open_listed(cx, handle, "Cleo at home");
    assert!(shows(cx, handle, "overview-description:Resource Health"));
}
