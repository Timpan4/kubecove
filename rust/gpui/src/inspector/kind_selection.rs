//! Sidebar discovery search and resource-kind checkbox scope.
use super::navigation_state::PickerSelection;
use super::{Inspector, live_data};
use crate::focus_reveal::RevealFocusExt as _;
use crate::targets::TestSupportExt;
use crate::{theme::Tokens, ui};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, SharedString, Subscription, Window, div,
    prelude::*, px,
};
use kubecove_lib::commands::MAX_LIST_CONCURRENCY;
use kubecove_lib::models::{DiscoveredResourceKind, WatchResourceKey};
use std::collections::{BTreeMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::Semaphore;

const SEARCH_PLACEHOLDER: &str = "Search custom resources";
/// The component's horizontal padding at its default size.
const SEARCH_PADDING: f32 = 10.;

pub(super) struct KindSelection {
    pub sidebar: Entity<InputState>,
    pub search: Entity<InputState>,
    pub chosen: Option<HashSet<String>>,
    pub picker: Option<PickerSelection>,
    pub reads: std::collections::HashMap<String, KindRead>,
    /// The lists that every checked kind may read at once, all kinds together.
    lists: Arc<Semaphore>,
    /// The API of each custom kind that an earlier catalog had, by `identity`.
    pub described: BTreeMap<String, DiscoveredResourceKind>,
    _subscriptions: Vec<Subscription>,
}

/// A newly checked kind's list read in every watched context. Its watches wait
/// until the rows land, so they start at their version.
pub(super) struct KindRead {
    /// The `watch_id` of the kind in each context and namespace read.
    ids: Vec<String>,
    started: Instant,
    superseded_errors: HashSet<String>,
    loading: bool,
    _task: gpui_kit::Task<()>,
}

impl KindSelection {
    pub(super) fn restoring(&self, kind: &str) -> bool {
        self.reads.get(kind).is_some_and(|read| read.loading)
    }

    /// Whether a checked kind's rows for the watch `id` are still loading.
    pub(super) fn loading(&self, id: &str) -> bool {
        self.reads.values().any(|read| {
            read.loading
                && read.ids.iter().any(|other| other == id)
                && !read.superseded_errors.contains(id)
        })
    }

    /// Whether any checked kind's rows are still loading.
    pub(super) fn any_loading(&self) -> bool {
        self.reads.values().any(|read| read.loading)
    }

    pub(super) fn retain_watches(&mut self, wanted: &HashSet<&str>) {
        self.reads.retain(|_, read| {
            read.ids.retain(|id| wanted.contains(id.as_str()));
            !read.ids.is_empty()
        });
    }
}

pub(super) fn identity(kind: &DiscoveredResourceKind) -> String {
    format!("{}/{}/{}", kind.api_version, kind.plural, kind.kind)
}

impl KindSelection {
    pub fn new(window: &mut Window, cx: &mut Context<Inspector>) -> Self {
        let sidebar = cx.new(|cx| InputState::new(window, cx).placeholder(SEARCH_PLACEHOLDER));
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search kinds..."));
        let subscriptions = [&sidebar, &search].map(|input| {
            cx.subscribe(input, |_, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            })
        });
        Self {
            sidebar,
            search,
            chosen: None,
            picker: None,
            reads: Default::default(),
            lists: Arc::new(Semaphore::new(MAX_LIST_CONCURRENCY)),
            described: BTreeMap::new(),
            _subscriptions: subscriptions.into(),
        }
    }
}

