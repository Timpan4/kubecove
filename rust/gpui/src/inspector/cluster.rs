//! Cluster Overview: the resource browser over the cluster-scoped kinds that
//! the web opens for the `clusterOverview` sidebar section (`resolveTreeScope`
//! in `src/lib/tree-nav.ts`). Like `resourceBrowserAvailableKinds` in
//! `workspaceShellModel.ts`, present custom resource kinds join the scope.

use super::{Inspector, Load, Page};
use crate::backend::{CLUSTER_KINDS, ScopeResult};
use crate::model::PreparedRows;
use gpui_kit::{Context, Task, Window};
use kubecove_lib::models::{AppError, WatchResourceKey};
use std::time::Instant;

#[derive(Default)]
pub(super) struct ClusterState {
    /// The context `rows` belong to.
    context: String,
    /// `None` until the page first opens for `context`.
    load: Option<Load>,
    pub(super) rows: PreparedRows,
    /// The list version of each kind in `rows`, by `watch_id` in `context`.
    pub(super) versions: crate::backend::ListVersions,
    warnings: Vec<String>,
    task: Option<Task<()>>,
}

impl Inspector {
    pub(super) fn open_cluster_overview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.page == Page::ClusterOverview {
            return;
        }
        self.navigate_or_defer(window, cx, Self::show_cluster_overview);
    }

    fn show_cluster_overview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_detail(cx);
        self.leave_named_view(window, cx);
        // A search for workloads would hide every cluster object. The web clears it too.
        self.search
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.set_page(Page::ClusterOverview);
        self.table_page = 0;
        // The palette and section links arrive without `select_namespace`, so
        // a kind or custom-kind selection from Resources would filter out the
        // cluster kinds. A sidebar kind row sets its kinds after this call.
        self.sidebar_tree.selected = None;
        self.kind_selection.chosen = None;
        self.live.selected = None;
        self.live.kind_locked = false;
        // The section has no namespace; the web scope falls back to the
        // workspace namespaces, which are all namespaces here.
        self.scope.namespace = None;
        if !self.reads_cover_choice() {
            self.load_scope(false, window, cx);
        } else {
            self.load_cluster(false, cx);
            self.filter(cx);
        }
    }

    /// Called by `load_scope`: re-reads the inventories for a new context or
    /// a refresh. Cluster rows load for the overview or selected cluster kinds.
    pub(super) fn load_inventory(&mut self, refresh: bool, cx: &mut Context<Self>) {
        self.load_gitops(refresh, cx);
        if refresh {
            self.gitops_page.controllers.invalidate();
            self.gitops_page.deliveries.invalidate();
        }
        if self.wants_cluster_rows() {
            self.load_cluster(refresh, cx);
        }
    }

    pub(super) fn load_cluster(&mut self, mut refresh: bool, cx: &mut Context<Self>) {
        let current = self.cluster.context == self.scope.context;
        if current && !refresh && self.cluster.load.is_some() {
            return;
        }
        // Replacing the state drops, and so cancels, an older read.
        self.cluster = ClusterState {
            context: self.scope.context.clone(),
            load: Some(Load::Loading),
            ..ClusterState::default()
        };
        let backend = self.backend.clone();
        let context = self.scope.context.clone();
        let rows_context = context.clone();
        let started = Instant::now();
        let read = crate::read_retry::read(cx.background_executor().clone(), move || {
            backend.cluster_resources(context.clone(), std::mem::take(&mut refresh))
        });
        self.cluster.task = Some(cx.spawn(async move |this, cx| {
            let result = match read.await {
                Ok(mut result) => {
                    let resources = std::mem::take(&mut result.resources);
                    let rows = cx
                        .background_executor()
                        .spawn(async move {
                            PreparedRows::with_inherited_owners(
                                resources,
                                std::slice::from_ref(&rows_context),
                            )
                        })
                        .await;
                    Ok((result, rows))
                }
                Err(error) => Err(error),
            };
            let _ = this.update(cx, |this, cx| {
                this.record_unlisted_cluster_kinds(&result, started);
                match result {
                    Ok((result, rows)) => {
                        this.observation
                            .clear_listed_kind_errors(&result.listed, started);
                        this.supersede_kind_errors(&result.listed, started);
                        this.cluster.rows = rows;
                        this.cluster.versions = crate::backend::context_versions(
                            &this.cluster.context,
                            result.versions,
                        );
                        this.cluster.warnings = result.warnings;
                        this.cluster.load = Some(Load::Ready);
                    }
                    Err(error) => this.cluster.load = Some(Load::Failed(error.message)),
                }
                this.filter(cx);
            });
        }));
    }

    /// An opened view reads its cluster kinds of the selected context only here,
    /// so a kind this read did not list is reported and retried as a failed
    /// kind list is.
    fn record_unlisted_cluster_kinds(
        &mut self,
        result: &Result<(ScopeResult, PreparedRows), AppError>,
        started: Instant,
    ) {
        if self.page != Page::Resources || self.named_views.active.is_none() {
            return;
        }
        let context = self.cluster.context.clone();
        for &kind in CLUSTER_KINDS {
            let key = super::live_data::key(kind, None);
            let listed = result.as_ref().is_ok_and(|(result, _)| {
                (result.listed.iter()).any(|list| list.key.resource_kind.kind == kind)
            });
            if listed || !self.kind_selected(kind) {
                continue;
            }
            let reason = match result {
                Ok((result, _)) => (result.warnings.iter())
                    .find_map(|warning| warning.strip_prefix(kind)?.strip_prefix(": "))
                    .unwrap_or("The list failed."),
                Err(error) => &error.message,
            };
            let message = format!("{kind} in {context}, all namespaces: {reason}");
            self.observation
                .record_kind_error(&context, &key, message, started);
        }
    }

    /// Kinds the page lists before present custom kinds are added.
    pub(super) fn base_kinds(&self) -> &'static [&'static str] {
        if self.page == Page::ClusterOverview {
            CLUSTER_KINDS
        } else if self.application_workspace_name().is_some() {
            crate::backend::APPLICATION_KINDS
        } else {
            crate::model::WORKSPACE_KINDS
        }
    }

    /// Cluster rows join the filter source when the selected scope needs them.
    pub(super) fn cluster_rows(&self) -> Option<&PreparedRows> {
        self.wants_cluster_rows().then_some(&self.cluster.rows)
    }

    /// Whether a cluster-row read is still loading, so a cluster kind's watch
    /// waits for the version of the rows it will show.
    pub(super) fn cluster_loading(&self) -> bool {
        matches!(self.cluster.load, Some(Load::Loading))
    }

    /// Whether the cluster read's rows show `key` in `context`: a cluster kind
    /// in the context that read covers, wherever its rows join the view. Watch
    /// patches for it go to those rows, so the kind never shows twice.
    pub(super) fn cluster_source(&self, context: &str, key: &WatchResourceKey) -> bool {
        CLUSTER_KINDS.contains(&key.resource_kind.kind.as_str())
            && self.wants_cluster_rows()
            && context == self.scope.context
            && self.cluster.context == context
    }

    pub(super) fn wants_cluster_rows(&self) -> bool {
        self.page == Page::ClusterOverview
            || (!self.view_outside_workspace()
                && self
                    .kind_selection
                    .chosen
                    .as_ref()
                    .is_some_and(|chosen| CLUSTER_KINDS.iter().any(|kind| chosen.contains(*kind))))
    }

    /// The resource browser's load state: the workspace read, then the
    /// cluster read on the Cluster Overview.
    pub(super) fn page_load(&self) -> &Load {
        match (self.observation.status(), &self.cluster.load) {
            (Load::Ready, Some(load)) if self.page == Page::ClusterOverview => load,
            (load, _) => load,
        }
    }

    pub(super) fn page_warnings(&self) -> impl Iterator<Item = &String> {
        let cluster: &[String] = if self.page == Page::ClusterOverview {
            &self.cluster.warnings
        } else {
            &[]
        };
        self.warnings.iter().chain(cluster)
    }
}
