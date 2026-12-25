//! Port Forwards page, mirroring `LiveSessionsSurface.svelte` and
//! `LiveSessionsView.svelte`. Row actions use typed ADR 0003 session commands.

use super::{
    Inspector,
    friendly_error::Operation,
    port_forward_rows::{card, card_title, stat, table},
    request::Query,
    session_cleanup::SourceCleanup,
    surface,
};
use crate::backend::LiveSessions;
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui;
use gpui_kit::base::A11yDisabledExt;
use gpui_kit::{AnyElement, Context, Task, div, prelude::*, px};

/// Shown beside a disabled "Start saved". Keep it equal to the web hint in
/// `LiveSessionsView.svelte`.
const SAVED_START_HINT: &str = "Save a Service forward to enable Start saved.";

pub(super) struct SessionsState {
    pub(super) form: Option<super::saved_forward_form::PresetForm>,
    pub(super) load: Query<LiveSessions>,
    pub(super) action: SessionAction,
    /// Counts changes of person or server. An action that started before one reports nothing.
    pub(super) epoch: u64,
    /// Context changes trigger a fresh read. Navigation owns the reviewed stops.
    pub(super) scope_contexts: Option<Vec<String>>,
    /// `ActiveLiveSessionsButton`'s popover, open from the header count.
    pub(super) popover: bool,
    source_cleanup: SourceCleanup,
    poll: Option<Task<()>>,
    pub(super) rows: super::windowed::Windowed,
}

impl SessionsState {
    /// Drops what an earlier person or server listed, also a read in flight. The poll keeps
    /// running and reads the list again.
    pub(super) fn forget(&mut self) {
        self.form = None;
        self.load = Query::default();
        self.action = SessionAction::Idle;
        self.epoch += 1;
        self.scope_contexts = None;
        self.popover = false;
    }

    pub(super) fn forward_inventory(&self) -> Option<&LiveSessions> {
        self.load
            .data()
            .filter(|s| s.forward_error.is_none() && self.load.refresh_error().is_none())
    }

    pub(super) fn new() -> Self {
        Self {
            form: None,
            load: Query::default(),
            action: SessionAction::Idle,
            epoch: 0,
            scope_contexts: None,
            popover: false,
            source_cleanup: SourceCleanup::default(),
            poll: None,
            rows: Default::default(),
        }
    }
}

/// The latest start, stop or save of a session. One runs at a time, as the
/// web disables its controls while a start is pending.
pub(super) enum SessionAction {
    Idle,
    Running,
    Done(ActionFeedback),
}

/// What a finished action reports. `PortForwardTab.svelte` shows a saved
/// preset as a neutral `Alert` and failures as `FriendlyError`s.
pub(super) enum ActionFeedback {
    Info(String),
    Failed(String),
}

impl SessionAction {
    pub(super) fn running(&self) -> bool {
        matches!(self, SessionAction::Running)
    }

    pub(super) fn failure(&self) -> Option<&str> {
        match self {
            SessionAction::Done(ActionFeedback::Failed(message)) => Some(message),
            _ => None,
        }
    }

    pub(super) fn info(&self) -> Option<&str> {
        match self {
            SessionAction::Done(ActionFeedback::Info(message)) => Some(message),
            _ => None,
        }
    }

    /// `Idle` without errors, else the errors joined one per line.
    pub(super) fn finished(errors: Vec<String>) -> Self {
        if errors.is_empty() {
            SessionAction::Idle
        } else {
            SessionAction::Done(ActionFeedback::Failed(errors.join("\n")))
        }
    }
}

impl Inspector {
    /// Retention includes other contexts, always within the active source.
    pub(super) fn live_session_count(&self) -> Option<usize> {
        let sessions = self.sessions.load.data()?;
        let retain = self
            .persisted
            .preferences
            .keep_live_sessions_on_workspace_switch;
        let saved = self.scope_workspace();
        Some(sessions.count_for_source(|cluster| {
            retain
                || saved.map_or_else(
                    || cluster == self.scope.context,
                    |workspace| workspace.context_names().any(|name| name == cluster),
                )
        }))
    }

