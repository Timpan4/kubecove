//! Command palette, mirroring `CommandPalette.svelte` inside the shadcn
//! `CommandDialog` (`top-[20%] max-w-lg rounded-lg border bg-surface-2`).
//! Search reads use the shared backend and are cancelled when the palette closes.

mod actions;
mod search;

use super::{Inspector, Page, overlay_motion::Shown};
use crate::backend::CLUSTER_KINDS;
use crate::palette::{self, Destination, NavEntry};
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui;
use gpui_kit::component::{
    WindowExt,
    input::{Input, InputEvent, InputState},
};
use gpui_kit::{
    AnyElement, App, Context, Div, Entity, KeyDownEvent, ScrollHandle, SharedString, Subscription,
    Window, div, prelude::*, px,
};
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
}

const GROUPS: [&str; 4] = ["Resources", "Namespaces", "Actions", "Go to"];

impl Hit {
    /// The `CommandGroup` the hit renders in.
    fn group(self) -> usize {
        match self {
            Hit::Resource(_) => 0,
            Hit::Namespace(_) => 1,
            Hit::Header(_) | Hit::Command(_) => 2,
            Hit::Nav(_) => 3,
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
    query: Entity<InputState>,
    nav: Vec<NavEntry>,
    commands: Vec<actions::Command>,
    resources: Vec<ResourceSummary>,
    /// Search text per resource, built once when the palette opens.
    index: Vec<String>,
    namespaces: Vec<String>,
    hits: Vec<Hit>,
    namespace_hits: Vec<String>,
    /// The keyboard-highlighted hit; cmdk's default selection draws no highlight.
    active: Option<usize>,
    /// Arrow keys scroll the highlighted hit into view, as cmdk does.
    scroll: ScrollHandle,
    search: search::SearchRead,
    _subscriptions: [Subscription; 2],
}

impl PaletteState {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Inspector>) -> Self {
        let query = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Search views, namespaces, resources, and actions...")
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
            namespace_hits: vec![],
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
        let state = &mut self.palette;
        state.namespace_hits = palette::filter_namespaces(&state.namespaces, &query)
            .into_iter()
            .map(str::to_owned)
            .collect();
        let (header, navigation): (Vec<_>, Vec<_>) = palette::filter_navigation(&state.nav, &query)
            .into_iter()
            .partition(|&index| {
                matches!(
                    state.nav[index].destination,
                    Destination::Settings | Destination::Launcher
                )
            });
        state.hits = palette::filter_resources(&state.index, &query)
            .into_iter()
            .map(Hit::Resource)
            .chain((0..state.namespace_hits.len()).map(Hit::Namespace))
            .chain(header.into_iter().map(Hit::Header))
            .chain((0..state.commands.len()).map(Hit::Command))
            .chain(navigation.into_iter().map(Hit::Nav))
            .collect();
        state.active = None;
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
            Destination::Rbac(view) => self.open_rbac(view, window, cx),
            Destination::Settings if self.page == Page::Settings => self.close_settings(cx),
            Destination::Settings => self.open_settings(window, cx),
            Destination::Launcher => self.open_launcher(window, cx),
        }
    }

