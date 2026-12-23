//! Context and resource-scope reads, refresh, and visible resource filtering.

use super::Inspector;
use super::load_trace::{LoadKind, LoadTrace};
use super::resource_observation::{ScopeRows, union_namespaces};
use super::scope_arrivals::prepare_arrival;
use crate::backend::{Read, Scope, ScopeResult};
use crate::model::PreparedRows;
use crate::workspaces::reads::{ContextResults, Settled, settle};
use futures_util::{
    FutureExt, StreamExt,
    future::{BoxFuture, Shared},
    stream::FuturesUnordered,
};
use gpui_kit::component::select::SearchableVec;
use gpui_kit::{BackgroundExecutor, Context, SharedString, Window};
use kubecove_lib::models::{AppError, ResourceSummary};
use std::{rc::Rc, time::Instant};

/// One context's read, shareable while in flight with the Overview's read.
type ReadResult = (Instant, Result<ScopeResult, AppError>);
type SharedRead = Shared<BoxFuture<'static, ReadResult>>;

fn started_read(read: Read<ScopeResult>, started: Instant) -> BoxFuture<'static, ReadResult> {
    read.map(move |result| (started, result)).boxed()
}

/// Which of a context's two reads answered.
#[derive(PartialEq, Eq)]
enum Stage {
    Builtin,
    Custom,
}

/// `read`'s result, named after its stage and context.
async fn arrive(
    stage: Stage,
    context: String,
    read: SharedRead,
) -> (Stage, String, Instant, Result<ScopeResult, AppError>) {
    let (started, result) = read.await;
    (stage, context, started, result)
}

/// Prepares the rows of every context that answered on the background
/// executor, in context rank order, so applying the read on the UI thread
/// only swaps them in. Keeps the result of every context for installation.
async fn prepare_off_thread(
    executor: &BackgroundExecutor,
    contexts: Vec<String>,
    mut results: ContextResults<ScopeResult>,
) -> ScopeRows {
    if !results.is_empty() && results.iter().all(|(_, result)| result.is_err()) {
        return ScopeRows {
            results,
            rows: PreparedRows::default(),
        };
    }
    // Results come in plan order, so the rows come in context rank order.
    // Joining them copies every row, so it runs with the preparation.
    let (results, rows) = executor
        .spawn(async move {
            let mut resources = Vec::new();
            for (_, result) in &mut results {
                if let Ok(result) = result {
                    resources.append(&mut result.resources);
                }
            }
            let rows = PreparedRows::with_inherited_owners(resources, &contexts);
            (results, rows)
        })
        .await;
    ScopeRows { results, rows }
}

/// The builtin and custom reads of every workspace context, shareable while in
/// flight. Dropping every clone cancels the reads, as dropping one owned read did.
#[derive(Clone)]
pub(super) struct SharedScopeReads {
    /// The contexts read, in rank order.
    pub(super) contexts: Vec<String>,
    /// Each context's built-in read, in rank order.
    builtin: Vec<(String, SharedRead)>,
    /// The custom-kind read of each context that has one.
    custom: Vec<(String, SharedRead)>,
}

/// The reads of `reads`, each settled as one, in order.
fn settle_shared(reads: &[(String, SharedRead)]) -> Settled<ScopeResult> {
    settle(
        reads
            .iter()
            .map(|(context, read)| {
                (
                    context.clone(),
                    read.clone().map(|(_, result)| result).boxed(),
                )
            })
            .collect(),
    )
}

impl SharedScopeReads {
    /// The Overview's read of these contexts: each context's built-ins, then
    /// its custom kinds, merged as the backend's combined read merges them,
    /// then the contexts merged as the Overview's own read merges them.
    pub(super) fn overview_read(&self) -> Read<ScopeResult> {
        let builtin = settle_shared(&self.builtin);
        let custom = (!self.custom.is_empty()).then(|| settle_shared(&self.custom));
        Box::pin(async move {
            let mut results = builtin.await;
            if let Some(custom) = custom {
                for (context, custom) in custom.await {
                    let Some((_, slot)) = results.iter_mut().find(|(other, _)| *other == context)
                    else {
                        continue;
                    };
                    let Ok(result) = slot else {
                        continue;
                    };
                    match custom {
                        Ok(custom) => {
                            result.resources.extend(custom.resources);
                            result.warnings.extend(custom.warnings);
                            result.listed.extend(custom.listed);
                        }
                        // The backend's combined read fails with its custom kinds.
                        Err(error) => *slot = Err(error),
                    }
                }
            }
            crate::workspaces::reads::merge(results)
        })
    }
}

