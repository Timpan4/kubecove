//! Where keyboard focus goes when a popover, dialog or the launcher opens and
//! closes, as Bits UI does it for the web: into the surface, around inside it,
//! and back to the control that opened it.
use super::{Detail, Inspector};
use gpui_kit::{
    App, Context, FocusHandle, Focusable as _, IntoElement, Window,
    base::{FocusTrapElement as _, active_focus_trap},
    div,
};

/// Keeps Tab inside the surface whose dispatch node carries `within`.
///
/// The kit registers a trap when its container lays out. The surface is an
/// element of any type, so an empty container that is never drawn registers it.
pub(super) fn trap(within: &FocusHandle, window: &mut Window, cx: &mut App) {
    let _ = div()
        .focus_trap("focus-trap", within)
        .into_any_element()
        .request_layout(window, cx);
}

/// Moves focus into a surface that has just opened, unless it already has it.
/// After a key press focus goes to the first control. After a click it goes to
/// the surface itself, so the next Tab reaches the first control.
pub(super) fn enter(within: FocusHandle, window: &mut Window, cx: &mut App) {
    window.defer(cx, move |window, cx| {
        if within.contains_focused(window, cx) || !within.is_rendered(window) {
            return;
        }
        within.focus(window, cx);
        if !window.last_input_was_keyboard() {
            return;
        }
        let mut visited = Vec::new();
        loop {
            window.focus_next(cx);
            let focused = window.focused(cx);
            if focused.as_ref() != Some(&within) && within.contains_focused(window, cx) {
                return;
            }
            if focused.is_none() || visited.contains(&focused) {
                within.focus(window, cx);
                return;
            }
            visited.push(focused);
        }
    });
}

impl Inspector {
    /// Remembers the focused control while no popover or dialog holds focus. One
    /// that was not drawn yet is in a surface that opens in this frame. An update
    /// offer lets Tab pass through it, so its own controls do not count.
    pub(super) fn track_outside_focus(&mut self, window: &Window, cx: &Context<Self>) {
        if let Some(focused) = window.focused(cx)
            && focused.is_rendered(window)
            && active_focus_trap(window, cx).is_none()
            && !self.update_panel.focus.contains_focused(window, cx)
        {
            self.outside_focus = Some(focused);
        }
        self.track_gitops_opener();
    }

    /// The focused control left the window: its surface closed, or its own
    /// action removed it. Without focus the window's shortcuts reach nothing.
    pub(super) fn recover_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = if self.launcher.open {
            self.launcher.focus.clone()
        } else if self.palette.open {
            self.palette.query.focus_handle(cx)
        } else if let Some(plan) = self.plan_focus(cx) {
            plan
        } else if let Some(focus) = self.helm_dialog_focus(cx) {
            focus
        } else {
            let returned = self.gitops_page.return_focus.take();
            [returned, self.outside_focus.clone()]
                .into_iter()
                .flatten()
                .find(|focus| focus.is_rendered(window))
                .unwrap_or_else(|| self.focus.clone())
        };
        target.focus(window, cx);
    }

    /// Closes the open popovers on Escape. Returns whether one was open.
    pub(super) fn close_popovers(&mut self) -> bool {
        let mut open = vec![
            &mut self.filters.namespace_open,
            &mut self.filters.context_open,
            &mut self.filters.owner_open,
            &mut self.live.picker_open,
            &mut self.live_menu_open,
            &mut self.usage.open,
            &mut self.exec.menu,
            &mut self.launcher.context_menu,
        ];
        let own = match &mut self.detail {
            Detail::Ready(detail) => detail.logs.as_mut(),
            _ => None,
        };
        for logs in own
            .into_iter()
            .chain(self.dock.logs.iter_mut().map(|tab| &mut tab.logs))
        {
            open.push(&mut logs.tail_menu_open);
            open.push(&mut logs.sources.menu_open);
        }
        // Every flag must be cleared, so this cannot stop at the first open menu.
        let mut closed = false;
        for open in open {
            closed |= std::mem::take(open);
        }
        closed
    }
}
