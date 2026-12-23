//! `podIdentity.ts`: whether the Pod a session started in still exists. A tab never
//! moves to another Pod, so Restart checks this first.
use super::super::Inspector;
use gpui_kit::{Context, Window};
use kubecove_lib::models::{AppError, AppErrorKind, ResourceDetailsFull, ResourceSummary};
use std::time::Duration;

/// `POD_CHECK_INTERVAL` in `SessionDock.svelte`. A controller often creates the
/// replacement after the old session closes.
const CHECK_INTERVAL: Duration = Duration::from_secs(10);

/// The exact Pod a session started in.
#[derive(Clone)]
pub(in crate::inspector) struct PodTarget {
    pub resource: ResourceSummary,
    pub uid: Option<String>,
}

impl PodTarget {
    pub(in crate::inspector) fn label(&self) -> String {
        Self::resource_label(&self.resource)
    }

    pub(in crate::inspector) fn resource_label(resource: &ResourceSummary) -> String {
        format!(
            "{} / {} / {}",
            resource.cluster,
            resource.namespace.as_deref().unwrap_or_default(),
            resource.name
        )
    }
}

/// Unknown is never shown as current.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::inspector) enum PodState {
    Current,
    Replaced,
    Gone,
    Unknown,
}

impl PodState {
    pub(in crate::inspector) fn from_read(
        started: Option<&str>,
        read: Result<ResourceDetailsFull, AppError>,
    ) -> Self {
        match read {
            Err(error) if error.kind == AppErrorKind::NotFound => Self::Gone,
            Err(_) => Self::Unknown,
            Ok(details) => match (started, details_uid(&details)) {
                (Some(started), Some(current)) if started == current => Self::Current,
                (Some(_), Some(_)) => Self::Replaced,
                _ => Self::Unknown,
            },
        }
    }

    /// `POD_STATE_LABELS`.
    pub(in crate::inspector) fn suffix(state: Option<Self>) -> &'static str {
        match state {
            Some(Self::Replaced) => " (Pod replaced)",
            Some(Self::Gone) => " (Pod gone)",
            _ => "",
        }
    }

    /// `POD_STATE_NOTES`.
    pub(in crate::inspector) fn note(self) -> Option<&'static str> {
        match self {
            Self::Current => None,
            Self::Replaced => Some(
                "Pod replaced. This session belonged to the earlier Pod. Open the new Pod to start another.",
            ),
            Self::Gone => Some("This Pod no longer exists."),
            Self::Unknown => Some("Could not check whether this Pod was replaced."),
        }
    }
}

pub(in crate::inspector) fn details_uid(details: &ResourceDetailsFull) -> Option<&str> {
    details
        .summary
        .uid
        .as_deref()
        .or_else(|| details.metadata["uid"].as_str())
}

impl Inspector {
    /// Reads the Pods of ended sessions: each once, then the visible one again on an interval.
    pub(in crate::inspector) fn sync_ended_exec(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let visible = self
            .exec
            .active
            .filter(|_| !self.dock.collapsed && self.dock.active_logs.is_none());
        let due: Vec<_> = self
            .exec
            .tabs
            .iter()
            .filter(|tab| !tab.blocks_leave() && tab.pod_check.is_none())
            .filter_map(|tab| match tab.pod_state {
                None => Some((tab.key, Duration::ZERO)),
                Some(PodState::Replaced) => None,
                Some(_) => (visible == Some(tab.key)).then_some((tab.key, CHECK_INTERVAL)),
            })
            .collect();
        for (key, delay) in due {
            self.check_exec_pod(key, delay, false, window, cx);
        }
    }

    /// Restart names the Pod, and only the Pod the session started in may receive it.
    pub(super) fn restart_exec(&mut self, key: usize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.exec.can_control_tab(key)
            || self
                .exec
                .tabs
                .iter()
                .any(|tab| tab.restarting || (tab.key == key && tab.blocks_leave()))
        {
            return;
        }
        self.check_exec_pod(key, Duration::ZERO, true, window, cx);
        cx.notify();
    }

    fn check_exec_pod(
        &mut self,
        key: usize,
        delay: Duration,
        restart: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let backend = self.backend.clone();
        let Some(tab) = self.exec.tabs.iter_mut().find(|tab| tab.key == key) else {
            return;
        };
        let target = tab.target.clone();
        let check = cx.spawn_in(window, async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            let read = backend.details(target.resource.clone()).await;
            let state = PodState::from_read(target.uid.as_deref(), read);
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(tab) = this.exec.tabs.iter_mut().find(|tab| tab.key == key) else {
                    return;
                };
                tab.pod_check = None;
                tab.restarting = false;
                if restart && state == PodState::Current {
                    this.reopen_exec(key, window, cx);
                } else {
                    tab.pod_state = Some(state);
                }
                cx.notify();
            });
        });
        tab.restarting = restart;
        tab.pod_check = Some(check.into());
    }
}
