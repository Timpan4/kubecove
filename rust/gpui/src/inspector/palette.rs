//! Command palette state, keyboard navigation and guarded dispatch.
//! Search reads use the shared backend and are cancelled when the palette closes.

mod actions;
mod presentation;
mod results;
mod search;
mod view;

use super::{Inspector, Page};
use crate::backend::CLUSTER_KINDS;
use crate::palette::{self, Destination, NavEntry};
use crate::workspaces::named_views::NamedView;
use gpui_kit::component::{
    WindowExt,
    input::{InputEvent, InputState},
};
use gpui_kit::{Context, Entity, KeyDownEvent, ScrollHandle, Subscription, Window, prelude::*};
use kubecove_lib::models::ResourceSummary;

/// `SEARCH_SHORTCUT_HINT` in `WorkspaceHeader.svelte`.
pub(super) const SHORTCUT_HINT: &str = if cfg!(target_os = "macos") {
    "⌘K"
} else {
    "Ctrl K"
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Hit {
    Resource(usize),
    Namespace(usize),
    Header(usize),
    Nav(usize),
    Command(usize),
    View(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter {
    All,
    Actions,
    Views,
    Resources,
    Namespaces,
}

impl Filter {
    const ORDER: [Self; 5] = [
        Self::All,
        Self::Actions,
        Self::Views,
        Self::Resources,
        Self::Namespaces,
    ];

    fn adjacent(self, forward: bool) -> Self {
        let index = Self::ORDER.iter().position(|&item| self == item).unwrap();
        let count = Self::ORDER.len();
        Self::ORDER[(index + if forward { 1 } else { count - 1 }) % count]
    }

    fn shows(self, group: Self, searching: bool) -> bool {
        self == group || (self == Self::All && searching)
    }

    fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Actions => "Actions",
            Self::Views => "Views",
            Self::Resources => "Resources",
            Self::Namespaces => "Namespaces",
        }
    }

    fn includes(self, group: Self) -> bool {
        self == Self::All || self == group
    }
}

impl Hit {
    /// The `CommandGroup` the hit renders in.
    fn group(self) -> Filter {
        match self {
            Hit::Resource(_) => Filter::Resources,
            Hit::Namespace(_) => Filter::Namespaces,
            Hit::Header(_) | Hit::Command(_) => Filter::Actions,
            Hit::Nav(_) | Hit::View(_) => Filter::Views,
        }
    }
}

/// Each non-empty group has a heading before its options and a spacer after.
fn list_child(hits: &[Hit], position: usize) -> usize {
    let earlier = hits[..=position]
        .windows(2)
        .filter(|pair| pair[0].group() != pair[1].group())
        .count();
    position + 1 + earlier * 2
}

pub(super) struct PaletteState {
    pub(super) open: bool,
    pub(super) kind: Option<&'static str>,
    pub(super) query: Entity<InputState>,
    nav: Vec<NavEntry>,
    commands: Vec<actions::Command>,
    resources: Vec<ResourceSummary>,
    /// Search text per resource, built once when the palette opens.
    index: Vec<String>,
    namespaces: Vec<String>,
    hits: Vec<Hit>,
    // Reject clicks from an earlier render after a search or source change.
    revision: u64,
    namespace_hits: Vec<String>,
    /// The saved named views that match, each with its accessible name.
    view_hits: Vec<(NamedView, String)>,
    filter: Filter,
    preview: bool,
    active: Option<usize>,
    /// Arrow keys scroll the highlighted hit into view, as cmdk does.
    scroll: ScrollHandle,
    search: search::SearchRead,
    _subscriptions: [Subscription; 2],
}

impl PaletteState {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Inspector>) -> Self {
        let query = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Search commands, views, and resources…")
        });
        let change = cx.subscribe_in(&query, window, |this, _, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                this.refresh_palette(cx);
            }
        });
        // `shouldToggleCommandPaletteShortcut`: the window-level capture listener
        // runs before any focused control handles the key. `secondary` is Cmd on
        // macOS and Ctrl elsewhere.
        let owner = cx.entity().downgrade();
        let handle = window.window_handle();
        let shortcut = cx.intercept_keystrokes(move |event, window, cx| {
            let keystroke = &event.keystroke;
            let modifiers = keystroke.modifiers;
            if window.window_handle() != handle
                || !keystroke.key.eq_ignore_ascii_case("k")
                || !modifiers.secondary(cx)
                || modifiers.alt
                || modifiers.shift
            {
                return;
            }
            cx.stop_propagation();
            let _ = owner.update(cx, |this, cx| this.toggle_palette(window, cx));
        });
        Self {
            open: false,
            kind: None,
            query,
            nav: vec![],
            commands: vec![],
            resources: vec![],
            index: vec![],
            namespaces: vec![],
            hits: vec![],
            revision: 0,
            namespace_hits: vec![],
            view_hits: vec![],
            filter: Filter::All,
            preview: false,
            active: None,
            scroll: ScrollHandle::new(),
            search: search::SearchRead::default(),
            _subscriptions: [change, shortcut],
        }
    }
}

