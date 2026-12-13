//! Live-session cleanup after a source change or deletion of the open workspace.
//! Deletion leaves no allowed contexts. A source change keeps the current
//! workspace's contexts on the new source. Retention opts out of both.
use super::{
    Inspector,
    controls::{Variant, button},
};
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui;
use gpui_kit::{AnyElement, Context, Task, div, prelude::*, px};
use kubecove_lib::models::LiveSessionCleanupRequest;

/// A partial poll can expose usable listeners on a new source. Remember the
/// transition even if the next complete poll is back on the original source.
#[derive(Default)]
pub(super) struct SourceCleanup {
    observed: Option<String>,
    pending: bool,
}

impl SourceCleanup {
    pub(super) fn observe(&mut self, source: Option<&str>, partial: bool, keep: bool) -> bool {
        if keep {
            self.pending = false;
        }
        let Some(source) = source else { return false };
        if self.observed.as_deref() != Some(source) {
            self.pending |= !keep && self.observed.is_some();
            self.observed = Some(source.to_owned());
        }
        self.pending && !partial
    }

    pub(super) fn succeeded(&mut self) {
        self.pending = false;
    }
}

#[derive(Default)]
pub(super) struct SessionCleanup {
    /// The stop summary or failure from the last cleanup. Auto-clears on page navigation or dismiss.
    pub(super) notice: Option<String>,
    task: Option<Task<()>>,
}

fn plural(count: usize, one: &'static str, many: &'static str) -> &'static str {
    if count == 1 { one } else { many }
}

/// The web's notice text for a cleanup that stopped at least one session.
pub(super) fn stopped_notice(forwards: usize, exec: usize) -> Option<String> {
    (forwards + exec > 0).then(|| {
        format!(
            "Stopped {forwards} port {} and {exec} exec {} outside this workspace.",
            plural(forwards, "forward", "forwards"),
            plural(exec, "session", "sessions"),
        )
    })
}

impl Inspector {
    /// Stops live sessions after deletion of the open workspace.
    /// The read of the kubeconfig source runs first, so the stop uses the
    /// same source as the sessions it cleans.
    pub(super) fn stop_sessions_outside_workspace(&mut self, cx: &mut Context<Self>) {
        if self
            .persisted
            .preferences
            .keep_live_sessions_on_workspace_switch
        {
            return;
        }
        let backend = self.backend.clone();
        self.session_cleanup.task = Some(cx.spawn(async move |this, cx| {
            let outcome = async {
                let source = backend.kubeconfig_sources().await?.source_key;
                // A workspace opened during the source read owns the sessions,
                // including forwards it restores, so nothing stops then.
                if this
                    .update(cx, |this, _| this.workspace_open())
                    .unwrap_or(true)
                {
                    return Ok(None);
                }
                backend
                    .cleanup_sessions(LiveSessionCleanupRequest {
                        allowed_cluster_contexts: vec![],
                        kubeconfig_source_key: source,
                    })
                    .await
                    .map(Some)
            }
            .await;
            let notice = match outcome {
                Ok(result) => result.and_then(|r| {
                    stopped_notice(r.stopped_port_forwards, r.stopped_pod_exec_sessions)
                }),
                Err(error) => Some(format!("Live session cleanup failed: {}", error.message)),
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(notice) = notice {
                    this.session_cleanup.notice = Some(notice);
                }
                this.load_sessions(cx);
                cx.notify();
            });
        }));
    }

    /// The `Live sessions updated` alert above the workspace, with Dismiss.
    pub(super) fn session_cleanup_notice(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let notice = self.session_cleanup.notice.clone()?;
        Some(
            div()
                .id("live-session-notice")
                .test_support()
                .role(gpui_kit::Role::Alert)
                .aria_label(notice.clone())
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .px(px(16.))
                .py(px(8.))
                .border_b_1()
                .border_color(Tokens::border())
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(ui::medium(ui::xs("Live sessions updated")))
                        .child(ui::xs(notice)),
                )
                .child(
                    button(Variant::Ghost, 28., false)
                        .id("live-session-notice-dismiss")
                        .test_support()
                        .aria_label("Dismiss")
                        .child(ui::xs("Dismiss"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.session_cleanup.notice = None;
                            cx.notify();
                        })),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::SourceCleanup;

    #[test]
    fn partial_source_switch_needs_cleanup_even_after_returning() {
        let mut cleanup = SourceCleanup::default();
        assert!(!cleanup.observe(Some("A"), false, false));
        assert!(!cleanup.observe(Some("B"), true, false));
        assert!(!cleanup.observe(None, false, false));
        assert!(cleanup.observe(Some("A"), false, false));
        // A failed or cancelled cleanup must be retried.
        assert!(cleanup.observe(Some("A"), false, false));
        cleanup.succeeded();
        assert!(!cleanup.observe(Some("A"), false, false));
    }

    #[test]
    fn cleanup_requires_complete_inventory_and_respects_retention() {
        let mut cleanup = SourceCleanup::default();
        assert!(!cleanup.observe(Some("A"), true, false));
        assert!(!cleanup.observe(Some("B"), true, false));
        assert!(cleanup.observe(Some("B"), false, false));
        assert!(!cleanup.observe(Some("B"), false, true));
        assert!(!cleanup.observe(Some("C"), false, true));
        assert!(!cleanup.observe(Some("C"), false, false));
        assert!(cleanup.observe(Some("A"), false, false));
    }
}