    pub(super) fn ensure_sessions(&mut self, cx: &mut Context<Self>) {
        let contexts = self.workspace_contexts();
        if self
            .sessions
            .scope_contexts
            .as_deref()
            .is_none_or(|old| !super::resource_observation::same_contexts(old, &contexts))
            || !self.sessions.load.fetching()
        {
            self.load_sessions(cx);
        }
    }

    fn observe_session_source(&mut self, sessions: &LiveSessions) -> bool {
        self.sessions.source_cleanup.observe(
            sessions.source_key.as_deref(),
            sessions.partial(),
            self.persisted
                .preferences
                .keep_live_sessions_on_workspace_switch,
        )
    }

    pub(super) fn load_sessions(&mut self, cx: &mut Context<Self>) {
        if self.sessions.poll.is_none() {
            // `portForwardLifecycle.ts` and `podExecLifecycle.ts` query default.
            self.sessions.poll = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(3_000))
                        .await;
                    if this
                        .update(cx, |this, cx| this.ensure_sessions(cx))
                        .is_err()
                    {
                        break;
                    }
                }
            }));
        }
        // A failed read stays visible until the next read resolves, as the web's
        // query keeps its error during a refetch. The 3 s poll must not show Loading.
        let contexts = self.workspace_contexts();
        let state = &mut self.sessions;
        state.scope_contexts = Some(contexts.clone());
        let backend = self.backend.clone();
        let executor = cx.background_executor().clone();
        let source = backend.clone();
        let read_sessions = move || {
            let source = source.clone();
            crate::read_retry::read_with_partial(
                executor.clone(),
                move || source.live_sessions(crate::backend::SessionRead::Display),
                |sessions| {
                    sessions.forward_error.as_ref().map(|(kind, message)| {
                        kubecove_lib::models::AppError::new(message.clone(), *kind)
                    })
                },
            )
        };
        state.load.start(cx.spawn(async move |this, cx| {
            let result: Result<LiveSessions, kubecove_lib::models::AppError> = async {
                let sessions = read_sessions().await?;
                let due = this
                    .update(cx, |this, _| this.observe_session_source(&sessions))
                    .unwrap_or(false);
                if due && let Some(source) = sessions.source_key.as_ref() {
                    backend
                        .cleanup_sessions(kubecove_lib::models::LiveSessionCleanupRequest {
                            allowed_cluster_contexts: contexts,
                            kubeconfig_source_key: source.clone(),
                        })
                        .await?;
                    let _ = this.update(cx, |this, _| this.sessions.source_cleanup.succeeded());
                    // A follow-up read can itself report another source change.
                    let refreshed = read_sessions().await?;
                    let _ = this.update(cx, |this, _| this.observe_session_source(&refreshed));
                    return Ok(refreshed);
                }
                Ok(sessions)
            }
            .await;
            let _ = this.update(cx, |this, cx| {
                // The 3 s poll usually reads the same list. Redrawing the window for it
                // costs a full Inspector render, which at 10k rows dominates idle CPU.
                let load = &this.sessions.load;
                let unchanged = match &result {
                    Ok(new) => load.data() == Some(new) && load.refresh_error().is_none(),
                    Err(new) => load
                        .refresh_error()
                        .or(load.failure())
                        .is_some_and(|old| old.kind == new.kind && old.message == new.message),
                };
                this.sessions.load.settle(result);
                if !unchanged {
                    cx.notify();
                }
            });
        }));
    }

    fn review_forward_rows(&self) -> gpui_kit::Div {
        let presets = self.review_presets();
        let title = "Saved port forwards (read-only)";
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .when(!presets.is_empty(), |body| {
                body.child(
                    ui::semibold(ui::sm(title))
                        .id("review-presets-title")
                        .test_support()
                        .aria_label(title),
                )
            })
            .children(presets.iter().enumerate().map(|(index, preset)| {
                let request = &preset.request;
                let label = format!(
                    "{}/{} · Service/{}:{} · Local {}",
                    request.cluster_context,
                    request.namespace,
                    request.target_name.as_deref().unwrap_or_default(),
                    request.remote_port,
                    request
                        .local_port
                        .map_or_else(|| "Auto".into(), |port| port.to_string()),
                );
                ui::sm(label.clone())
                    .id(("review-preset", index))
                    .test_support()
                    .aria_label(label)
            }))
    }

    pub(super) fn port_forwards_page(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let pending = surface::pending_slot(
            self.loading
                .phase("surface-sessions", self.sessions.load.pending()),
        );
        let reveal = self.loading.reveal("surface-sessions");
        let body: AnyElement = match (self.sessions.load.settled(), pending) {
            (_, Some(slot)) => slot,
            (None, None) => div().into_any_element(),
            (Some(Err(error)), None) => div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(self.page_read_failure(
                    "Live sessions unavailable",
                    error,
                    Operation::Surface,
                    cx,
                ))
                .child(self.review_forward_rows())
                .into_any_element(),
            (Some(Ok(sessions)), None) => {
                let contexts = self.workspace_contexts();
                let (forwards, exec) = sessions.for_contexts(&contexts);
                let counts = (forwards.len(), exec.len());
                let can_manage_presets = self.sessions.forward_inventory().is_some();
                // Same preset list that `start_workspace_forwards` reads.
                let has_saved_presets = self
                    .persisted
                    .saved_forward_presets
                    .get(&self.preset_key())
                    .is_some_and(|presets| !presets.is_empty());
                let forward_rows = self.forward_rows(sessions, cx);
                let exec_rows = self.exec_rows(sessions, cx);
                div()
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .when_some(reveal, |body, opacity| body.opacity(opacity))
                    // `SurfaceFrame` shows a failed refetch above the data it keeps.
                    .when_some(self.sessions.load.refresh_error().cloned(), |body, error| {
                        body.child(self.page_read_failure(
                            "Live sessions unavailable",
                            &error,
                            Operation::Surface,
                            cx,
                        ))
                    })
                    .when_some(self.sessions.action.failure().map(str::to_owned), |body, error| body.child(
                        div().id("session-action-message").test_support().aria_label(error.clone())
                            .child(ui::xs(error).text_color(Tokens::destructive()))
                    ))
                    .when(can_manage_presets, |body| body.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap(px(8.))
                            .px(px(12.))
                            .py(px(8.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(Tokens::border())
                            .bg(Tokens::background().opacity(0.5))
                            .child(
                                div().flex().items_center().gap(px(8.)).id("auto-start-forwards").test_support()
                                    .aria_label("Auto-start saved port forwards").on_click(cx.listener(|this, _, _, cx| {
                                        this.persisted.preferences.auto_start_saved_port_forwards = !this.persisted.preferences.auto_start_saved_port_forwards;
                                        this.save_preferences(cx);
                                        cx.notify();
                                    }))
                                    .child(
                                        div()
                                            .size(px(16.))
                                            .rounded(px(4.))
                                            .border_1()
                                            .border_color(Tokens::input())
                                            .bg(Tokens::input().opacity(0.3))
                                            .when(self.persisted.preferences.auto_start_saved_port_forwards, |box_| box_.bg(Tokens::primary()).child(ui::icon("check", 14., Tokens::primary_foreground()))),
                                    )
                                    .child(ui::muted(ui::xs("Auto-start saved"))),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .justify_end()
                                    .gap(px(8.))
                                    .when(!has_saved_presets, |row| row.child(
                                        div()
                                            .id("saved-start-hint")
                                            .test_support()
                                            .aria_label(SAVED_START_HINT)
                                            .child(ui::muted(ui::xs(SAVED_START_HINT))),
                                    ))
                                    .child({
                                        let start_saved = surface::small_button(
                                            Some("play"),
                                            "Start saved",
                                        ).id("restore-forwards").test_support().role(gpui_kit::Role::Button).aria_label("Start saved");
                                        if has_saved_presets {
                                            start_saved.on_click(cx.listener(|this, _, window, cx| this.restore_forwards(window, cx)))
                                        } else {
                                            surface::disabled(start_saved).aria_description(SAVED_START_HINT)
                                        }.a11y_disabled(!has_saved_presets)
                                    }),
                            ),
                    ))
                    .when_some(sessions.forward_error.as_ref(), |body, (kind, message)| {
                        body.child(self.page_read_failure(
                            if sessions.exec_error.is_some() { "Live sessions unavailable" } else { "Port forwards unavailable" },
                            &kubecove_lib::models::AppError::new(message.clone(), *kind),
                            Operation::Surface,
                            cx,
                        ))
                    })
                    .when_some(sessions.exec_error.as_ref().filter(|_| sessions.forward_error.is_none()), |body, (kind, message)| {
                        body.child(self.page_read_failure(
                            "Exec sessions unavailable",
                            &kubecove_lib::models::AppError::new(message.clone(), *kind),
                            Operation::Surface,
                            cx,
                        ))
                    })
                    .child(ui::semibold(ui::sm(if sessions.partial() {
                        "Current workspace".to_owned()
                    } else {
                        format!("Current workspace ({})", counts.0 + counts.1)
                    })))
                    .child(
                        // `StatGrid`: `xl:grid-cols-5`, two cards filled.
                        div()
                            .flex()
                            .gap(px(12.))
                            .when(sessions.forward_error.is_none(), |grid| grid.child(stat("Port forwards", counts.0)))
                            .when(sessions.exec_error.is_none(), |grid| grid.child(stat("Exec sessions", counts.1)))
                            .child(div().flex_1())
                            .child(div().flex_1())
                            .child(div().flex_1()),
                    )
                    .children(self.retained_sessions(sessions, &contexts))
                    .when(sessions.forward_error.is_none(), |body| body.child(
                        card()
                            .child(
                                card_title(
                                    "Port forwards",
                                    "Active local tunnels with guarded stop controls.",
                                )
                                .px(px(12.)),
                            )
                            .child(table(
                                &["Target", "Namespace", "Local", "Resolved", "Status", "Actions"],
                                forward_rows,
                                "No active port forwards",
                            )),
                    ))
                    .when(can_manage_presets, |body| body.child(
                        card()
                            .child(
                                div()
                                    .flex()
                                    .items_start()
                                    .justify_between()
                                    .gap(px(12.))
                                    .px(px(12.))
                                    // The web wraps these in a plain `div`, so the
                                    // header's `gap-1` does not apply between them.
                                    .child(
                                        card_title(
                                            "Saved Service forwards",
                                            "Launch saved selector-backed Service forwards for this workspace.",
                                        )
                                        .gap(px(0.)),
                                    )
                                    .child(surface::small_button(
                                        Some("plus"),
                                        "Save forward",
                                    ).id("save-forward").test_support().aria_label("Save forward").on_click(cx.listener(|this, _, window, cx| this.open_preset_form(None, window, cx)))),
                            )
                            .children(self.preset_form(cx))
                            .child(table(
                                &[
                                    "Preset",
                                    "Cluster",
                                    "Namespace",
                                    "Service",
                                    "Local",
                                    "Status",
                                    "Actions",
                                ],
                                self.preset_table_rows(cx),
                                "No saved Service forwards",
                            )),
                    ))
                    .when(!can_manage_presets, |body| body.child(self.review_forward_rows()))
                    .when(sessions.exec_error.is_none(), |body| body.child(
                        card()
                            .child(
                                card_title(
                                    "Pod exec sessions",
                                    "Active interactive Pod sessions with guarded stop controls.",
                                )
                                .px(px(12.)),
                            )
                            .child(table(
                                &["Pod", "Namespace", "Command", "Status", "Started", "Actions"],
                                exec_rows,
                                "No active exec sessions",
                            )),
                    ))
                    .into_any_element()
            }
        };
        surface::frame("link-2", "Live Sessions", false, body)
    }
}
