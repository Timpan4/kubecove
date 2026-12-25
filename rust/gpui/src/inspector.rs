mod access_explanation;
mod account_details;
mod account_text;
mod account_workspaces;
mod actions;
mod area;
mod argo;
mod capacity_chain;
mod clipped;
mod cluster;
mod compare;
mod container_files;
mod context_filter;
mod controls;
pub(crate) use controls::{Variant, button, diff_pre};
mod copyable;
mod credential_panel;
mod custom_resources;
mod debug_containers;
mod delivery_summary;
mod delivery_trace;
mod delivery_ui;
mod desktop_menu;
mod detail;
mod details_tab;
mod diagnostics;
mod dock;
mod dock_logs;
mod draft_navigation;
mod events;
mod events_tab;
mod exec;
#[path = "external_providers.rs"]
mod external_providers;
mod feedback;
#[path = "fleet.rs"]
mod fleet;
mod flux_operations;
mod foreground_bar;
mod forward_tab;
mod friendly_error;
mod gateway;
#[path = "gitops_admin.rs"]
mod gitops_admin;
mod gitops_card;
mod gitops_controllers;
#[path = "gitops_definitions.rs"]
mod gitops_definitions;
mod gitops_deliveries;
mod gitops_nav;
mod gitops_page;
mod gitops_section;
mod gitops_tooltip;
mod header;
mod helm_card;
mod helm_details;
#[path = "helm_operations.rs"]
mod helm_operations;
mod helm_page;
mod incident_guide;
mod incident_queue;
mod incidents;
mod keyboard_focus;
mod kind_selection;
mod kubeconfig_reads;
mod launcher;
mod launcher_form;
mod launcher_transfer;
mod live_data;
pub use live_data::COALESCE as RESOURCE_WATCH_COALESCE;
mod interaction_report;
mod live_events;
mod live_rows;
mod live_session_popover;
mod live_start;
mod live_status;
mod load_trace;
mod loading;
mod log_row;
mod log_view;
mod logs_state;
mod logs_tab;
mod manifest_owner;
#[path = "manifest_projects.rs"]
mod manifest_projects;
mod map;
mod map_context;
mod metric_history;
mod metrics;
mod named_views;
mod namespace_list;
mod navigation_state;
mod node_drain;
mod overlay_motion;
mod overview;
mod overview_findings;
mod overview_saved;
mod overview_shortcuts;
mod overview_state;
mod page_refresh;
mod palette;
mod partial;
mod plans;
mod port_forward_rows;
mod port_forwards;
mod preference_controls;
mod preferences;
mod presentation;
mod preset_table;
mod rbac;
mod read_scope;
mod recovery;
mod remote_notice;
mod request;
mod resource_filter_controls;
mod resource_filters;
mod resource_observation;
mod resource_order;
mod resource_profile;
mod resource_query_controls;
mod resources;
mod restore_inventory;
mod restore_prompt;
mod revisions_tab;
mod rollout;
mod row_changes;
mod row_index;
mod saved_forward_form;
mod scope;
mod scope_arrivals;
mod secret_data;
mod session_actions;
mod session_cleanup;
mod settings_account;
mod settings_integrations;
mod settings_kubeconfig;
mod settings_mcp;
mod settings_page;
mod settings_profiles;
mod settings_sections;
mod settings_users;
mod shell;
mod sidebar;
mod sidebar_cache;
mod sidebar_discovery;
mod sidebar_fold;
mod sidebar_reveal;
mod sidebar_tree;
mod source_consumers;
mod storage;
mod surface;
mod table;
mod table_columns;
mod table_controls;
mod table_return;
mod table_status;
mod tauri_import_notice;
mod timeline;
mod timestamp_text;
mod update_panel;
mod updates;
mod usage;
mod watch_status;
mod windowed;
mod workload_cost;
mod workspace_editing;
mod workspace_entries;
mod workspace_reads;
mod yaml;

use crate::backend::Backend;
use crate::theme::Tokens;
use detail::Detail;
use gpui_kit::component::{
    IconName, IndexPath,
    input::{Input, InputEvent, InputState},
    select::{SearchableVec, SelectEvent, SelectState},
};
use gpui_kit::{AppContext, Context, Entity, SharedString, Subscription, Task, Window, prelude::*};
use kubecove_lib::models::{NamespaceSummary, ResourceSummary};
use std::{rc::Rc, sync::Arc};

