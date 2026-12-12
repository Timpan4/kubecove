//! Check the host registry before switching scope. The header's filtered,
//! periodically refreshed list can omit a newly started or retained session.
use super::super::Inspector;
use super::leave::{LeaveDialog, LeaveIntent};
use crate::backend::{Backend, LiveSessions};
use gpui_kit::{Context, Window};
use kubecove_lib::models::PortForwardSessionStatus;
use std::collections::HashSet;

#[derive(Clone, PartialEq)]
pub(super) struct LeaveScope {
    workspace: u64,
    origin: Vec<String>,
    destination: Vec<String>,
    source_generation: u64,
    keep: bool,
}

pub(super) enum Cleanup {
    Complete(Option<String>),
    Cancelled,
}

pub(super) struct WorkspaceReview {
    scope: LeaveScope,
    source: Option<String>,
    forwards: HashSet<String>,
    execs: HashSet<String>,
    tabs: HashSet<usize>,
}

impl WorkspaceReview {
    pub(super) fn covers_open_tabs(&self, inspector: &Inspector) -> bool {
        inspector
            .exec
            .tabs
            .iter()
            .all(|tab| !tab.blocks_leave() || self.tabs.contains(&tab.key))
    }

    pub(super) fn description(&self) -> &'static str {
        if self.scope.keep {
            "Leaving this view stops the open exec sessions."
        } else {
            "Leaving this view stops live sessions outside the new scope and closes open terminals."
        }
    }

    pub(super) fn title(&self) -> String {
        let forwards = self.forwards.len();
        let execs = self.execs.len() + self.tabs.len();
        let mut items = Vec::new();
        if forwards > 0 {
            items.push(format!(
                "{forwards} port forward{}",
                if forwards == 1 { "" } else { "s" }
            ));
        }
        if execs > 0 {
            items.push(format!(
                "{execs} exec session{}",
                if execs == 1 { "" } else { "s" }
            ));
        }
        format!("Stop {}?", items.join(" and "))
    }

    fn covers(&self, latest: &Self) -> bool {
        self.scope == latest.scope
            && self.source == latest.source
            && latest.forwards.is_subset(&self.forwards)
            && latest.execs.is_subset(&self.execs)
            && latest.tabs.is_subset(&self.tabs)
    }

    fn registry(scope: LeaveScope, sessions: LiveSessions) -> Self {
        let outside = |context: &str, source: Option<&str>| {
            !scope.destination.iter().any(|c| c == context)
                || source.is_none()
                || source != sessions.source_key.as_deref()
        };
        let forwards = sessions
            .port_forwards
            .into_iter()
            .filter(|s| {
                s.status != PortForwardSessionStatus::Stopped
                    && outside(&s.cluster_context, s.kubeconfig_source_key.as_deref())
            })
            .map(|s| s.id)
            .collect();
        let execs: HashSet<_> = sessions
            .exec_sessions
            .into_iter()
            .filter(|s| {
                !s.status.is_terminal()
                    && outside(&s.cluster_context, s.kubeconfig_source_key.as_deref())
            })
            .map(|s| s.id)
            .collect();
        Self {
            scope,
            source: sessions.source_key,
            forwards,
            execs,
            tabs: HashSet::new(),
        }
    }

    async fn recheck(&self, backend: &dyn Backend) -> Result<Self, String> {
        let sessions = backend
            .live_sessions(crate::backend::SessionRead::Complete)
            .await
            .map_err(|e| e.message)?;
        let latest = Self::registry(self.scope.clone(), sessions);
        if !self.covers(&latest) {
            return Err("Live sessions changed. Please try switching again.".into());
        }
        Ok(latest)
    }

    // Only the IDs in the review may be stopped, even if a different listener
    // starts during terminal shutdown or while a stop request is in flight.
    pub(super) async fn finish(
        &self,
        backend: &dyn Backend,
        mut current: impl FnMut() -> bool,
    ) -> Result<Cleanup, String> {
        if !current() {
            return Ok(Cleanup::Cancelled);
        }
        if self.scope.keep {
            return Ok(Cleanup::Complete(None));
        }
        let latest = self.recheck(backend).await;
        if !current() {
            return Ok(Cleanup::Cancelled);
        }
        let latest = latest?;
        let mut forwards = 0;
        let mut execs = 0;
        for id in latest.forwards {
            if !current() {
                return Ok(Cleanup::Cancelled);
            }
            forwards += usize::from(backend.stop_forward(id).await.map_err(|e| e.message)?);
        }
        for id in latest.execs {
            if !current() {
                return Ok(Cleanup::Cancelled);
            }
            execs += usize::from(backend.stop_exec(id).await.map_err(|e| e.message)?);
        }
        // A dispatched stop error above still blocks every waiter. A read
        // belongs only to the scope that requested it.
        if !current() {
            return Ok(Cleanup::Cancelled);
        }
        let remaining = self.recheck(backend).await;
        if !current() {
            return Ok(Cleanup::Cancelled);
        }
        let remaining = remaining?;
        if !remaining.forwards.is_empty() || !remaining.execs.is_empty() {
            return Err("Live sessions changed. Please try switching again.".into());
        }
        Ok(Cleanup::Complete(
            super::super::session_cleanup::stopped_notice(forwards, execs),
        ))
    }
}

