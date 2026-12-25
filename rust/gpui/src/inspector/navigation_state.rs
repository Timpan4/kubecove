//! Session-only navigation memory for open workspaces. Leaving a workspace keeps
//! its page, sidebar node, kind, namespace, expanded sidebar branches and the
//! open resource detail with its tab, and returning restores them. The table,
//! toolbar and panel state in `Browser` comes back only when the sidebar selects
//! no single kind, and the health and owner filters follow the same rule, as the
//! web does (`fixedResourceKindScope`). Nothing here reaches preferences or disk,
//! so an app restart starts from the default view.

use super::detail::{Detail, DetailTab};
use super::helm_page::HelmTarget;
use super::read_scope::ChosenScope;
use super::resource_filters::HealthFilter;
use super::{Inspector, Load, Page};
use crate::table_sort::Sort;
use gpui_kit::{Context, Window};
use kubecove_lib::models::{DiscoveredResourceKind, ResourceSummary};
use std::collections::{HashMap, HashSet};

/// The workspace picker is independent of the current sidebar or Application scope.
#[derive(Clone)]
pub(super) enum PickerSelection {
    All,
    Only(HashSet<String>),
}

/// The resource browser state the web keeps as `PathStateResourceBrowserState`.
#[derive(Clone)]
struct Browser {
    search: String,
    namespaces: Vec<String>,
    contexts: Vec<String>,
    sort: Sort,
    page: usize,
    collapsed: HashSet<String>,
    /// The effective map and table panel states, so an unset map preference
    /// restores as the value the user saw.
    map_open: bool,
    table_open: bool,
    network: bool,
}

#[derive(Clone)]
struct Snapshot {
    context: String,
    page: Page,
    browser: Browser,
    /// The expanded sidebar branches, as `expandedSections` on the web.
    sidebar_open: HashSet<String>,
    namespace: Option<String>,
    kinds: Option<HashSet<String>>,
    picker: Option<PickerSelection>,
    /// Whether the sidebar selected one kind. The web keeps the browser state,
    /// health and GitOps filters out of such a restore (`fixedResourceKindScope`).
    kind_node: bool,
    /// The opened named view, whose filters `browser` holds.
    named_view: Option<super::named_views::Opened>,
    health: HealthFilter,
    gitops_owner: Option<String>,
    /// The ownership filter a resource shortcut set, which applies only in its workspace.
    shortcut_owner: Option<(u64, String, String)>,
    /// The sidebar row path, as `WorkspaceNavigationState.selectedNode` on the web.
    sidebar_node: Option<String>,
    /// The custom kind a namespace's Custom Resources row selected, and whether
    /// the kind is locked to that row.
    custom_kind: Option<DiscoveredResourceKind>,
    custom_kind_locked: bool,
    detail: Option<(ResourceSummary, DetailTab)>,
    /// The Helm release to reopen, whose context the Helm page reads, as the
    /// web restores `targetHelmRelease` and `helmContext` from path state.
    helm: Option<HelmTarget>,
    /// The GitOps node, as `selectedNode` on the web.
    gitops: crate::gitops_surface::Focus,
    /// Whether the Helm page had "Install chart" open.
    helm_install: bool,
}

#[derive(Default)]
pub(super) struct Memory {
    workspaces: HashMap<u64, Snapshot>,
    /// The detail to reopen once the restored scope read has settled.
    pending_detail: Option<(ResourceSummary, DetailTab)>,
}

impl Memory {
    pub(super) fn forget(&mut self, id: u64) {
        self.workspaces.remove(&id);
    }
}

/// Custom resources of two API groups can share a kind, namespace and name, so
/// two known API versions must match. A summary that omits it still matches.
pub(super) fn same_resource(row: &ResourceSummary, target: &ResourceSummary) -> bool {
    let api_version = match (&row.api_version, &target.api_version) {
        (Some(row), Some(target)) => row == target,
        _ => true,
    };
    row.cluster == target.cluster
        && row.kind == target.kind
        && api_version
        && row.namespace == target.namespace
        && row.name == target.name
}

impl Inspector {
    pub(super) fn workspace_kind_picker(&self) -> bool {
        self.page == Page::Resources
            && self.sidebar_tree.selected.is_none()
            && self.palette.kind.is_none()
            && self.live.selected.is_none()
            && self.gitops_page.workspace.is_none()
    }

