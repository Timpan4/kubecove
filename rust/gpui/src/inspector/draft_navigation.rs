//! A refused navigation belongs to the detail that raised the notice.
use super::{Detail, Inspector, exec::LeaveIntent};
use gpui_kit::{App, Context, Window};

impl Inspector {
    pub(super) const UNSAVED_DRAFT_NOTICE: &'static str = "This local draft has unsaved changes. Discard the local draft before changing target or closing.";
    pub(super) const APPLYING_DRAFT_NOTICE: &'static str =
        "An apply is in progress. Wait for it to finish before changing target or closing.";

    pub(super) fn dirty(&self, cx: &App) -> bool {
        matches!(&self.detail, Detail::Ready(detail) if detail.dirty(cx))
    }

    pub(super) fn can_leave(&mut self, cx: &mut Context<Self>) -> bool {
        // A later refusal, including a window close, supersedes the earlier one.
        self.supersede_navigation();
        let _ = self.take_draft_navigation();
        if self.dirty(cx) {
            self.notice = Some(Self::UNSAVED_DRAFT_NOTICE.into());
            cx.notify();
            false
        } else {
            true
        }
    }

    pub(super) fn take_draft_navigation(&mut self) -> Option<LeaveIntent> {
        match &mut self.detail {
            Detail::Ready(detail) => detail.pending_navigation.take(),
            _ => None,
        }
    }

    pub(super) fn guard_draft_leave(
        &mut self,
        intent: LeaveIntent,
        cx: &mut Context<Self>,
    ) -> Option<LeaveIntent> {
        if self.can_leave(cx) {
            return self.queue_during_stop(intent);
        }
        self.remember_navigation(intent, cx);
        None
    }

    pub(super) fn remember_navigation(&mut self, intent: LeaveIntent, cx: &App) {
        if self.can_discard_open_drafts(cx)
            && let Detail::Ready(detail) = &mut self.detail
        {
            detail.pending_navigation = Some(intent);
        }
    }

    /// Call only from a blocked navigation handler, never for a command or window close.
    pub(super) fn defer_navigation(
        &mut self,
        navigate: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.remember_navigation(LeaveIntent::Navigate(Box::new(navigate)), cx);
    }

    pub(super) fn navigate_or_defer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        navigate: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if let Some(intent) = self.guard_exec_leave(LeaveIntent::Navigate(Box::new(navigate)), cx) {
            self.leave_for(intent, window, cx);
        }
    }

    pub(super) fn can_discard_open_drafts(&self, cx: &App) -> bool {
        match &self.detail {
            Detail::Ready(detail) => {
                !detail.yaml.is_applying()
                    && !detail
                        .actions
                        .as_ref()
                        .is_some_and(|actions| actions.is_executing_edit())
                    && detail.dirty(cx)
            }
            _ => false,
        }
    }

    pub(super) fn discard_open_drafts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.notice.as_deref() != Some(Self::UNSAVED_DRAFT_NOTICE)
            || !self.can_discard_open_drafts(cx)
        {
            return;
        }
        let pending = self.take_draft_navigation();
        if matches!(&self.detail, Detail::Ready(detail) if detail.yaml.dirty(detail.editor.read(cx).value().as_ref()))
        {
            self.reset_yaml_apply(window, cx);
        }
        if self
            .actions_state()
            .is_some_and(|actions| actions.pending() > 0)
        {
            self.discard_action_drafts(window, cx);
        }
        self.notice = None;
        if let Some(intent) = pending
            && !self.dirty(cx)
        {
            self.resume_navigation(intent, window, cx);
        }
        cx.notify();
    }
}