    fn palette_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.palette.hits.len();
        let active = self.palette.active;
        match event.keystroke.key.as_str() {
            "escape" => self.close_palette(window, cx),
            "down" | "up" if count > 0 => {
                let next = if event.keystroke.key == "down" {
                    active.map_or(0, |index| (index + 1) % count)
                } else {
                    active.map_or(count - 1, |index| (index + count - 1) % count)
                };
                self.palette.active = Some(next);
                self.palette
                    .scroll
                    .scroll_to_item(list_child(&self.palette.hits, next));
            }
            "enter" => {
                if let Some(hit) = self.palette.hits.get(active.unwrap_or(0)).copied() {
                    self.choose(hit, window, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// `CommandItem`: `flex items-center gap-2 rounded-sm text-xs`. The dialog's
    /// `[cmdk-item]` padding selectors match nothing in Bits UI, so rows are as
    /// tall as their 24px icon.
    fn palette_item(&self, hit: Hit, position: usize, cx: &mut Context<Self>) -> AnyElement {
        let state = &self.palette;
        let rendered = match hit {
            Hit::Command(index) => Some(state.commands[index].clone()),
            _ => None,
        };
        let (id, label, description, icon) = match hit {
            Hit::Resource(index) => {
                let row = &state.resources[index];
                let namespace = row.namespace.as_deref().unwrap_or("");
                (
                    // The search keeps same-named rows of other contexts and API groups.
                    format!(
                        "palette-resource:{}:{}:{}:{namespace}:{}",
                        row.cluster,
                        row.api_version.as_deref().unwrap_or_default(),
                        row.kind,
                        row.name
                    ),
                    row.name.clone(),
                    Some(format!("{} {namespace}", row.kind)),
                    "box",
                )
            }
            Hit::Namespace(index) => {
                let namespace = &state.namespace_hits[index];
                (
                    format!("palette-namespace:{namespace}"),
                    namespace.clone(),
                    None,
                    "folder",
                )
            }
            Hit::Header(index) | Hit::Nav(index) => {
                let entry = &state.nav[index];
                (
                    format!("palette-entry:{}", entry.id),
                    entry.label.clone(),
                    None,
                    "panels-top-left",
                )
            }
            Hit::Command(index) => {
                let command = &state.commands[index];
                (
                    command.id.clone(),
                    command.label.clone(),
                    None,
                    "panels-top-left",
                )
            }
        };
        let trailing = match hit {
            Hit::Resource(index) => {
                let row = &state.resources[index];
                Some(
                    div()
                        .ml_auto()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(8.))
                        .text_color(Tokens::muted_foreground())
                        .child(row.cluster.clone())
                        .children(row.namespace.clone())
                        .child(row.kind.clone()),
                )
            }
            _ => None,
        };
        div()
            .id(SharedString::from(id))
            .test_support()
            .role(gpui_kit::Role::ListBoxOption)
            .aria_label(label.clone())
            .aria_selected(state.active == Some(position))
            .when_some(description, |row, description| {
                row.aria_description(description)
            })
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(24.))
            .rounded(px(4.))
            .text_size(px(12.))
            .line_height(px(16.))
            .cursor_default()
            .when(state.active == Some(position), |row| {
                row.bg(Tokens::muted())
            })
            .child(ui::icon(icon, 24., Tokens::muted_foreground()).flex_none())
            .child(div().min_w_0().truncate().child(label))
            .children(trailing)
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Hit::Command(index) = hit
                    && this.palette.commands.get(index) != rendered.as_ref()
                {
                    return;
                }
                this.choose(hit, window, cx);
            }))
            .into_any_element()
    }

    pub(super) fn palette_overlay(&mut self, shown: Shown, cx: &mut Context<Self>) -> AnyElement {
        let mut groups: [Vec<AnyElement>; GROUPS.len()] = Default::default();
        for position in 0..self.palette.hits.len() {
            let hit = self.palette.hits[position];
            groups[hit.group()].push(self.palette_item(hit, position, cx));
        }
        let empty = self.palette.hits.is_empty();
        let search_loading = self
            .loading
            .phase("palette-search", self.palette.search.loading());
        let list = div()
            .id("palette-list")
            .test_support()
            .max_h(px(320.))
            .overflow_y_scroll()
            .track_scroll(&self.palette.scroll)
            // Rows are direct children so `list_child` can scroll to one.
            .children(
                GROUPS
                    .into_iter()
                    .zip(groups)
                    .filter(|(_, items)| !items.is_empty())
                    .flat_map(|(label, items)| {
                        let heading = ui::muted(ui::medium(ui::xs(label)))
                            .id(SharedString::from(format!("palette-heading:{label}")))
                            .test_support()
                            .aria_label(label)
                            .pt(px(8.))
                            .pb(px(4.))
                            .px(px(8.));
                        std::iter::once(heading.into_any_element())
                            .chain(items)
                            .chain(std::iter::once(div().h(px(4.)).into_any_element()))
                    }),
            )
            .when(empty && search_loading.ready(), |list| {
                list.child(
                    ui::muted(ui::xs("No results found."))
                        .id("palette-empty")
                        .test_support()
                        .aria_label("No results found.")
                        .py(px(24.))
                        .text_center(),
                )
            })
            .when_some(
                if search_loading.shown() {
                    Some("Loading resources...".into())
                } else {
                    self.palette
                        .search
                        .message()
                        .filter(|_| search_loading.ready())
                },
                |list, message| list.child(ui::muted(ui::xs(message)).p(px(12.))),
            );
        let overlay = div()
            .id("palette")
            .absolute()
            .inset_0()
            .bg(gpui_kit::black().opacity(0.8))
            .on_mouse_down(
                gpui_kit::MouseButton::Left,
                cx.listener(|this, _, window, cx| this.close_palette(window, cx)),
            )
            .child(
                div()
                    .id("palette-dialog")
                    .test_support()
                    .role(gpui_kit::Role::Dialog)
                    .aria_label("Search")
                    .absolute()
                    .top(gpui_kit::relative(0.2))
                    .left_0()
                    .right_0()
                    .mx_auto()
                    .w(px(512.))
                    .overflow_hidden()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(Tokens::border())
                    .bg(Tokens::card())
                    .shadow_2xl()
                    .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx: &mut App| {
                        cx.stop_propagation()
                    })
                    .capture_key_down(cx.listener(Self::palette_key))
                    .child(self.palette_input())
                    .child(list),
            );
        shown.surface(overlay).into_any_element()
    }

    /// `CommandInput`: `flex h-10 items-center gap-2 border-b px-3`.
    fn palette_input(&self) -> Div {
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(40.))
            .px(px(12.))
            .border_b_1()
            .border_color(Tokens::border())
            .child(ui::icon("search", 16., Tokens::muted_foreground()))
            .child(
                Input::new(&self.palette.query)
                    .id("palette-query")
                    .aria_label("Search views, namespaces, resources, and actions")
                    .appearance(false)
                    .text_sm()
                    .flex_1(),
            )
    }
}

enum Chosen {
    Resource(Box<ResourceSummary>),
    Namespace(String),
    Nav(Destination),
    Command(actions::Command),
}
