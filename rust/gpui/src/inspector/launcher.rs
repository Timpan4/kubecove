//! Workspace launcher, mirroring `WorkspaceLauncher.svelte` in the app's
//! launcher shell. Local saved records persist through Backend under ADR 0030.
//! Opening a workspace sets the context and limits rows and the sidebar to its namespaces.

use super::Inspector;
use super::controls::{Variant, button};
use super::overlay_motion::Overlay;
use super::request::Fetch;
use crate::focus_reveal::RevealFocusExt as _;
use crate::targets::TestSupportExt;
use crate::theme::{Palette, Tokens};
use crate::ui;
use crate::workspaces::{self, Discovery, SavedWorkspace};
use gpui_kit::base::FocusTrapElement as _;
use gpui_kit::component::input::InputState;
use gpui_kit::{
    AnyElement, Context, Div, Entity, SharedString, Stateful, Window, div, prelude::*, px,
};
use kubecove_lib::models::{AppError, ResourceSummary};

pub(super) struct LauncherState {
    pub(super) transfer: super::launcher_transfer::TransferState,
    pub(super) open: bool,
    pub(super) saved: Vec<SavedWorkspace>,
    /// The open workspace. `None` leaves only the launcher and settings, as the web's shell is
    /// absent without a selected workspace.
    pub(super) active: Option<u64>,
    /// Ephemeral view context chosen from the header combobox without rewriting the saved workspace.
    pub(super) context_override: Option<String>,
    /// Workspace awaiting delete confirmation in the launcher modal.
    pub(super) pending_delete: Option<u64>,
    pub(super) focus: gpui_kit::FocusHandle,
    /// Whether focus moved into the launcher since it opened.
    entered: bool,
    pub(super) pending_delete_focus: gpui_kit::FocusHandle,
    pub(super) pending_delete_cancel_focus: gpui_kit::FocusHandle,
    pub(super) pending_delete_confirm_focus: gpui_kit::FocusHandle,
    pub(super) delete_trigger_focus: std::collections::HashMap<u64, gpui_kit::FocusHandle>,
    /// Ids and edit order for new records.
    pub(super) next: u64,
    pub(super) name: Entity<InputState>,
    /// Kube contexts by name, with whether each is current.
    pub(super) context_choices: Vec<(String, bool)>,
    /// The form's context; empty means the current one.
    pub(super) context: String,
    pub(super) editing: Option<u64>,
    pub(super) context_menu: bool,
    pub(super) group: Vec<String>,
    /// The namespaces chosen in the form.
    pub(super) namespaces: Vec<String>,
    /// The kubeconfig source and context read that fills `context_choices`.
    pub(super) contexts: Fetch<ContextsRead>,
    /// Namespace discovery for the form's effective context.
    pub(super) discovery: Fetch<Vec<String>, AppError>,
    /// Kubeconfig source and context reads kept while fresh, as the web's query cache keeps them.
    pub(super) kubeconfig: super::kubeconfig_reads::KubeconfigReads,
}

/// A settled context read. The source warning is set when the kubeconfig source
/// read failed and the default contexts were read instead.
pub(super) struct ContextsRead {
    pub source_warning: Option<String>,
}

impl LauncherState {
    /// The context read's failure, or the source warning of a read that succeeded.
    pub(super) fn context_error(&self) -> Option<&str> {
        match &self.contexts {
            Fetch::Ready(read) => read.source_warning.as_deref(),
            contexts => contexts.failure(),
        }
    }

    /// The web's `NamespaceDiscoveryStatus`; a read that has not started counts as loading,
    /// as the web's disabled namespace query does.
    pub(super) fn discovery_status(&self) -> Discovery {
        match &self.discovery {
            Fetch::Idle | Fetch::Loading { .. } => Discovery::Loading,
            Fetch::Ready(_) => Discovery::Ready,
            Fetch::Failed(_) => Discovery::Failed,
        }
    }

