//! Saved workspace form edits keep their stable identity and retained metadata.
use super::Inspector;
use super::controls::{Variant, button};
use crate::targets::TestSupportExt;
use crate::ui;
use crate::workspaces::{self, Draft, SavedWorkspace};
use gpui_kit::{
    AnyElement, Context, Focusable, Window, base::FocusTrapElement, div, prelude::*, px,
};
use std::borrow::Cow;

impl Inspector {
    pub(super) fn edit_workspace(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(saved) = self
            .launcher
            .saved
            .iter()
            .find(|saved| saved.id == id)
            .cloned()
        else {
            return;
        };
        let state = &mut self.launcher;
        state.editing = Some(id);
        state.context = saved.context.clone();
        state.group = saved
            .contexts()
            .into_iter()
            .filter(|context| *context != saved.context)
            .map(str::to_owned)
            .collect();
        state.namespaces = saved.namespaces.clone();
        let name = saved.name.clone();
        state
            .name
            .update(cx, |input, cx| input.set_value(name, window, cx));
        self.discover_namespaces(window, cx);
    }

    pub(super) fn cancel_workspace_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.launcher.editing = None;
        self.launcher.context.clear();
        self.launcher.group.clear();
        self.launcher.namespaces.clear();
        self.launcher
            .name
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.discover_namespaces(window, cx);
    }

    pub(super) fn create_workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = &mut self.launcher;
        let effective = state.effective().to_owned();
        let missing = !state
            .context_choices
            .iter()
            .any(|(name, _)| *name == effective);
        if workspaces::availability(&effective, missing, state.discovery_status()).is_err() {
            return;
        }
        let name = state.name.read(cx).value();
        let editing = state.editing;
        let previous = editing
            .and_then(|id| state.saved.iter().find(|saved| saved.id == id))
            .cloned();
        // A deleted edit target must never silently become a new workspace.
        if editing.is_some() && previous.is_none() {
            return;
        }
        let order = state.next;
        state.next = state.next.saturating_add(1);
        let id = editing.unwrap_or(order);
        let workspace = Draft {
            name: &name,
            effective: &effective,
            group: &state.group,
            namespaces: &state.namespaces,
            kinds: previous.as_ref().map(|saved| saved.kinds.as_slice()),
        }
        .build(id, order);
        if let Some(previous) = previous {
            self.replace_workspace(previous, workspace, cx);
            self.cancel_workspace_edit(window, cx);
        } else {
            state.saved.push(workspace);
            self.save_preferences(cx);
            self.open_workspace(id, window, cx);
        }
    }

    /// `changeClusterContext` in the web's workspace shell: switches the open view
    /// to `context` ephemerally without rewriting the saved workspace record. Picking
    /// the saved primary context again clears the override and restores the saved
    /// cluster group and namespaces.
    pub(super) fn retarget_workspace(
        &mut self,
        context: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.launcher.active else {
            return;
        };
        self.remember_workspace(cx);
        self.clear_dock();
        let saved_primary = self.active_saved_context();
        self.launcher.context_override =
            (saved_primary.as_deref() != Some(context.as_str())).then_some(context.clone());
        self.palette.kind = None;
        self.restore_workspace_memory(id, &context, window, cx);
        self.show_context_in_picker(context, window, cx);
        self.load_scope(false, window, cx);
    }

    /// The open workspace as viewed: the saved record when no ephemeral context
    /// override is active, or a temporary single-context view copy otherwise.
    pub(super) fn effective_saved_workspace(
        launcher: &super::launcher::LauncherState,
    ) -> Option<Cow<'_, SavedWorkspace>> {
        let saved = launcher
            .active
            .and_then(|id| launcher.saved.iter().find(|saved| saved.id == id))?;
        let Some(override_context) = launcher.context_override.as_ref() else {
            return Some(Cow::Borrowed(saved));
        };
        let mut view = saved.clone();
        view.context = override_context.clone();
        view.group.clear();
        view.group_name = None;
        view.namespaces.clear();
        Some(Cow::Owned(view))
    }

    fn dismiss_workspace_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = self
            .launcher
            .pending_delete
            .take()
            .and_then(|id| self.launcher.delete_trigger_focus.get(&id).cloned());
        if let Some(trigger) = target {
            trigger.focus(window, cx);
        } else {
            self.launcher
                .name
                .read(cx)
                .focus_handle(cx)
                .focus(window, cx);
        }
        cx.notify();
    }

    fn confirm_workspace_delete(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.delete_workspace(id, window, cx);
        self.launcher
            .name
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
    }

    pub(super) fn workspace_delete_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let id = self.launcher.pending_delete?;
        let workspace = self.launcher.saved.iter().find(|saved| saved.id == id)?;
        let dialog_focus = self.launcher.pending_delete_focus.clone();
        let cancel_focus = self.launcher.pending_delete_cancel_focus.clone();
        let confirm_focus = self.launcher.pending_delete_confirm_focus.clone();
        let title = format!("Delete workspace \"{}\"?", workspace.name);
        let description = format!(
            "This removes the saved workspace ({}). Your cluster resources and kubeconfig are not changed.",
            workspace.summary()
        );
        Some(
            div()
                .id("workspace-delete-overlay")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(gpui_kit::black().opacity(0.5))
                .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation()
                })
                .child(
                    ui::card()
                        .id("workspace-delete-dialog")
                        .test_support()
                        .role(gpui_kit::Role::Dialog)
                        .aria_label(title.clone())
                        .track_focus(&dialog_focus)
                        .w(px(384.))
                        .p(px(24.))
                        .gap(px(16.))
                        .flex()
                        .flex_col()
                        .on_key_down(cx.listener(
                            |this, event: &gpui_kit::KeyDownEvent, window, cx| {
                                if event.keystroke.key == "escape" {
                                    this.dismiss_workspace_delete(window, cx);
                                    cx.stop_propagation();
                                }
                            },
                        ))
                        .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                            if this.launcher.pending_delete.is_some() {
                                this.dismiss_workspace_delete(window, cx);
                            }
                        }))
                        .child(ui::heading(title, 18., 28.))
                        .child(ui::muted(ui::sm(description)))
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap(px(8.))
                                .child(
                                    button(Variant::Outline, 28., false)
                                        .id("workspace-delete-cancel")
                                        .test_support()
                                        .track_focus(&cancel_focus)
                                        .tab_index(0)
                                        .child(ui::xs("Cancel"))
                                        .on_key_down(cx.listener(
                                            |this, event: &gpui_kit::KeyDownEvent, window, cx| {
                                                if matches!(
                                                    event.keystroke.key.as_str(),
                                                    "enter" | "space"
                                                ) {
                                                    this.dismiss_workspace_delete(window, cx);
                                                    cx.stop_propagation();
                                                }
                                            },
                                        ))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.dismiss_workspace_delete(window, cx);
                                        })),
                                )
                                .child(
                                    button(Variant::Destructive, 28., false)
                                        .id("workspace-delete-confirm")
                                        .test_support()
                                        .track_focus(&confirm_focus)
                                        .tab_index(0)
                                        .child(ui::xs("Delete workspace"))
                                        .on_key_down(cx.listener(
                                            move |this,
                                                  event: &gpui_kit::KeyDownEvent,
                                                  window,
                                                  cx| {
                                                if matches!(
                                                    event.keystroke.key.as_str(),
                                                    "enter" | "space"
                                                ) {
                                                    this.confirm_workspace_delete(id, window, cx);
                                                    cx.stop_propagation();
                                                }
                                            },
                                        ))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.confirm_workspace_delete(id, window, cx);
                                        })),
                                ),
                        ),
                )
                .focus_trap("workspace-delete-dialog", &dialog_focus)
                .into_any_element(),
        )
    }

    /// `updateWorkspaceRecord`: replaces `previous` with `workspace`, keeping the
    /// reviews of contexts still in scope and the shortcut identities, and saves.
    fn replace_workspace(
        &mut self,
        previous: workspaces::SavedWorkspace,
        mut workspace: workspaces::SavedWorkspace,
        cx: &mut Context<Self>,
    ) {
        let state = &mut self.launcher;
        let id = workspace.id;
        workspace.reviews = previous.reviews;
        let contexts = workspace
            .contexts()
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        workspace
            .reviews
            .retain(|review| contexts.contains(&review.cluster_context));
        if state.active == Some(id) {
            self.rbac.reviews = workspace.reviews.clone();
        }
        if let Some(document) = state.transfer.documents.get_mut(&id) {
            document["spec"]["shortcuts"] = serde_json::to_value(
                crate::workspaces::shortcuts::generated(&workspace, Some(document)),
            )
            .expect("shortcut identities serialize");
        }
        if previous.name != workspace.name {
            self.persisted
                .move_forward_presets(id, &previous.name, &workspace.name);
        }
        let state = &mut self.launcher;
        if let Some(saved) = state.saved.iter_mut().find(|saved| saved.id == id) {
            *saved = workspace;
        }
        self.save_preferences(cx);
    }
}