impl Inspector {
    pub(super) fn workspace_leave_scope(&self, intent: &LeaveIntent) -> Option<LeaveScope> {
        let workspace = self.launcher.active?;
        let saved = |id| self.launcher.saved.iter().find(|saved| saved.id == id);
        let contexts =
            |id| saved(id).map(|w| w.contexts().into_iter().map(str::to_owned).collect());
        let destination = match intent {
            LeaveIntent::Launcher => Vec::new(),
            LeaveIntent::Workspace(id) => contexts(*id)?,
            LeaveIntent::Context(context) if saved(workspace)?.context == *context => {
                contexts(workspace)?
            }
            LeaveIntent::Context(context) => vec![context.clone()],
            _ => return None,
        };
        Some(LeaveScope {
            workspace,
            origin: self.workspace_contexts(),
            destination,
            source_generation: self.launcher.kubeconfig.generation(),
            keep: self
                .persisted
                .preferences
                .keep_live_sessions_on_workspace_switch,
        })
    }

    fn workspace_review(&self, scope: LeaveScope, sessions: LiveSessions) -> WorkspaceReview {
        let mut review = WorkspaceReview::registry(scope, sessions);
        for tab in self.exec.tabs.iter().filter(|tab| tab.blocks_leave()) {
            review.tabs.insert(tab.key);
            if let Some(id) = tab.session_id() {
                review.execs.remove(id);
            }
        }
        review
    }

    pub(in crate::inspector) fn request_workspace_leave(
        &mut self,
        intent: LeaveIntent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(intent) = self.guard_draft_leave(intent, cx) else {
            return;
        };
        self.check_workspace_sessions(intent, None, window, cx);
    }

    pub(super) fn check_workspace_sessions(
        &mut self,
        intent: LeaveIntent,
        approved: Option<Box<WorkspaceReview>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(scope) = self.workspace_leave_scope(&intent) else {
            return;
        };
        // Retention still needs the tab check, but no host inventory.
        let read = (!scope.keep).then(|| {
            self.backend
                .live_sessions(crate::backend::SessionRead::Complete)
        });
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = match read {
                Some(read) => read.await,
                None => Ok(LiveSessions {
                    port_forwards: Vec::new(),
                    exec_sessions: Vec::new(),
                    exec_error: None,
                    source_key: None,
                    show_source_labels: false,
                }),
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.exec.leave = LeaveDialog::Closed;
                cx.notify();
                if this.workspace_leave_scope(&intent).as_ref() != Some(&scope) {
                    return;
                }
                let Some(intent) = this.guard_draft_leave(intent, cx) else {
                    return;
                };
                let sessions = match result {
                    Ok(sessions) => sessions,
                    Err(error) => {
                        this.session_cleanup.notice =
                            Some(format!("Cannot check live sessions. {}", error.message));
                        return;
                    }
                };
                let review = this.workspace_review(scope, sessions);
                if let Some(approved) = approved {
                    if approved.covers(&review) {
                        this.stop_tabs_and_leave(intent, Some(approved), window, cx);
                    } else {
                        this.session_cleanup.notice = Some(
                            "Cannot switch workspace. Live sessions changed. Please try switching again.".into()
                        );
                    }
                } else if review.forwards.is_empty()
                    && review.execs.is_empty()
                    && review.tabs.is_empty()
                {
                    this.leave_for(intent, window, cx);
                } else {
                    this.exec.leave = LeaveDialog::Confirming(intent, Some(Box::new(review)));
                }
            });
        });
        self.exec.leave = LeaveDialog::Checking { _read: task.into() };
        cx.notify();
    }
}