impl Inspector {
    pub(super) fn toggle_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.open {
            self.close_palette(window, cx);
            return;
        }
        // The web's command palette mounts with the shell, so it is absent without a workspace.
        if !self.workspace_open() || self.launcher.open || window.has_active_dialog(cx) {
            return;
        }
        // These dialogs wait for an answer, and closing the palette would leave focus behind them.
        if self.confirms_leave() || self.argo_connection_open() {
            return;
        }
        // Two open surfaces would both claim Tab, and one can outlive the page it is on.
        self.close_argo_option_popovers(window, cx);
        self.close_popovers();
        self.sessions.popover = false;
        self.navigation_open = false;
        if !self.update_panel.offered {
            self.close_update_panel();
        }
        let launcher = &self.launcher;
        let mut resources: Vec<_> = self
            .observation
            .rows()
            .iter()
            .filter(|row| launcher.in_scope(row))
            .cloned()
            .collect();
        if let Some(cluster) = self.cluster_rows() {
            resources.extend(
                cluster
                    .iter()
                    .enumerate()
                    .filter(|(_, row)| launcher.in_scope(row))
                    .map(|(index, _)| cluster.backend_row(index)),
            );
        }
        // The web warms its index in workspace kind order, preserving the
        // API's order within each kind.
        resources.sort_by_key(|row| {
            crate::model::WORKSPACE_KINDS
                .iter()
                .position(|kind| *kind == row.kind)
        });
        let state = &mut self.palette;
        state.open = true;
        state.filter = Filter::All;
        state.preview = false;
        state.scroll.set_offset(Default::default());
        state.nav = palette::navigation(true, self.page == Page::Settings);
        state.resources = resources;
        state.index = state.resources.iter().map(palette::search_text).collect();
        state.namespaces = self
            .namespaces
            .iter()
            .filter(|ns| launcher.shows_namespace(&ns.name))
            .map(|ns| ns.name.clone())
            .collect();
        let query = state.query.clone();
        query.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        self.refresh_palette(cx);
        self.warm_palette(cx);
    }

    pub(super) fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = &mut self.palette;
        state.open = false;
        state.preview = false;
        state.filter = Filter::All;
        state.search = search::SearchRead::default();
        // The rows snapshot is only needed while the palette is open.
        state.resources = vec![];
        state.index = vec![];
        let query = state.query.clone();
        query.update(cx, |input, cx| input.set_value("", window, cx));
        // The exit draws the list of an empty query, as the web's closing dialog does.
        self.refresh_palette(cx);
    }

    fn refresh_palette(&mut self, cx: &mut Context<Self>) {
        let _span = crate::frame_profile::scope("palette", "filter");
        let query = self.palette.query.read(cx).value();
        self.palette.commands = if self.palette.open {
            self.palette_commands(&query)
        } else {
            vec![]
        };
        self.palette.view_hits = if self.palette.open {
            self.palette_views(&query)
        } else {
            vec![]
        };
        let state = &mut self.palette;
        let searching = !query.trim().is_empty();
        state.namespace_hits = if state.filter.shows(Filter::Namespaces, searching) {
            palette::filter_namespaces(&state.namespaces, &query)
                .into_iter()
                .map(str::to_owned)
                .collect()
        } else {
            Vec::new()
        };
        let (header, navigation): (Vec<_>, Vec<_>) = palette::filter_navigation(&state.nav, &query)
            .into_iter()
            .partition(|&index| {
                matches!(
                    state.nav[index].destination,
                    Destination::Settings | Destination::Launcher
                )
            });
        let resources = if state.filter.shows(Filter::Resources, searching) {
            palette::filter_resources(&state.index, &query)
        } else {
            Vec::new()
        };
        state.revision += 1;
        let results: Vec<_> = resources
            .into_iter()
            .map(Hit::Resource)
            .chain((0..state.namespace_hits.len()).map(Hit::Namespace))
            .chain((0..state.commands.len()).map(Hit::Command))
            .chain(header.into_iter().rev().map(Hit::Header))
            .collect();
        let views: Vec<_> = (0..state.view_hits.len())
            .map(Hit::View)
            .chain(navigation.into_iter().map(Hit::Nav))
            .collect();
        // Enter opens the view whose exact name was typed, as `viewsFirst` does on the web.
        let named = state
            .view_hits
            .first()
            .is_some_and(|(view, _)| view.is_named(&query));
        let (first, rest) = if named {
            (views, results)
        } else {
            (results, views)
        };
        state.hits = first
            .into_iter()
            .chain(rest)
            .filter(|hit| state.filter.includes(hit.group()))
            .collect();
        state.active = (!state.hits.is_empty()).then_some(0);
        state.scroll.set_offset(Default::default());
        cx.notify();
    }

    fn choose(&mut self, hit: Hit, window: &mut Window, cx: &mut Context<Self>) {
        let state = &self.palette;
        if !state.open || window.has_active_dialog(cx) {
            return;
        }
        let chosen = match hit {
            Hit::Resource(index) => Chosen::Resource(Box::new(state.resources[index].clone())),
            Hit::Namespace(index) => Chosen::Namespace(state.namespace_hits[index].clone()),
            Hit::Header(index) | Hit::Nav(index) => Chosen::Nav(state.nav[index].destination),
            Hit::View(index) => Chosen::View(Box::new(state.view_hits[index].0.clone())),
            Hit::Command(index) => {
                let Some(command) = state.commands.get(index) else {
                    return;
                };
                // A source or detail may have changed since the list was drawn.
                if !self
                    .palette_commands(&state.query.read(cx).value())
                    .contains(command)
                {
                    self.refresh_palette(cx);
                    return;
                }
                Chosen::Command(command.clone())
            }
        };
        self.close_palette(window, cx);
        match chosen {
            Chosen::Resource(resource) => {
                if self.dirty(cx)
                    && self.detail.resource().is_some_and(|current| {
                        super::navigation_state::same_resource(current, &resource)
                    })
                {
                    self.supersede_navigation();
                    let _ = self.take_draft_navigation();
                    cx.notify();
                    return;
                }
                self.navigate_or_defer(window, cx, move |this, window, cx| {
                    if CLUSTER_KINDS.contains(&resource.kind.as_str()) {
                        this.open_cluster_scope(window, cx);
                    } else {
                        this.select_namespace(None, window, cx);
                        this.kind_selection.chosen = None;
                        this.filter(cx);
                    }
                    this.open_resource(*resource, window, cx);
                })
            }
            Chosen::Namespace(namespace) => self.select_namespace(Some(namespace), window, cx),
            Chosen::Nav(destination) => self.go_to(destination, window, cx),
            Chosen::View(view) => self.open_named_view(*view, window, cx),
            Chosen::Command(command) => self.run_palette_command(command, window, cx),
        }
    }

    /// Cluster Overview for a cluster kind. Like `select_namespace` for the
    /// other kinds, it drops the sidebar's kind selection, which would
    /// otherwise hide the palette's kind.
    fn open_cluster_scope(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_cluster_overview(window, cx);
        if self.page == Page::ClusterOverview {
            self.kind_selection.chosen = None;
            self.live.selected = None;
            self.live.kind_locked = false;
            self.filter(cx);
        }
    }

    fn go_to(&mut self, destination: Destination, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(
            (&destination, self.page),
            (Destination::ClusterOverview, Page::ClusterOverview)
                | (Destination::WorkspaceOverview, Page::Overview)
                | (Destination::Incidents, Page::Incidents)
                | (Destination::PortForwards, Page::PortForwards)
                | (Destination::Fleet, Page::Fleet)
                | (Destination::Manifests, Page::Manifests)
        ) {
            self.supersede_navigation();
            let _ = self.take_draft_navigation();
            if self.palette.kind.take().is_some() && self.page == Page::ClusterOverview {
                self.filter(cx);
            }
            cx.notify();
            return;
        }
        if destination == Destination::Launcher {
            self.open_launcher(window, cx);
            return;
        }
        self.navigate_or_defer(window, cx, move |this, window, cx| {
            this.go_to_reviewed(destination, window, cx);
        });
    }

    fn go_to_reviewed(
        &mut self,
        destination: Destination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if destination != Destination::Settings {
            self.palette.kind = None;
        }
        match destination {
            Destination::WorkspaceOverview => self.open_page(Page::Overview, cx),
            Destination::ClusterOverview => self.open_cluster_overview(window, cx),
            Destination::Resources(kind) => {
                if kind.is_some_and(|kind| CLUSTER_KINDS.contains(&kind)) {
                    self.open_cluster_scope(window, cx);
                } else {
                    self.select_namespace(None, window, cx);
                }
                self.palette.kind = kind;
                if kind.is_some() {
                    self.kind_selection.chosen = None;
                }
                if let Some(path) = kind.and_then(super::sidebar_reveal::tree_path) {
                    self.sidebar_tree.select_external(path);
                }
                self.search
                    .update(cx, |input, cx| input.set_value("", window, cx));
                self.filter(cx);
            }
            Destination::Category(label) => {
                if let Some((_, kinds)) = super::sidebar_tree::GROUPS
                    .iter()
                    .find(|(name, _)| *name == label)
                {
                    self.tree_select(label.to_owned(), None, kinds, window, cx);
                }
            }
            Destination::CustomResources => self.select_custom_resources(window, cx),
            Destination::Incidents => self.open_page(Page::Incidents, cx),
            Destination::PortForwards => self.open_page(Page::PortForwards, cx),
            Destination::GitOps(focus) => self.open_gitops(focus, cx),
            Destination::Helm => self.open_helm(cx),
            Destination::HelmInstall => self.open_helm_install(cx),
            Destination::Fleet => self.open_page(Page::Fleet, cx),
            Destination::Manifests => self.open_page(Page::Manifests, cx),
            Destination::Rbac(view) => self.open_rbac(view, window, cx),
            Destination::Settings if self.page == Page::Settings => self.close_settings(cx),
            Destination::Settings => self.open_settings(window, cx),
            Destination::Launcher => self.open_launcher(window, cx),
        }
    }

    fn reveal_palette_selection(&self) {
        let state = &self.palette;
        if let Some(position) = state.active {
            let item = if state.filter == Filter::All {
                list_child(&state.hits, position)
            } else {
                position
            };
            state.scroll.scroll_to_item(item);
        }
    }

    fn toggle_palette_preview(&mut self, cx: &mut Context<Self>) {
        if self.palette.active.is_some() {
            self.palette.preview = !self.palette.preview;
            self.reveal_palette_selection();
            cx.notify();
        }
    }

    fn palette_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.palette.hits.len();
        let active = self.palette.active;
        let modifiers = event.keystroke.modifiers;
        let alt_only =
            modifiers.alt && !modifiers.control && !modifiers.platform && !modifiers.shift;
        match event.keystroke.key.as_str() {
            "p" if alt_only => self.toggle_palette_preview(cx),
            "down" | "up" if alt_only => {
                self.palette.filter = self.palette.filter.adjacent(event.keystroke.key == "down");
                self.refresh_palette(cx);
            }
            "escape" if self.palette.preview && active.is_some() => self.palette.preview = false,
            "escape" => self.close_palette(window, cx),
            "down" | "up" if count > 0 => {
                let next = if event.keystroke.key == "down" {
                    active.map_or(0, |index| (index + 1) % count)
                } else {
                    active.map_or(count - 1, |index| (index + count - 1) % count)
                };
                self.palette.active = Some(next);
                self.reveal_palette_selection();
            }
            // Enter on a focused button presses that button.
            "enter"
                if gpui_kit::Focusable::focus_handle(&self.palette.query, cx)
                    .is_focused(window) =>
            {
                if let Some(hit) = self.palette.hits.get(active.unwrap_or(0)).copied() {
                    self.choose(hit, window, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }
}

enum Chosen {
    Resource(Box<ResourceSummary>),
    Namespace(String),
    Nav(Destination),
    View(Box<NamedView>),
    Command(actions::Command),
}