impl Inspector {
    pub(super) fn load_contexts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.context_task.take();
        self.observation.loading_contexts();
        let generation = self.launcher.kubeconfig.generation();
        let task = self.read_kubeconfig_contexts(
            false,
            window,
            cx,
            move |this, result, _source_error, window, cx| {
                // A source saved while this read ran makes its contexts stale, so read again.
                if this.launcher.kubeconfig.generation() != generation {
                    this.load_contexts(window, cx);
                    return;
                }
                match result {
                    Ok(contexts) if contexts.is_empty() => this.observation.context_error(
                        "No Kubernetes contexts found. Configure KUBECONFIG and retry.".into(),
                    ),
                    Ok(contexts) => {
                        this.launcher.context_choices = contexts
                            .iter()
                            .map(|context| (context.name.clone(), context.is_current))
                            .collect();
                        // As the web's ClusterSelector shows the open workspace's
                        // context, the kubeconfig's current context only fills an
                        // empty choice and never moves an open workspace.
                        let selected = this.effective_context().unwrap_or_else(|| {
                            contexts
                                .iter()
                                .find(|context| context.is_current)
                                .unwrap_or(&contexts[0])
                                .name
                                .clone()
                        });
                        this.set_context_picker(contexts, &selected, window, cx);
                        this.scope.context = selected;
                        if this.workspace_open() {
                            this.load_scope(false, window, cx);
                        }
                    }
                    Err(error) => this.observation.context_error(error.message),
                }
                cx.notify();
            },
        );
        self.context_task = Some(task);
    }

    /// Lists `contexts` in the header's context picker with `selected` chosen.
    pub(super) fn set_context_picker(
        &mut self,
        contexts: Vec<kubecove_lib::models::ClusterContext>,
        selected: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.context_picker.update(cx, |state, cx| {
            state.set_items(
                SearchableVec::new(
                    contexts
                        .into_iter()
                        .map(|context| SharedString::from(context.name))
                        .collect::<Vec<_>>(),
                ),
                window,
                cx,
            );
            state.set_selected_value(&SharedString::from(selected.to_owned()), window, cx);
        });
    }

    pub(super) fn load_scope(
        &mut self,
        refresh: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.scope_trace = Some(LoadTrace::start(
            LoadKind::Scope,
            &self.scope.context,
            self.scope.namespace.as_deref(),
        ));
        self.reset_rbac_target_scope(window, cx);
        self.reset_preset_scope();
        self.observation.reset_scope();
        self.sync_page_reads(cx);
        self.kind_selection.reads.clear();
        self.live.reset_scope();
        let contexts = self.resource_contexts();
        self.observed
            .set_scope(format!("{contexts:?} {:?}", self.scope.namespace));
        self.discover_kinds(contexts.clone(), cx);
        self.close_detail(cx);
        self.request = Rc::new(());
        let request = self.request.clone();
        let starts = self.read_watch_starts(&contexts, cx);
        // Shared, so the Overview's read of the same contexts joins this request instead of issuing another.
        let reads = self.scope_reads(&contexts, starts, refresh, cx);
        self.load_workspace_overview(refresh, Some(reads.clone()), cx);
        // As the web's keepPreviousData does, rows of the same contexts stay
        // visible until each context's new read answers.
        let kept = self.observation.prepare_scope(
            &contexts,
            self.scope.namespace.clone(),
            self.named_views.active.is_some(),
        );
        if !kept {
            self.namespaces.clear();
            self.warnings.clear();
        }
        self.filter(cx);
        let SharedScopeReads {
            builtin,
            mut custom,
            ..
        } = reads;
        let custom_contexts: Vec<String> =
            custom.iter().map(|(context, _)| context.clone()).collect();
        let plan = contexts.clone();
        // One task, so dropping it (a newer scope or refresh) cancels every read.
        let task = cx.spawn_in(window, async move |this, cx| {
            let mut arrivals: FuturesUnordered<_> = builtin
                .into_iter()
                .map(|(context, read)| arrive(Stage::Builtin, context, read))
                .collect();
            while let Some((stage, context, scope_started, result)) = arrivals.next().await {
                if stage == Stage::Custom {
                    if this
                        .update(cx, |this, cx| {
                            this.apply_custom_arrival(&request, &context, result, scope_started, cx)
                        })
                        .is_err()
                    {
                        return;
                    }
                    continue;
                }
                let Ok(Some(rows)) =
                    this.update(cx, |this, _| this.begin_arrival(&request, &context))
                else {
                    return;
                };
                let succeeded = result.is_ok();
                let (result, rows) =
                    prepare_arrival(cx.background_executor(), plan.clone(), rows, result).await;
                let applied = this.update(cx, |this, cx| {
                    this.apply_arrival(&request, &context, result, rows, scope_started, cx)
                });
                if !matches!(applied, Ok(true)) {
                    return;
                }
                // A context's custom kinds apply after its built-ins have rendered.
                if succeeded
                    && let Some(index) = custom.iter().position(|(other, _)| *other == context)
                {
                    let (context, read) = custom.swap_remove(index);
                    arrivals.push(arrive(Stage::Custom, context, read));
                }
            }
        });
        self.observation
            .start(contexts, &custom_contexts, kept, task);
        // The map loads on its own, like the web's topology query, so a
        // topology failure leaves the table usable.
        self.load_metrics(window, cx);
        self.load_topology(cx);
        self.load_inventory(refresh, cx);
        self.load_page(cx);
        cx.notify();
    }

    pub(super) fn set_map_mode(
        &mut self,
        network: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.map.network == network {
            return;
        }
        self.map.network = network;
        self.load_topology(cx);
    }

    pub(super) fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let _span = crate::frame_profile::scope("scope", "refresh_start");
        if self.scope.context.is_empty() {
            self.load_contexts(window, cx)
        } else {
            self.live.refresh_error = None;
            self.scope_trace = Some(LoadTrace::start(
                LoadKind::Scope,
                &self.scope.context,
                self.scope.namespace.as_deref(),
            ));
            let contexts = self.resource_contexts();
            let scope_started = Instant::now();
            let read = self.refresh_reads(&contexts, cx);
            let request = self.request.clone();
            let task = cx.spawn_in(window, async move |this, cx| {
                let result =
                    prepare_off_thread(cx.background_executor(), contexts, read.await).await;
                let _ = this.update(cx, |this, cx| {
                    if !Rc::ptr_eq(&this.request, &request) {
                        return;
                    }
                    let apply_started = Instant::now();
                    match this.observation.install_refresh(result, scope_started) {
                        Ok(applied) => {
                            this.supersede_kind_errors(&applied.listed, scope_started);
                            // The normal refresh lists only workspace defaults, so retry
                            // selected optional kinds even after an earlier permission failure.
                            this.read_optional_kinds(true, cx);
                            this.namespaces = if applied.kept.is_empty() {
                                applied.namespaces
                            } else {
                                union_namespaces(applied.namespaces, &this.namespaces)
                            };
                            this.warnings = this.scope_warnings(applied.warnings);
                            this.filter(cx);
                        }
                        Err(error) => this.live.refresh_error = Some(error),
                    }
                    cx.notify();
                    this.note_apply(LoadKind::Scope, apply_started.elapsed(), true);
                });
            });
            self.observation.start_refresh(task);
            self.refresh_topology(cx);
            self.load_inventory(true, cx);
            self.load_page(cx);
        }
        cx.notify();
    }

    pub(super) fn filter(&mut self, cx: &mut Context<Self>) {
        self.row_index.invalidate_filters();
        let _span = crate::frame_profile::scope("scope", "filter");
        self.update_saved_overview();
        self.filter_search(cx);
    }

    pub(super) fn filter_search(&mut self, cx: &mut Context<Self>) {
        self.filter_rows(cx);
        // The page render rebuilds the map once per frame, so several filters
        // before a frame, or one before a new topology replaces the old, cost one.
        self.map.links_stale = true;
        cx.notify();
    }

    /// The resource scope read of every context in two stages: built-ins
    /// first, then custom kinds. Every context starts at once: each one is its
    /// own API server, and the backend already bounds the lists within one.
    /// A context's built-ins list after its entry in `starts` settles, the
    /// start versions of their watches (`live_start.rs`).
    /// A focused GitOps application keeps its single application read.
    fn scope_reads(
        &self,
        contexts: &[String],
        starts: Vec<Option<BoxFuture<'static, ()>>>,
        refresh: bool,
        cx: &Context<Self>,
    ) -> SharedScopeReads {
        if self.focused_application().is_some() {
            let started = Instant::now();
            let read = self.application_resources_read(refresh, cx);
            let read = self.timings.measure("list_resource_scope", read);
            return SharedScopeReads {
                contexts: contexts.to_vec(),
                builtin: vec![(
                    self.scope.context.clone(),
                    started_read(read, started).shared(),
                )],
                custom: Vec::new(),
            };
        }
        if self.view_outside_workspace() {
            let started = Instant::now();
            let names = contexts.iter().map(|context| {
                let read = started_read(self.namespace_names_read(context, cx), started);
                (context.clone(), read.shared())
            });
            return SharedScopeReads {
                contexts: contexts.to_vec(),
                builtin: names.collect(),
                custom: Vec::new(),
            };
        }
        let mut builtin = Vec::with_capacity(contexts.len());
        let mut custom = Vec::new();
        for (context, start) in contexts.iter().zip(starts) {
            let scope = Scope {
                context: context.clone(),
                namespace: self.scope.namespace.clone(),
            };
            let custom_started = Instant::now();
            if let Some(first) = self.backend.scope_custom_resources(scope.clone()) {
                let backend = self.backend.clone();
                let scope = scope.clone();
                let mut first = Some(first);
                let read = crate::read_retry::read(cx.background_executor().clone(), move || {
                    first.take().unwrap_or_else(|| {
                        backend
                            .scope_custom_resources(scope.clone())
                            .expect("custom read remains available")
                    })
                });
                custom.push((context.clone(), started_read(read, custom_started).shared()));
            }
            let backend = self.backend.clone();
            let mut refresh = refresh;
            let executor = cx.background_executor().clone();
            let timings = self.timings.clone();
            let list = move || {
                let started = Instant::now();
                let read = crate::read_retry::read(executor, move || {
                    backend.scope_builtin_resources(scope.clone(), std::mem::take(&mut refresh))
                });
                started_read(timings.measure("list_resource_scope", read), started)
            };
            let read: BoxFuture<'static, ReadResult> = match start {
                Some(start) => Box::pin(async move {
                    start.await;
                    list().await
                }),
                None => list(),
            };
            builtin.push((context.clone(), read.shared()));
        }
        SharedScopeReads {
            contexts: contexts.to_vec(),
            builtin,
            custom,
        }
    }

    /// The live menu's refresh of every context: built-ins and custom kinds in
    /// one read per context. A focused GitOps application keeps its single read.
    fn refresh_reads(&self, contexts: &[String], cx: &Context<Self>) -> Settled<ScopeResult> {
        if self.focused_application().is_some() {
            let read = self.application_resources_read(true, cx);
            let read = self.timings.measure("list_resource_scope", read);
            return settle(vec![(self.scope.context.clone(), read)]);
        }
        if self.view_outside_workspace() {
            let names = contexts
                .iter()
                .map(|context| (context.clone(), self.namespace_names_read(context, cx)));
            return settle(names.collect());
        }
        let reads = contexts
            .iter()
            .map(|context| {
                let backend = self.backend.clone();
                let scope = Scope {
                    context: context.clone(),
                    namespace: self.scope.namespace.clone(),
                };
                let mut refresh = true;
                let read = crate::read_retry::read(cx.background_executor().clone(), move || {
                    backend.resources(scope.clone(), std::mem::take(&mut refresh))
                });
                (
                    context.clone(),
                    self.timings.measure("list_resource_scope", read),
                )
            })
            .collect();
        settle(reads)
    }

    /// Rows in the saved workspace kinds, which the overview summarizes.
    pub(super) fn workspace_rows(&self) -> impl Iterator<Item = &ResourceSummary> {
        self.workspace_read
            .as_ref()
            .map_or(&self.observation.rows()[..], |state| state.rows.as_slice())
            .iter()
            .filter(|row| {
                self.launcher
                    .overview_kind(&row.kind, row.api_version.as_deref())
                    && self.launcher.in_scope(row)
            })
    }

    /// Kinds in the resource scope: the page's kinds plus custom kinds present.
    pub(super) fn scope_kinds(&self) -> Vec<String> {
        let mut kinds: Vec<String> = self
            .base_kinds()
            .iter()
            .map(|kind| (*kind).to_owned())
            .collect();
        if let Some(chosen) = &self.kind_selection.chosen {
            for (key, label, _) in self.available_kind_keys() {
                if chosen.contains(&key) && !kinds.contains(&label) {
                    kinds.push(label);
                }
            }
        }
        if !self.persisted.preferences.show_custom_resources {
            return kinds;
        }
        for kind in self.observation.rows().custom_kinds() {
            if !kinds.iter().any(|listed| listed == kind) {
                kinds.push(kind.to_owned());
            }
        }
        for kind in self.live.kinds() {
            if !kinds.contains(&kind.kind) {
                kinds.push(kind.kind.clone());
            }
        }
        kinds
    }
}