impl Inspector {
    /// The normal scope read omits optional built-ins such as StatefulSet.
    /// A tree selection and a restored checkbox both need an initial list before watching.
    pub(super) fn read_optional_kinds(&mut self, refresh: bool, cx: &mut Context<Self>) {
        let from_tree = self.page == super::Page::Resources
            && self.sidebar_tree.selected.is_some()
            && self.kind_selection.chosen.is_some();
        if !from_tree && !(self.workspace_kind_picker() && self.kind_selection.picker.is_some()) {
            return;
        }
        let cluster_kinds = self.lists_cluster_kinds_by_context();
        for &kind in self.picker_builtin_kinds() {
            if !crate::backend::INSPECTION_KINDS.contains(&kind)
                && (cluster_kinds || !crate::backend::CLUSTER_KINDS.contains(&kind))
                && self.kind_selected(kind)
                && self
                    .kind_selection
                    .reads
                    .get(kind)
                    .is_none_or(|read| refresh && !read.loading)
            {
                let key = live_data::key(kind, None);
                let contexts = (self.watch_contexts().iter())
                    .filter(|context| !self.cluster_source(context, &key))
                    .cloned()
                    .collect();
                self.read_kind_in(contexts, kind.to_owned(), cx);
            }
        }
    }

    /// The cluster read covers one context. A named view lists its cluster
    /// kinds in each of its other contexts.
    pub(super) fn lists_cluster_kinds_by_context(&self) -> bool {
        self.page == super::Page::Resources
            && self.named_views.active.is_some()
            && self.watch_contexts().len() > 1
    }

    pub(super) fn supersede_kind_errors(
        &mut self,
        listed: &[crate::backend::Listed],
        scope_started: Instant,
    ) {
        if listed.is_empty() || self.kind_selection.reads.is_empty() {
            return;
        }
        let covered: HashSet<_> = listed
            .iter()
            .map(|list| crate::backend::watch_id(&list.context, &list.key))
            .collect();
        // A list requested later supersedes an earlier error. Successful kind
        // reads still reconcile against the version of the rows on screen.
        for read in self.kind_selection.reads.values_mut() {
            if read.loading && read.started < scope_started {
                read.superseded_errors
                    .extend(read.ids.iter().filter(|id| covered.contains(*id)).cloned());
            }
        }
    }

    pub(super) fn custom_matches(&self, kind: &DiscoveredResourceKind, cx: &Context<Self>) -> bool {
        let query = self
            .kind_selection
            .sidebar
            .read(cx)
            .value()
            .trim()
            .to_lowercase();
        query.is_empty()
            || [&kind.kind, &kind.plural, &kind.group, &kind.api_version]
                .into_iter()
                .chain(kind.short_names.iter())
                .any(|value| value.to_lowercase().contains(&query))
    }

    pub(super) fn kind_selected(&self, key: &str) -> bool {
        let _span = crate::frame_profile::scope("kinds", "selected");
        self.kind_selection.chosen.as_ref().map_or_else(
            || {
                self.base_kinds().contains(&key)
                    || self.live.kinds().iter().any(|kind| {
                        identity(kind) == key
                            && self
                                .observation
                                .rows()
                                .has_kind(&kind.kind, &kind.api_version)
                    })
            },
            |chosen| chosen.contains(key),
        )
    }

    /// A row of a custom kind (a CRD in the catalog, or present in the scope)
    /// matches only that kind's API identity, so a built-in kind of the same
    /// name does not select it. Explicit selections resolve against the whole
    /// catalog, so a kind that had no objects at discovery shows its new rows.
    pub(super) fn selected_kind(&self, row_kind: &str, api_version: Option<&str>) -> bool {
        self.kind_selection.chosen.as_ref().is_none_or(|chosen| {
            let custom = api_version.and_then(|api| {
                self.live
                    .catalog
                    .iter()
                    .chain(self.live.kinds())
                    .find(|kind| kind.kind == row_kind && kind.api_version == api)
            });
            match custom {
                Some(kind) => chosen.contains(&identity(kind)),
                None if row_kind == "HorizontalPodAutoscaler"
                    && api_version != Some("autoscaling/v2") =>
                {
                    false
                }
                None if row_kind == "PodDisruptionBudget"
                    && api_version.is_some_and(|api| api != "policy/v1") =>
                {
                    false
                }
                None if row_kind == "ResourceQuota"
                    && api_version.is_some_and(|api| api != "v1") =>
                {
                    false
                }
                None if row_kind == "NetworkPolicy"
                    && api_version.is_some_and(|api| api != "networking.k8s.io/v1") =>
                {
                    false
                }
                None => chosen.contains(row_kind),
            }
        })
    }