    /// Discovered namespaces; empty until discovery succeeds.
    pub(super) fn discovered(&self) -> &[String] {
        match &self.discovery {
            Fetch::Ready(namespaces) => namespaces,
            _ => &[],
        }
    }
}

impl LauncherState {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Inspector>) -> Self {
        Self {
            transfer: Default::default(),
            // Startup has no open workspace, so the launcher is the first view, as in the web.
            open: true,
            saved: vec![],
            active: None,
            context_override: None,
            pending_delete: None,
            focus: cx.focus_handle(),
            entered: false,
            pending_delete_focus: cx.focus_handle(),
            pending_delete_cancel_focus: cx.focus_handle().tab_stop(true),
            pending_delete_confirm_focus: cx.focus_handle().tab_stop(true),
            delete_trigger_focus: std::collections::HashMap::new(),
            next: 1,
            name: cx.new(|cx| InputState::new(window, cx)),
            context_choices: vec![],
            context: String::new(),
            editing: None,
            context_menu: false,
            group: vec![],
            namespaces: vec![],
            contexts: Fetch::Idle,
            discovery: Fetch::Idle,
            kubeconfig: Default::default(),
        }
    }

    pub(super) fn active_namespaces(&self) -> &[String] {
        if self.context_override.is_some() {
            return &[];
        }
        self.active
            .and_then(|id| self.saved.iter().find(|saved| saved.id == id))
            .map_or(&[], |saved| saved.namespaces.as_slice())
    }

    pub(super) fn overview_kind(&self, kind: &str, api_version: Option<&str>) -> bool {
        self.active
            .and_then(|id| self.saved.iter().find(|saved| saved.id == id))
            .map_or_else(
                || crate::model::WORKSPACE_KINDS.contains(&kind),
                |saved| {
                    saved
                        .kinds
                        .iter()
                        .any(|saved| saved.matches(kind, api_version))
                },
            )
    }

    /// Rows in the open workspace's namespaces; cluster-scoped rows always.
    pub(super) fn in_scope(&self, row: &ResourceSummary) -> bool {
        let namespaces = self.active_namespaces();
        namespaces.is_empty()
            || row
                .namespace
                .as_ref()
                .is_none_or(|namespace| namespaces.contains(namespace))
    }

    pub(super) fn shows_namespace(&self, namespace: &str) -> bool {
        let namespaces = self.active_namespaces();
        namespaces.is_empty() || namespaces.iter().any(|candidate| candidate == namespace)
    }

    pub(super) fn has_context(&self, context: &str) -> bool {
        self.context_choices.iter().any(|(name, _)| name == context)
    }

    pub(super) fn effective(&self) -> &str {
        workspaces::effective_context(&self.context, &self.context_choices)
    }
}

/// The web's "No saved workspaces yet" empty state.
fn no_saved_workspaces() -> crate::targets::ObservedElement<Stateful<Div>> {
    div()
        .id("workspaces-empty")
        .test_support()
        .aria_label("No saved workspaces yet")
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .min_h(px(208.))
        .p(px(24.))
        .rounded(px(10.))
        .border_1()
        .border_color(Tokens::border())
        .bg(Tokens::card())
        .child(ui::icon("plus", 20., Tokens::muted_foreground()))
        .child(ui::medium(ui::sm("No saved workspaces yet")))
        .child(
            ui::muted(ui::xs(
                "Create a workspace from a cluster context to start inspecting resources, topology, and live sessions.",
            ))
            .text_center(),
        )
}

/// The web's "Context unavailable" badge for a saved workspace with a missing context.
fn context_unavailable(name: &str) -> crate::targets::ObservedElement<Stateful<Div>> {
    div()
        .id(SharedString::from(format!("workspace-unavailable:{name}")))
        .test_support()
        .aria_label(format!("{name} Context unavailable"))
        .self_start()
        .flex()
        .items_center()
        .h(px(20.))
        .px(px(6.))
        .rounded(px(4.))
        .border_1()
        .border_color(Palette::amber500(0.4))
        .child(ui::xs("Context unavailable").text_color(Palette::amber300()))
}