    pub(super) fn restore_picker_kinds(&mut self) {
        self.kind_selection.chosen = match &self.kind_selection.picker {
            None => None,
            Some(PickerSelection::Only(kinds)) => Some(kinds.clone()),
            Some(PickerSelection::All) => Some(
                self.available_kind_keys()
                    .into_iter()
                    .map(|(key, _, _)| key)
                    .collect(),
            ),
        };
    }

    pub(super) fn remember_picker_kinds(&mut self) {
        if self.workspace_kind_picker() {
            // Empty is local to this browser. Navigation resumes workspace defaults.
            self.kind_selection.picker = self
                .kind_selection
                .chosen
                .as_ref()
                .filter(|kinds| !kinds.is_empty())
                .cloned()
                .map(PickerSelection::Only);
        }
    }

    pub(super) fn follow_picker_discovery(&mut self, cx: &mut Context<Self>) {
        if self.workspace_kind_picker()
            && matches!(self.kind_selection.picker, Some(PickerSelection::All))
        {
            self.restore_picker_kinds();
            self.filter(cx);
        }
    }

    /// Whether the sidebar row selects one kind, as the web's
    /// `selectedNode.type === "kind"`: a built-in kind row, whose path ends in
    /// its kind, or a custom kind row, which locks `live`. Category rows such as
    /// Workloads also set `kind_selection.chosen` but keep the browser state.
    fn sidebar_kind_node(&self) -> bool {
        let kind_row = self
            .sidebar_tree
            .selected
            .as_deref()
            .and_then(|path| path.rsplit('/').next())
            .is_some_and(|leaf| {
                super::sidebar_tree::GROUPS
                    .iter()
                    .any(|(_, kinds)| kinds.contains(&leaf))
            });
        matches!(self.page, Page::Resources | Page::ClusterOverview)
            && self.sidebar_tree.selected.is_some()
            && (self.live.kind_locked || (kind_row && self.kind_selection.chosen.is_some()))
    }

    /// Records the active workspace before another workspace replaces it.
    pub(super) fn remember_workspace(&mut self, cx: &mut Context<Self>) {
        // The temporary context must never overwrite the saved workspace's path.
        if self.launcher.context_override.is_some() {
            return;
        }
        let Some(id) = self.launcher.active else {
            return;
        };
        let detail = match &self.detail {
            Detail::Ready(detail) => Some((detail.data.summary.clone(), detail.tab)),
            Detail::Loading(loading) => Some((
                loading.resource.clone(),
                loading.tab.unwrap_or(DetailTab::Details),
            )),
            Detail::Closed | Detail::Failed(_) => None,
        };
        let browser = Browser {
            search: self.search.read(cx).value().to_string(),
            namespaces: self.filters.namespaces.clone(),
            contexts: self.filters.contexts.clone(),
            sort: self.table_sort.clone(),
            page: self.table_page,
            collapsed: self.collapsed_groups.clone(),
            map_open: self.map_is_open(),
            table_open: self.table_open,
            network: self.map.network,
        };
        let snapshot = Snapshot {
            context: self.scope.context.clone(),
            page: self.page,
            browser,
            sidebar_open: self.sidebar_tree.open.clone(),
            namespace: self.scope.namespace.clone(),
            kinds: self.kind_selection.chosen.clone(),
            picker: self.kind_selection.picker.clone(),
            kind_node: self.sidebar_kind_node(),
            named_view: self.named_views.active.clone(),
            health: self.filters.health,
            gitops_owner: self.filters.gitops_owner.clone(),
            shortcut_owner: self.shortcut_owner.clone(),
            sidebar_node: self.sidebar_tree.selected.clone(),
            custom_kind: self.live.selected.clone(),
            custom_kind_locked: self.live.kind_locked,
            detail,
            helm: self.helm_page.remembered_target(),
            gitops: self.gitops_page.focus,
            helm_install: self.helm_operations.installing(),
        };
        self.navigation.workspaces.insert(id, snapshot);
    }