type Choices = SelectState<SearchableVec<SharedString>>;

enum Load {
    Loading,
    Ready,
    Failed(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Page {
    Overview,
    Resources,
    ClusterOverview,
    Incidents,
    PortForwards,
    Rbac,
    Settings,
    GitOps,
    Helm,
    Namespaces,
    Fleet,
    Manifests,
}

enum PageDestination {
    Page(Page),
    HelmRelease(helm_page::HelmTarget),
}

impl PageDestination {
    fn helm_target(self) -> Option<helm_page::HelmTarget> {
        match self {
            Self::Page(_) => None,
            Self::HelmRelease(target) => Some(target),
        }
    }
}

/// The native workspace: sidebar navigation, header and the active page, laid
/// out like the Svelte `WorkspaceShell`.
pub struct Inspector {
    focus: gpui_kit::FocusHandle,
    backend: Arc<dyn Backend>,
    timings: crate::diagnostics::Timings,
    presentation: presentation::Presentation,
    loading: loading::LoadingDelays,
    overlay_motion: overlay_motion::OverlayMotion,
    foreground: foreground_bar::ForegroundBar,
    persisted: crate::preferences::Document,
    account_workspaces: account_workspaces::AccountWorkspaces,
    persistence_error: Option<String>,
    workspace_name: SharedString,
    workspace_read: Option<workspace_reads::OverviewRead>,
    saved_overview: overview_saved::SavedOverview,
    overview_ui: overview_state::State,
    restore_inventory: Option<restore_inventory::RestoreInventory>,
    shortcut_owner: Option<(u64, String, String)>,
    scope: read_scope::ChosenScope,
    page: Page,
    context_picker: Entity<Choices>,
    search: Entity<InputState>,
    namespaces: Vec<NamespaceSummary>,
    table_sort: crate::table_sort::Sort,
    /// Group and kind-group keys the table has collapsed, as `collapsedGroups` on the web.
    collapsed_groups: std::collections::HashSet<String>,
    visible: crate::model::Visible,
    row_index: row_index::RowIndex,
    row_changes: row_changes::RowChanges,
    table_page: usize,
    table_rows: windowed::Windowed,
    table_scroll: table::TableScroll,
    /// One focus handle per table row's name control, kept while the row is on the page.
    table_focus: std::cell::RefCell<std::collections::HashMap<String, gpui_kit::FocusHandle>>,
    timeline: timeline::State,
    observation: resource_observation::ResourceObservation,
    warnings: Vec<String>,
    detail: Detail,
    map: map::MapState,
    /// The developer topology harness, while open.
    #[cfg(any(debug_assertions, feature = "topology-spike"))]
    spike: Option<Box<map::spike::Spike>>,
    /// The map panel's collapse choice. `None` follows "Show ownership map by default".
    map_open: Option<bool>,
    table_open: bool,
    /// The detail pane's percent under the current size key (GitOps or not).
    detail_size: Option<f32>,
    detail_dragging: bool,
    detail_resize: gpui_kit::FocusHandle,
    /// The last focused control outside popovers and dialogs (`keyboard_focus.rs`).
    outside_focus: Option<gpui_kit::FocusHandle>,
    metrics: metrics::MetricsState,
    usage: usage::UsageState,
    gitops: gitops_section::GitOpsState,
    gitops_page: gitops_page::GitOpsPage,
    argo: argo::ArgoState,
    recovery: recovery::RecoveryState,
    flux: flux_operations::FluxSubmissions,
    debug: debug_containers::DebugSubmissions,
    /// Resource action executions still in flight when their detail closed.
    running_actions: Vec<actions::RunningAction>,
    helm_page: helm_page::HelmPage,
    helm_operations: helm_operations::HelmOperations,
    fleet: fleet::Fleet,
    manifest_projects: manifest_projects::ManifestProjects,
    gitops_definitions: gitops_definitions::GitopsDefinitions,
    gitops_admin: gitops_admin::GitopsAdmin,
    access_explanation: access_explanation::AccessExplanation,
    cluster: cluster::ClusterState,
    incidents: incidents::IncidentsState,
    /// What changed around the open Deployment or Pod. Never stored on disk.
    observed: rollout::ObservedHistory,
    sessions: port_forwards::SessionsState,
    exec: exec::ExecState,
    dock: dock::DockState,
    rbac: rbac::RbacState,
    settings: settings_page::SettingsState,
    launcher: launcher::LauncherState,
    palette: palette::PaletteState,
    live_menu_open: bool,
    /// Kept here, because a compact detail pane takes the page out of the tree.
    page_scroll: gpui_kit::ScrollHandle,
    /// The compact-width navigation drawer; only shown below `sidebar::COMPACT_WIDTH`.
    navigation_open: bool,
    namespace_list: namespace_list::NamespaceListState,
    update_panel: update_panel::PanelState,
    updates: updates::Updates,
    live: live_data::LiveData,
    kind_selection: kind_selection::KindSelection,
    filters: resource_filters::ResourceFilters,
    sidebar_tree: sidebar_tree::TreeState,
    navigation: navigation_state::Memory,
    named_views: named_views::NamedViews,
    page_refresh: page_refresh::PageRefresh,
    plans: plans::PlanHost,
    notice: Option<String>,
    feedback: feedback::Feedback,
    restore_prompt: restore_prompt::RestorePrompt,
    session_cleanup: session_cleanup::SessionCleanup,
    request: Rc<()>,
    context_task: Option<Task<()>>,
    scope_trace: Option<load_trace::LoadTrace>,
    map_trace: Option<load_trace::LoadTrace>,
    _subscriptions: Vec<Subscription>,
}

impl Inspector {
    pub fn new(backend: Arc<dyn Backend>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let context_picker = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(Vec::<SharedString>::new()),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
            .searchable(true)
        });
        let search = cx.new(|cx| {
            InputState::new(window, cx).placeholder(
                "Search by name, namespace, kind, owner, GitOps owner, Helm release...",
            )
        });
        let owner = cx.entity().downgrade();
        let subscriptions = vec![
            cx.on_focus_lost(window, Self::recover_focus),
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.refresh_focused_page(cx);
                }
                // The map's edge motion starts and stops with the window (`map/flow.rs`).
                cx.notify();
            }),
            cx.subscribe_in(&search, window, |this, _, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.table_page = 0;
                    this.filter_search(cx);
                }
            }),
            cx.subscribe_in(&context_picker, window, |this, _, event, window, cx| {
                let SelectEvent::Confirm(Some(context)) = event else {
                    return;
                };
                if let Some(current) = this.effective_context()
                    && current != context.as_ref()
                {
                    this.show_context_in_picker(current, window, cx);
                    this.request_workspace_leave(
                        exec::LeaveIntent::Context(context.to_string()),
                        window,
                        cx,
                    );
                }
            }),
        ];
        let can_close = move |window: &mut Window, cx: &mut gpui_kit::App| {
            owner
                .update(cx, |this, cx| {
                    this.can_leave(cx) && this.can_close_after_account_saves(window, cx)
                })
                .unwrap_or(true)
        };
        if cfg!(target_os = "macos") {
            let inspector = cx.weak_entity();
            desktop_menu::install(window, cx, can_close.clone(), move |window, cx| {
                let _ = inspector.update(cx, |this, cx| this.open_settings(window, cx));
            });
        }
        window.on_window_should_close(cx, can_close);
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut this = Self {
            focus,
            timings: Default::default(),
            presentation: Default::default(),
            loading: Default::default(),
            overlay_motion: Default::default(),
            foreground: Default::default(),
            backend,
            persisted: Default::default(),
            account_workspaces: Default::default(),
            persistence_error: None,
            workspace_name: "KubeCove".into(),
            workspace_read: None,
            saved_overview: Default::default(),
            overview_ui: Default::default(),
            restore_inventory: None,
            shortcut_owner: None,
            scope: read_scope::ChosenScope::default(),
            page: Page::Overview,
            page_scroll: Default::default(),
            context_picker,
            search,
            namespaces: vec![],
            table_sort: Default::default(),
            collapsed_groups: Default::default(),
            visible: Default::default(),
            row_index: Default::default(),
            row_changes: Default::default(),
            table_page: 0,
            table_rows: windowed::Windowed::unwrapped(),
            table_scroll: table::TableScroll::default(),
            table_focus: Default::default(),
            timeline: Default::default(),
            observation: Default::default(),
            warnings: vec![],
            detail: Detail::Closed,
            map: map::MapState::new(cx),
            #[cfg(any(debug_assertions, feature = "topology-spike"))]
            spike: None,
            map_open: None,
            table_open: true,
            detail_size: None,
            detail_dragging: false,
            detail_resize: cx.focus_handle().tab_stop(true),
            outside_focus: None,
            metrics: Default::default(),
            usage: Default::default(),
            gitops: Default::default(),
            gitops_page: gitops_page::GitOpsPage::new(cx.focus_handle().tab_stop(true)),
            argo: argo::ArgoState::new(window, cx),
            recovery: Default::default(),
            flux: Default::default(),
            debug: Default::default(),
            running_actions: Vec::new(),
            helm_page: helm_page::HelmPage::new(window, cx),
            helm_operations: helm_operations::HelmOperations::new(window, cx),
            fleet: fleet::Fleet::new(window, cx),
            manifest_projects: manifest_projects::ManifestProjects::new(window, cx),
            gitops_definitions: gitops_definitions::GitopsDefinitions::new(window, cx),
            gitops_admin: gitops_admin::GitopsAdmin::new(window, cx),
            access_explanation: Default::default(),
            cluster: Default::default(),
            incidents: incidents::IncidentsState::new(),
            observed: Default::default(),
            sessions: port_forwards::SessionsState::new(),
            exec: exec::ExecState::new(window, cx),
            dock: dock::DockState::new(cx),
            rbac: rbac::RbacState::new(window, cx),
            settings: settings_page::SettingsState::new(window, cx),
            launcher: launcher::LauncherState::new(window, cx),
            palette: palette::PaletteState::new(window, cx),
            live_menu_open: false,
            navigation_open: false,
            namespace_list: Default::default(),
            update_panel: update_panel::PanelState::new(cx),
            updates: Default::default(),
            live: Default::default(),
            kind_selection: kind_selection::KindSelection::new(window, cx),
            filters: resource_filters::ResourceFilters::new(window, cx),
            sidebar_tree: Default::default(),
            navigation: Default::default(),
            named_views: named_views::NamedViews::new(window, cx),
            page_refresh: Default::default(),
            plans: Default::default(),
            notice: None,
            feedback: Default::default(),
            restore_prompt: Default::default(),
            session_cleanup: Default::default(),
            request: Rc::new(()),
            context_task: None,
            scope_trace: None,
            map_trace: None,
            _subscriptions: subscriptions,
        };
        this.load_preferences(cx);
        this.load_contexts(window, cx);
        // Without an open workspace the launcher is the startup view, so its own context and
        // namespace reads start here rather than on the first open.
        this.load_launcher_contexts(false, window, cx);
        // The web checks once at startup when updates are enabled (`scheduleAutomaticUpdateCheck`).
        this.check_for_updates(window, cx);
        this
    }

    /// Opens a saved workspace named `name` on `context` at startup. The web driver creates its
    /// workspace through the launcher form, so this is the parity harness's setup seam.
    pub fn with_saved_workspace(
        mut self,
        name: impl Into<SharedString>,
        context: impl Into<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        self.workspace_name = name.into();
        self.seed_saved_workspace(context.into(), cx);
        self
    }

    fn open_page(&mut self, page: Page, cx: &mut Context<Self>) {
        self.navigate_page(PageDestination::Page(page), cx);
    }

    pub(super) fn return_to_page(&mut self, page: Page, cx: &mut Context<Self>) {
        self.navigate_page_with_helm_reset(PageDestination::Page(page), false, cx);
    }

    fn navigate_page(&mut self, destination: PageDestination, cx: &mut Context<Self>) {
        self.navigate_page_with_helm_reset(destination, true, cx);
    }

    fn navigate_page_with_helm_reset(
        &mut self,
        destination: PageDestination,
        reset_helm_target: bool,
        cx: &mut Context<Self>,
    ) {
        let page = match &destination {
            PageDestination::Page(page) if *page == self.page => {
                if *page == Page::Helm {
                    self.close_helm_install(cx);
                    if self.helm_page.set_target(None) {
                        self.load_helm(cx);
                    }
                }
                return;
            }
            PageDestination::Page(page) => *page,
            PageDestination::HelmRelease(_) => Page::Helm,
        };
        let Some(exec::LeaveIntent::Page(destination)) =
            self.guard_draft_leave(exec::LeaveIntent::Page(destination), cx)
        else {
            return;
        };
        self.gitops_page.workspace = None;
        self.argo.reset_dialog(argo::DialogHost::Page, cx);
        self.close_detail(cx);
        self.map.read.cancel();
        self.set_page(page);
        if self.workspace_kind_picker() {
            self.restore_picker_kinds();
            self.filter(cx);
        }
        self.session_cleanup.notice = None;
        if page == Page::Helm && reset_helm_target {
            self.close_helm_install(cx);
            self.helm_page.set_target(destination.helm_target());
        }
        if matches!(page, Page::Resources | Page::ClusterOverview) {
            self.load_topology(cx);
        }
        if page == Page::Overview {
            self.load_workspace_overview(false, None, cx);
        } else {
            self.workspace_read = None;
        }
        self.load_page(cx);
        cx.notify();
    }

    fn select_namespace(
        &mut self,
        namespace: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.defer_leave(exec::LeaveIntent::Namespace(namespace.clone()), cx) {
            return;
        }
        if !self.can_leave(cx) {
            return;
        }
        self.leave_named_view(window, cx);
        // Resource navigation starts unfiltered, as `openResources` does on the web.
        self.filters.health = resource_filters::HealthFilter::All;
        self.gitops_page.workspace = None;
        self.set_page(Page::Resources);
        self.sidebar_tree.selected = None;
        self.shortcut_owner = None;
        self.palette.kind = None;
        self.live.selected = None;
        self.live.kind_locked = false;
        self.restore_picker_kinds();
        // The sidebar scope replaces any toolbar namespace selection.
        self.filters.namespaces.clear();
        if let Some(namespace) = &namespace {
            self.visit_scope(
                crate::workspaces::entries::EntryKind::Namespace,
                self.scope.context.clone(),
                Some(namespace.clone()),
                namespace.clone(),
                cx,
            );
        }
        self.filter(cx);
        let moved = self.scope.namespace != namespace;
        self.scope.namespace = namespace;
        if moved || !self.reads_cover_choice() {
            self.load_scope(false, window, cx);
        } else {
            self.load_topology(cx);
        }
        cx.notify();
    }

    fn close_detail(&mut self, cx: &mut Context<Self>) {
        if self.defer_leave(exec::LeaveIntent::Close, cx) {
            return;
        }
        if !self.can_leave(cx) {
            return;
        }
        self.drop_detail(cx);
    }

    /// Closes the detail without asking about its draft or sessions.
    fn drop_detail(&mut self, cx: &mut Context<Self>) {
        self.keep_argo_submission();
        self.keep_action_execution();
        self.detail = Detail::Closed;
        self.access_explanation.close();
        self.argo.reset_dialog(argo::DialogHost::Detail, cx);
        self.notice = None;
        cx.notify();
    }

    fn open_resource(
        &mut self,
        resource: ResourceSummary,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_resource_on(resource, None, window, cx);
    }

    fn search_input(&self) -> impl IntoElement {
        Input::new(&self.search)
            .id("search")
            .aria_label("Search resources")
            .prefix(
                gpui_kit::component::Icon::new(IconName::Search)
                    .size_4()
                    .text_color(Tokens::muted_foreground()),
            )
            .bg(Tokens::input().opacity(0.3))
            .text_xs()
            .w_full()
    }

    fn page_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        if let Some(notice) = self.remote_content_notice(cx) {
            return notice;
        }
        match self.page {
            Page::Overview => self.overview(window, cx).into_any_element(),
            Page::Resources | Page::ClusterOverview => {
                self.resources(window, cx).into_any_element()
            }
            Page::Incidents => self.incidents_page(window, cx).into_any_element(),
            Page::PortForwards => self.port_forwards_page(cx).into_any_element(),
            Page::Rbac => self.rbac_page(window, cx).into_any_element(),
            Page::Settings => self.settings_page(cx).into_any_element(),
            Page::GitOps => self.gitops_page_view(window, cx),
            Page::Helm => self.helm_page_view(window, cx),
            Page::Namespaces => self.namespace_list_page(cx),
            Page::Fleet => self.fleet_page(window, cx),
            Page::Manifests => self.manifest_projects_page(window, cx),
        }
    }
}

#[cfg(feature = "frame-profile")]
impl Inspector {
    pub fn frame_scroll_profile(&self) -> serde_json::Value {
        match &self.detail {
            Detail::Ready(detail) => serde_json::json!({
                "offset": f32::from(detail.scroll.offset().y),
                "maximum": f32::from(detail.scroll.max_offset().y),
                "bounds": format!("{:?}", detail.scroll.bounds()),
                "events": detail.events.events().len(),
            }),
            _ => serde_json::Value::Null,
        }
    }
}