impl Inspector {
    pub(super) fn open_launcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace_open() {
            self.request_workspace_leave(super::exec::LeaveIntent::Launcher, window, cx);
            return;
        }
        self.show_launcher(window, cx);
    }

    pub(super) fn show_launcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.open {
            self.close_palette(window, cx);
        }
        // The leave guard already finished stopping the reviewed sessions.
        if self.workspace_open() {
            self.remember_workspace(cx);
            self.store_active_reviews();
            self.close_detail(cx);
            self.clear_dock();
            self.launcher.active = None;
            self.settings.return_page = None;
        }
        let state = &mut self.launcher;
        state.open = true;
        state.context_override = None;
        state.pending_delete = None;
        state.editing = None;
        state.context.clear();
        state.context_menu = false;
        state.group.clear();
        state.namespaces.clear();
        state
            .name
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.load_launcher_contexts(false, window, cx);
        self.drop_orphaned_workspace(cx);
        // Another device may have saved workspaces since the last read.
        if self.account_workspaces.is_on() {
            self.load_account_workspaces(window, cx);
        }
    }

    /// Loads the launcher's contexts. `force` is Retry, which refetches the source and contexts.
    /// A namespace read in flight keeps running: a successful context read restarts discovery,
    /// and a failed one leaves the effective context, and so that read, unchanged.
    pub(super) fn load_launcher_contexts(
        &mut self,
        force: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let read = self.read_kubeconfig_contexts(force, window, cx, Self::apply_launcher_contexts);
        self.launcher.contexts = Fetch::start(read);
        cx.notify();
    }

    /// Applies a settled context read to the launcher's context choices.
    pub(super) fn apply_launcher_contexts(
        &mut self,
        result: Result<Vec<kubecove_lib::models::ClusterContext>, kubecove_lib::models::AppError>,
        source_warning: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(contexts) => {
                let state = &mut self.launcher;
                let before = state.effective().to_owned();
                state.context_choices = contexts
                    .into_iter()
                    .map(|context| (context.name, context.is_current))
                    .collect();
                // A new current context moves an unpicked form to another
                // cluster, so its selections reset as `choose_launcher_context`'s do.
                if state.effective() != before {
                    state.namespaces.clear();
                    let effective = state.effective().to_owned();
                    state.group.retain(|member| *member != effective);
                }
                state.contexts = Fetch::Ready(ContextsRead { source_warning });
                self.discover_namespaces(window, cx);
                self.update_saved_overview();
            }
            Err(error) => {
                self.launcher.contexts = Fetch::Failed(source_warning.unwrap_or(error.message));
            }
        }
        cx.notify();
    }

    /// Namespace discovery for the form's effective context.
    pub(super) fn discover_namespaces(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = &mut self.launcher;
        let effective = state.effective().to_owned();
        state.name.update(cx, |input, cx| {
            input.set_placeholder(effective.clone(), window, cx)
        });
        if effective.is_empty() {
            state.discovery = Fetch::Ready(Vec::new());
            cx.notify();
            return;
        }
        let read = crate::backend::namespaces_for_context(self.backend.clone(), effective);
        let read = self.timings.measure("namespaces", read);
        let read = cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                this.launcher.discovery = match result {
                    Ok(namespaces) => {
                        Fetch::Ready(namespaces.into_iter().map(|ns| ns.name).collect())
                    }
                    Err(error) => Fetch::Failed(error),
                };
                cx.notify();
            });
        });
        self.launcher.discovery = Fetch::start(read);
        cx.notify();
    }

    pub(super) fn choose_launcher_context(
        &mut self,
        context: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = &mut self.launcher;
        state.context_menu = false;
        if state.effective() != context {
            state.context = context;
            state.namespaces.clear();
            state.group.retain(|member| member != &state.context);
            self.discover_namespaces(window, cx);
        }
        cx.notify();
    }

    pub(super) fn open_workspace(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace_open() {
            self.request_workspace_leave(super::exec::LeaveIntent::Workspace(id), window, cx);
            return;
        }
        self.enter_workspace(id, window, cx);
    }

    pub(super) fn enter_workspace(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_leave(cx) {
            return;
        }
        self.remember_workspace(cx);
        self.store_active_reviews();
        let Some(workspace) = self.launcher.saved.iter().find(|saved| saved.id == id) else {
            return;
        };
        self.rbac.reviews = workspace.reviews.clone();
        self.rbac.review_editor_key = None;
        self.palette.kind = None;
        self.workspace_name = workspace.name.clone().into();
        let context = workspace.context.clone();
        self.launcher.active = Some(id);
        self.launcher.context_override = None;
        self.launcher.pending_delete = None;
        self.launcher.open = false;
        self.settings.return_page = None;
        self.close_detail(cx);
        self.clear_dock();
        self.restore_workspace_memory(id, &context, window, cx);
        self.context_picker.update(cx, |picker, cx| {
            picker.set_selected_value(&SharedString::from(context), window, cx)
        });
        self.load_scope(false, window, cx);
        if self.persisted.preferences.auto_start_saved_port_forwards {
            self.start_workspace_forwards(window, cx);
        }
    }

    pub(super) fn sync_workspace_reviews(&mut self) {
        if let Some(id) = self.launcher.active
            && let Some(workspace) = self.launcher.saved.iter_mut().find(|s| s.id == id)
        {
            workspace.reviews = self.rbac.reviews.clone();
        }
    }

    /// `deleteWorkspace` in the web's workspace store: removes the record, and clears the open
    /// workspace when the deleted record is that one. The launcher stays open with no workspace.
    /// Deleting the open workspace also stops its live sessions, as the web's cleanup does when the
    /// selected workspace clears.
    pub(super) fn delete_workspace(
        &mut self,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.launcher.active == Some(id) {
            self.clear_dock();
        }
        let state = &mut self.launcher;
        state.saved.retain(|saved| saved.id != id);
        if state.pending_delete == Some(id) {
            state.pending_delete = None;
        }
        state.delete_trigger_focus.remove(&id);
        let deleted_editing = state.editing == Some(id);
        let deleted_open = state.active == Some(id);
        if deleted_open {
            state.active = None;
            state.context_override = None;
            state.open = true;
        }
        if deleted_editing {
            self.cancel_workspace_edit(window, cx);
        }
        self.navigation.forget(id);
        self.save_preferences(cx);
        if deleted_open {
            self.stop_sessions_outside_workspace(cx);
        }
        cx.notify();
    }

    /// Whether a workspace is open. The shell, its sidebar, palette and header controls, and every
    /// workspace page exist only then. Without one, only the launcher and settings render.
    pub(super) fn workspace_open(&self) -> bool {
        self.launcher.active.is_some()
    }

    /// Copies the open workspace's RBAC reviews into its record before the record is replaced or
    /// closed.
    fn store_active_reviews(&mut self) {
        if let Some(active) = self.launcher.active
            && let Some(workspace) = self
                .launcher
                .saved
                .iter_mut()
                .find(|saved| saved.id == active)
        {
            workspace.reviews = std::mem::take(&mut self.rbac.reviews);
        }
    }

    /// The launcher and command palette, drawn over the workspace.
    pub(super) fn overlays(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut overlays = Vec::new();
        if let Some(dialog) = self.argo_sync_dialog(cx) {
            overlays.push(dialog);
        }
        if let Some(dialog) = self.argo_connection_dialog(cx) {
            overlays.push(dialog);
        }
        if let Some(dialog) = self.exec_leave_dialog(cx) {
            overlays.push(dialog);
        }
        if let Some(dialog) = self.account_dialog(cx) {
            overlays.push(dialog);
        }
        if self.launcher.open {
            for id in self
                .launcher
                .saved
                .iter()
                .map(|saved| saved.id)
                .collect::<Vec<_>>()
            {
                self.launcher
                    .delete_trigger_focus
                    .entry(id)
                    .or_insert_with(|| cx.focus_handle().tab_stop(true));
            }
            if !std::mem::replace(&mut self.launcher.entered, true) {
                super::keyboard_focus::enter(self.launcher.focus.clone(), window, cx);
            }
            overlays.push(
                self.launcher_view(window, cx)
                    .focus_trap("launcher", &self.launcher.focus)
                    .into_any_element(),
            );
            if let Some(dialog) = self.workspace_delete_dialog(cx) {
                overlays.push(dialog);
            }
        }
        self.launcher.entered = self.launcher.open;
        if let Some(dialog) = self.named_views_dialog(cx) {
            overlays.push(dialog);
        }
        overlays.extend(self.gitops_definitions_dialog(window, cx));
        overlays.extend(self.plan_dialog(window, cx));
        if let Some(dialog) = self.external_providers_dialog(cx) {
            overlays.push(dialog);
        }
        if let Some(dialog) = self.fleet_dialog(cx) {
            overlays.push(dialog);
        }
        overlays.extend(self.helm_dialog(window, cx));
        if let Some(shown) = self
            .overlay_motion
            .sample(Overlay::Palette, self.palette.open)
        {
            overlays.push(self.palette_overlay(shown, window, cx));
        }
        overlays
    }

    fn launcher_view(&self, _: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id("launcher")
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .bg(Tokens::background())
            .font_family(crate::theme::SANS)
            .text_color(Tokens::foreground())
            .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
                cx.stop_propagation()
            })
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .h(px(50.))
                    .px(px(16.))
                    .border_b_1()
                    .border_color(Tokens::border())
                    .bg(Tokens::card())
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(px(8.))
                            .child(ui::semibold(ui::sm("KubeCove")))
                            .child(ui::muted(ui::xs("Workspaces"))),
                    )
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .flex()
                            .justify_center()
                            .child(ui::medium(ui::sm("Workspaces"))),
                    )
                    .child(
                        ui::ghost_icon("settings", 28., 14.)
                            .id("launcher-settings")
                            .test_support()
                            .aria_label("Open settings")
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.launcher.open = false;
                                this.open_settings(window, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .id("launcher-body")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .justify_center()
                    .overflow_y_scroll()
                    .p(px(24.))
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(16.))
                            .w_full()
                            .max_w(px(1152.))
                            .mx_auto()
                            .child(self.saved_workspaces(cx))
                            .child(self.workspace_form(cx)),
                    )
                    .reveal_focus(),
            )
    }

    fn saved_workspaces(&self, cx: &mut Context<Self>) -> Div {
        let state = &self.launcher;
        let mut saved: Vec<&SavedWorkspace> = state.saved.iter().collect();
        saved.sort_by_key(|workspace| std::cmp::Reverse(workspace.updated));
        let empty = saved.is_empty() && self.launcher_contexts_loading().ready();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .mb(px(12.))
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(px(8.))
                            .child(
                                ui::semibold(ui::text("Workspaces", 16., 24.))
                                    .font_family(crate::theme::HEADING),
                            )
                            .child(ui::muted(ui::xs(format!("{} saved", saved.len())))),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(
                                button(Variant::Outline, 24., state.transfer.busy())
                                    .id("settings-button:Import")
                                    .test_support()
                                    .aria_label("Import")
                                    .child(ui::icon("upload", 12., Tokens::foreground()))
                                    .child("Import")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.import_workspace_file(window, cx)
                                    })),
                            )
                            .child(
                                button(Variant::Outline, 24., state.transfer.busy())
                                    .id("settings-button:Export all")
                                    .test_support()
                                    .aria_label("Export all")
                                    .child(ui::icon("download", 12., Tokens::foreground()))
                                    .child("Export all")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.export_workspace_file(None, window, cx)
                                    })),
                            ),
                    ),
            )
            .children(
                self.account_workspaces_notice(cx)
                    .map(|notice| notice.mb(px(8.))),
            )
            .child(self.workspace_transfer_panel(cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .when(empty, |list| list.child(no_saved_workspaces()))
                    .children(saved.into_iter().map(|workspace| {
                        let id = workspace.id;
                        let unavailable = !state.context_choices.is_empty()
                            && workspace
                                .context_names()
                                .any(|context| !state.has_context(context));
                        div()
                            .id(("workspace", id as usize))
                            .test_support()
                            .aria_label(workspace.name.clone())
                            .aria_description(workspace.summary())
                            .flex()
                            .items_start()
                            .gap(px(8.))
                            .pt(px(12.))
                            .pb(px(24.))
                            .rounded(px(10.))
                            .border_1()
                            .border_color(if unavailable {
                                Palette::amber500(0.4)
                            } else {
                                Tokens::border()
                            })
                            .bg(Tokens::card())
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(4.))
                                    .px(px(12.))
                                    .child(ui::medium(ui::sm(workspace.name.clone())).truncate())
                                    .when(unavailable, |column| {
                                        column.child(context_unavailable(&workspace.name))
                                    })
                                    .child(
                                        ui::muted(ui::xs(workspace.summary()))
                                            .line_height(px(19.5))
                                            .truncate(),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .px(px(12.))
                                    .child(
                                        button(Variant::Default, 24., false)
                                            .id(("workspace-open", id as usize))
                                            .test_support()
                                            .aria_label(format!("Open {}", workspace.name))
                                            .child(ui::icon(
                                                "folder-open",
                                                12.,
                                                Tokens::primary_foreground(),
                                            ))
                                            .child("Open")
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.open_workspace(id, window, cx)
                                            })),
                                    )
                                    .child(
                                        ui::ghost_icon("download", 24., 14.)
                                            .id(("workspace-export", id as usize))
                                            .test_support()
                                            .aria_label(format!("Export {}", workspace.name))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.export_workspace_file(Some(id), window, cx)
                                            })),
                                    )
                                    .child(
                                        ui::ghost_icon("pencil", 24., 14.)
                                            .id(("workspace-edit", id as usize))
                                            .test_support()
                                            .aria_label(format!("Edit {}", workspace.name))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.edit_workspace(id, window, cx)
                                            })),
                                    )
                                    .child({
                                        let trigger_focus =
                                            self.launcher.delete_trigger_focus.get(&id).cloned();
                                        div()
                                            .id(("workspace-delete", id as usize))
                                            .test_support()
                                            .role(gpui_kit::Role::Button)
                                            .aria_label(format!("Delete {}", workspace.name))
                                            .when_some(trigger_focus, |el, focus| {
                                                crate::targets::focus_ring(
                                                    el.track_focus(&focus),
                                                    false,
                                                )
                                            })
                                            .tab_index(0)
                                            .cursor_pointer()
                                            .on_key_down(cx.listener(
                                                move |this,
                                                      event: &gpui_kit::KeyDownEvent,
                                                      window,
                                                      cx| {
                                                    if matches!(
                                                        event.keystroke.key.as_str(),
                                                        "enter" | "space"
                                                    ) {
                                                        this.launcher.pending_delete = Some(id);
                                                        this.launcher
                                                            .pending_delete_cancel_focus
                                                            .focus(window, cx);
                                                        cx.stop_propagation();
                                                        cx.notify();
                                                    }
                                                },
                                            ))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.launcher.pending_delete = Some(id);
                                                this.launcher
                                                    .pending_delete_cancel_focus
                                                    .focus(window, cx);
                                                cx.notify();
                                            }))
                                            .child(
                                                ui::ghost_icon("trash-2", 24., 14.)
                                                    .text_color(Tokens::muted_foreground()),
                                            )
                                    }),
                            )
                    })),
            )
    }
}