    /// Each kind's id, label and watch key, without the namespaces `scoped_keys` adds.
    pub(super) fn available_kind_keys(&self) -> Vec<(String, String, WatchResourceKey)> {
        let mut keys: Vec<_> = self
            .picker_builtin_kinds()
            .iter()
            .map(|kind| {
                (
                    (*kind).to_owned(),
                    (*kind).to_owned(),
                    live_data::key(kind, None),
                )
            })
            .collect();
        if self.persisted.preferences.show_custom_resources {
            keys.extend(self.live.catalog.iter().map(|kind| {
                (
                    identity(kind),
                    kind.kind.clone(),
                    crate::backend::discovered_key(kind, None),
                )
            }));
        }
        keys
    }

    /// The labels of the kinds the page shows, for hints about kinds it did not read.
    pub(super) fn shown_kind_labels(&self) -> Vec<String> {
        if let Some(kind) = self.palette.kind {
            return vec![kind.to_owned()];
        }
        if let Some(kind) = &self.live.selected {
            return vec![kind.kind.clone()];
        }
        self.available_kind_keys()
            .into_iter()
            .filter(|(key, _, _)| self.kind_selected(key))
            .map(|(_, label, _)| label)
            .collect()
    }

    pub(super) fn picker_builtin_kinds(&self) -> &'static [&'static str] {
        crate::model::BUILTIN_KINDS
    }

    /// The available kinds the page shows before the user chooses any.
    pub(super) fn default_kind_keys(&self) -> HashSet<String> {
        self.available_kind_keys()
            .into_iter()
            .filter(|(key, _, _)| self.kind_selected(key))
            .map(|(key, _, _)| key)
            .collect()
    }

    pub(super) fn toggle_kind(&mut self, key: String, cx: &mut Context<Self>) {
        let _span = crate::frame_profile::scope("kinds", "toggle");
        let previously_chosen = self.kind_selection.chosen.take();
        let chosen = previously_chosen.unwrap_or_else(|| self.default_kind_keys());
        let chosen = self.kind_selection.chosen.insert(chosen);
        if !chosen.remove(&key) {
            chosen.insert(key.clone());
            self.read_selected_kind(key.clone(), cx);
        } else {
            self.kind_selection.reads.remove(&key);
        }
        self.remember_picker_kinds();
        self.close_detail(cx);
        self.table_page = 0;
        self.filter(cx);
    }

    fn read_selected_kind(&mut self, id: String, cx: &mut Context<Self>) {
        self.read_kind_in(self.watch_contexts().to_vec(), id, cx);
    }

    fn read_kind_in(&mut self, contexts: Vec<String>, id: String, cx: &mut Context<Self>) {
        if self.view_outside_workspace() {
            return;
        }
        let Some((_, _, key)) = self
            .available_kind_keys()
            .into_iter()
            .find(|(candidate, _, _)| *candidate == id)
        else {
            return;
        };
        let request = self.request.clone();
        let keys = self.scoped_keys(key);
        let (targets, ids): (Vec<_>, _) = contexts
            .iter()
            .flat_map(|context| {
                let scope = self.read_scope(context.clone());
                keys.iter().map(move |key| (scope.clone(), key.clone()))
            })
            .map(|(scope, key)| {
                let id = crate::backend::watch_id(&scope.context, &key);
                ((scope, key), id)
            })
            .filter(|((_, key), id)| self.supports_watch(key, id))
            .unzip();
        let backend = self.backend.clone();
        let executor = cx.background_executor().clone();
        let lists = self.kind_selection.lists.clone();
        let started = Instant::now();
        // A backend can prepare a snapshot before returning its read future.
        let read = cx.background_executor().spawn(async move {
            let reads = targets.into_iter().map(|(scope, key)| {
                let (backend, executor) = (backend.clone(), executor.clone());
                let lists = lists.clone();
                async move {
                    let _permit = lists.acquire().await;
                    let (read_scope, read_key) = (scope.clone(), key.clone());
                    let read = crate::read_retry::read(executor, move || {
                        backend.kind_resources(read_scope.clone(), read_key.clone())
                    });
                    (scope, key, read.await)
                }
            });
            futures_util::future::join_all(reads).await
        });
        let selected = id.clone();
        let task = cx.spawn(async move |this, cx| {
            let results = read.await;
            let _ = this.update(cx, |this, cx| {
                // The task is still in the map: removing an entry drops its task.
                if let Some(read) = this.kind_selection.reads.get_mut(&selected) {
                    read.loading = false;
                }
                if !Rc::ptr_eq(&this.request, &request)
                    || !this.kind_selected(&selected)
                    || this.live_keys().is_none()
                {
                    return;
                }
                for (scope, key, result) in results {
                    let id = crate::backend::watch_id(&scope.context, &key);
                    let Some(read) = this.kind_selection.reads.get(&selected) else {
                        return;
                    };
                    if !read.ids.contains(&id) || !this.watch_contexts().contains(&scope.context) {
                        continue;
                    }
                    match result {
                        Ok(crate::backend::KindRows {
                            rows,
                            resource_version,
                        }) => this.queue_live_patch(
                            super::resource_observation::Patch {
                                scope,
                                key,
                                rows,
                                resource_version,
                                names: None,
                                watch: None,
                                kind_recovery: None,
                            },
                            cx,
                        ),
                        Err(error) if !read.superseded_errors.contains(&id) => {
                            this.observation.record_kind_error(
                                &scope.context,
                                &key,
                                format!(
                                    "{} in {}, {}: {}",
                                    key.resource_kind.kind,
                                    scope.context,
                                    key.namespace.as_deref().unwrap_or("all namespaces"),
                                    error.message
                                ),
                                started,
                            );
                        }
                        Err(_) => {}
                    }
                }
                cx.notify();
            });
        });
        self.kind_selection.reads.insert(
            id,
            KindRead {
                ids,
                started,
                superseded_errors: HashSet::new(),
                loading: true,
                _task: task,
            },
        );
    }

    fn select_all_kinds(&mut self, cx: &mut Context<Self>) {
        let options = self.available_kind_keys();
        let added: Vec<_> = options
            .iter()
            .filter(|(key, _, _)| !self.kind_selected(key))
            .map(|(key, _, _)| key.clone())
            .collect();
        self.kind_selection.chosen = Some(options.into_iter().map(|(key, _, _)| key).collect());
        if self.workspace_kind_picker() {
            self.kind_selection.picker = Some(PickerSelection::All);
        }
        for key in added {
            self.read_selected_kind(key, cx);
        }
        self.close_detail(cx);
        self.table_page = 0;
        self.filter(cx);
    }

    pub(super) fn custom_search_input(&self) -> AnyElement {
        // Fixed, because the sidebar's fold cuts its rows from the height they lay out at.
        div()
            .flex_none()
            .h(px(super::custom_resources::SEARCH_HEIGHT))
            .pl(px(24.))
            .pr(px(8.))
            .py(px(4.))
            .child(
                Input::new(&self.kind_selection.sidebar)
                    .id("custom-resource-search")
                    .aria_label("Search custom resources")
                    .h(px(28.))
                    .appearance(false)
                    .bg(Tokens::background())
                    .border_1()
                    .border_color(Tokens::border())
                    .rounded(px(2.))
                    .text_xs(),
            )
            .into_any_element()
    }

    /// The search input as it looks at rest, drawn while its section folds. The
    /// component keeps its tab stop even when disabled, so a folding section
    /// draws no input that Tab could land on.
    pub(super) fn custom_search_stand_in(&self, cx: &App) -> AnyElement {
        let value = self.kind_selection.sidebar.read(cx).value();
        let empty = value.is_empty();
        div()
            .flex_none()
            .h(px(super::custom_resources::SEARCH_HEIGHT))
            .pl(px(24.))
            .pr(px(8.))
            .py(px(4.))
            .child(
                div()
                    .id("custom-resource-search")
                    .test_support()
                    .aria_label("Search custom resources")
                    .flex()
                    .items_center()
                    // What the input lays out at, though it asks for 28 px.
                    .h(px(super::custom_resources::SEARCH_HEIGHT - 8.))
                    .px(px(SEARCH_PADDING))
                    .bg(Tokens::background())
                    .border_1()
                    .border_color(Tokens::border())
                    .rounded(px(2.))
                    .text_color(if empty {
                        Tokens::muted_foreground()
                    } else {
                        Tokens::foreground()
                    })
                    .child(
                        ui::xs(if empty {
                            SEARCH_PLACEHOLDER.into()
                        } else {
                            value
                        })
                        .truncate(),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn kind_picker_options(&self, cx: &mut Context<Self>) -> AnyElement {
        let query = self
            .kind_selection
            .search
            .read(cx)
            .value()
            .trim()
            .to_lowercase();
        let options = self.available_kind_keys();
        let empty = !options
            .iter()
            .any(|(_, label, _)| label.to_lowercase().contains(&query));
        div()
            .w(px(344.))
            .p(px(8.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(ui::caps("Kinds", 10.))
            .child(
                ui::outline_button()
                    .id("select-all-kinds")
                    .test_support()
                    .aria_label("Select all kinds")
                    .h(px(32.))
                    .child(ui::xs("Select all kinds"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.navigate_or_defer(window, cx, |this, _, cx| this.select_all_kinds(cx));
                    })),
            )
            .child(
                Input::new(&self.kind_selection.search)
                    .id("kind-search")
                    .aria_label("Search resource kinds")
                    .h(px(32.))
                    .prefix(ui::icon("search", 16., Tokens::muted_foreground()))
                    .text_xs(),
            )
            .child(
                div()
                    .id("kind-options")
                    .test_support()
                    .h(px(224.))
                    .mt(px(4.))
                    .p(px(4.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(Tokens::border())
                    .bg(Tokens::background().opacity(0.3))
                    .overflow_y_scroll()
                    .when(empty, |list| {
                        list.child(ui::muted(ui::xs("No matching kinds")).p(px(8.)))
                    })
                    .children(
                        options
                            .into_iter()
                            .filter(|(_, label, _)| label.to_lowercase().contains(&query))
                            .map(|(key, label, _)| {
                                let selected = self.kind_selected(&key);
                                div()
                                    .id(SharedString::from(format!("pick-kind:{key}")))
                                    .test_support()
                                    .role(gpui_kit::Role::CheckBox)
                                    .aria_label(label.clone())
                                    .aria_description(if selected {
                                        "checked"
                                    } else {
                                        "unchecked"
                                    })
                                    .h(px(32.))
                                    .px(px(8.))
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .cursor_pointer()
                                    .hover(|row| row.bg(Tokens::muted()))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_none()
                                            .items_center()
                                            .justify_center()
                                            .size(px(16.))
                                            .rounded(px(4.))
                                            .border_1()
                                            .border_color(Tokens::input())
                                            .bg(Tokens::input().opacity(0.3))
                                            .when(selected, |box_| {
                                                box_.child(ui::icon(
                                                    "check",
                                                    14.,
                                                    Tokens::foreground(),
                                                ))
                                            }),
                                    )
                                    .child(ui::xs(label))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        let key = key.clone();
                                        this.navigate_or_defer(window, cx, move |this, _, cx| {
                                            this.toggle_kind(key, cx)
                                        });
                                    }))
                            }),
                    )
                    .reveal_focus(),
            )
            .into_any_element()
    }
}