    /// Applies the workspace's remembered page and filters before its scope loads.
    /// A temporary context starts in Resources, as the web's changeCluster intent does.
    /// A newly opened workspace starts on Overview.
    pub(super) fn restore_workspace_memory(
        &mut self,
        id: u64,
        context: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let saved = self
            .navigation
            .workspaces
            .get(&id)
            .filter(|saved| saved.context == context)
            .cloned();
        let initial_page = if self.launcher.context_override.is_some() {
            Page::Resources
        } else {
            Page::Overview
        };
        self.page = saved.as_ref().map_or(initial_page, |saved| saved.page);
        // The Helm context and release are this workspace's own, never the previous workspace's.
        self.helm_page
            .restore(saved.as_ref().and_then(|saved| saved.helm.clone()));
        self.gitops_page.focus = saved.as_ref().map_or_default(|saved| saved.gitops);
        self.helm_operations
            .restore(saved.as_ref().is_some_and(|saved| saved.helm_install));
        self.scope = ChosenScope {
            context: context.to_owned(),
            namespace: saved.as_ref().and_then(|saved| saved.namespace.clone()),
        };
        self.gitops_page.workspace = None;
        self.kind_selection.picker = saved.as_ref().and_then(|saved| saved.picker.clone());
        // A single-kind sidebar node restores none of the browser state, as the
        // web's `kindScopeLocked` drops its path state.
        let restored = saved.as_ref().filter(|saved| !saved.kind_node);
        self.filters.health = restored.map_or(HealthFilter::All, |saved| saved.health);
        self.filters.gitops_owner = restored.and_then(|saved| saved.gitops_owner.clone());
        self.shortcut_owner = restored.and_then(|saved| saved.shortcut_owner.clone());
        self.named_views.active = restored.and_then(|saved| saved.named_view.clone());
        let browser = restored.map(|saved| saved.browser.clone());
        self.sidebar_tree.selected = saved.as_ref().and_then(|saved| saved.sidebar_node.clone());
        self.live.selected = saved.as_ref().and_then(|saved| saved.custom_kind.clone());
        self.live.kind_locked = saved.as_ref().is_some_and(|saved| saved.custom_kind_locked);
        if self.workspace_kind_picker() {
            self.restore_picker_kinds();
        } else {
            self.kind_selection.chosen = saved.as_ref().and_then(|saved| saved.kinds.clone());
        }
        self.sidebar_tree.open = saved
            .as_ref()
            .map_or_default(|saved| saved.sidebar_open.clone());
        let search = browser
            .as_ref()
            .map_or_else(String::new, |b| b.search.clone());
        self.search
            .update(cx, |input, cx| input.set_value(search, window, cx));
        self.filters.namespaces = browser
            .as_ref()
            .map_or_else(Vec::new, |b| b.namespaces.clone());
        if self.named_views.active.is_some() {
            // The workspace's namespaces can have changed since the view was left.
            self.scope_named_view(self.selected_namespaces());
        }
        self.filters.contexts = browser
            .as_ref()
            .map_or_else(Vec::new, |b| b.contexts.clone());
        self.table_sort = browser
            .as_ref()
            .map_or_else(Sort::default, |b| b.sort.clone());
        self.table_page = browser.as_ref().map_or(0, |b| b.page);
        self.collapsed_groups = browser
            .as_ref()
            .map_or_else(HashSet::new, |b| b.collapsed.clone());
        self.map_open = browser.as_ref().map(|b| b.map_open);
        self.table_open = browser.as_ref().is_none_or(|b| b.table_open);
        self.map.network = browser.as_ref().is_some_and(|b| b.network);
        self.navigation.pending_detail = saved.and_then(|saved| saved.detail);
    }

    /// Reopens the remembered detail after its restored scope read settles.
    /// The remembered detail is dropped when the resource is no longer listed,
    /// when the read failed, or when the restored page does not list resources.
    pub(super) fn restore_remembered_detail(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((target, _)) = &self.navigation.pending_detail else {
            return;
        };
        if !matches!(self.page, Page::Resources | Page::ClusterOverview)
            || !matches!(self.detail, Detail::Closed)
        {
            self.navigation.pending_detail = None;
            return;
        }
        // The custom list can still be in flight after built-ins settle and
        // before any kind patch is queued. Only wait for the target's context.
        if self.kind_selection.restoring(&target.kind)
            || self.observation.pending_kind(target)
            || (target.dynamic == Some(true) && self.observation.custom_loading(&target.cluster))
            || self.observation.loading()
            || matches!(*self.observation.status(), Load::Loading)
            || (self.wants_cluster_rows() && self.cluster_loading())
        {
            return;
        }
        let Some((target, tab)) = self.navigation.pending_detail.take() else {
            return;
        };
        let listed = self
            .visible
            .iter()
            .find(|row| same_resource(row, &target))
            .cloned();
        if let Some(row) = listed {
            let opened = self.opened_from(&row);
            self.load_closed_detail(row, Some(tab), opened, window, cx);
        }
    }
}
