//! Built-in sidebar branches. Descendants are constructed only for open parents.
use super::sidebar_fold::Row;
use super::{Inspector, Page};
use crate::targets::TestSupportExt;
use crate::{control_motion, model, rbac::RbacView, theme::Tokens, ui};
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, FocusHandle, KeyDownEvent, ScrollHandle, SharedString,
    Window, div, prelude::*, px,
};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// The accessible description of a collapsed branch's row while the selection
/// is inside it, as the web sets on the same treeitem.
pub(super) const CONTAINS_SELECTION: &str = "Contains the selected item";
pub(super) const ROW_HEIGHT: f32 = 26.;

/// A tree row's background in `SidebarTreeNode.svelte`: `bg-primary/10` when
/// selected, fading to `hover:bg-surface-1` over the row's `transition-colors`.
pub(super) fn row_fill(selected: bool) -> control_motion::HoverFill {
    let rest = if selected {
        Tokens::primary().opacity(0.1)
    } else {
        gpui_kit::transparent_black()
    };
    control_motion::hover_fill(rest, Tokens::card())
}

pub(super) fn selection_bar() -> gpui_kit::Div {
    div()
        .absolute()
        .left_0()
        .top_0()
        .bottom_0()
        .w(px(2.))
        .rounded_r(px(2.))
        .bg(Tokens::primary())
}

pub(super) const GROUPS: &[(&str, &[&str])] = &[
    (
        "Workloads",
        &[
            "Pod",
            "Deployment",
            "ReplicaSet",
            "StatefulSet",
            "DaemonSet",
            "Job",
            "CronJob",
            "HorizontalPodAutoscaler",
            "PodDisruptionBudget",
        ],
    ),
    ("Network", &["Service", "Ingress", "NetworkPolicy"]),
    ("Config", &["ConfigMap", "Secret", "ResourceQuota"]),
    (
        "Storage",
        &["PersistentVolumeClaim", "PersistentVolume", "StorageClass"],
    ),
    (
        "Cluster Overview",
        &["Node", "StorageClass", "PersistentVolume"],
    ),
    (
        "RBAC",
        &[
            "Namespace Access",
            "Roles",
            "Cluster Roles",
            "Bindings",
            "Service Accounts",
        ],
    ),
];

#[derive(Default)]
pub(super) struct TreeState {
    pub discovery: super::sidebar_discovery::Discovery,
    pub open: HashSet<String>,
    pub selected: Option<String>,
    /// Shared by the desktop sidebar and the drawer, which never render together,
    /// so the tree keeps its scroll position when the drawer closes.
    pub scroll: ScrollHandle,
    pub(super) cache: RefCell<Option<gpui_kit::Entity<super::sidebar_cache::SidebarCache>>>,
    /// The branches a toggle is opening or closing by height.
    pub(super) folds: super::sidebar_fold::Folds,
    /// A selection made outside the tree that still has to scroll into view.
    /// Shared with the paint callback that performs the scroll.
    pub(super) reveal: Rc<RefCell<Option<String>>>,
    /// One focus handle per row path, so keyboard focus survives re-renders.
    focus: RefCell<HashMap<String, FocusHandle>>,
}

impl TreeState {
    pub(super) fn contains_selection(&self, path: &str) -> bool {
        self.selected
            .as_deref()
            .and_then(|selected| selected.strip_prefix(path))
            .is_some_and(|suffix| suffix.starts_with('/'))
    }

    pub(super) fn focused(&self, window: &Window, cx: &App) -> Option<FocusHandle> {
        let focused = window.focused(cx)?;
        self.focus
            .borrow()
            .values()
            .any(|handle| *handle == focused)
            .then_some(focused)
    }

    /// The outermost closed branch above the row at `path`.
    pub(super) fn closed_ancestor<'a>(&self, path: &'a str) -> Option<&'a str> {
        path.match_indices('/')
            .map(|(at, _)| &path[..at])
            .find(|branch| !self.open.contains(*branch))
    }

    /// Moves focus from a row that a closed branch hides to that branch's row.
    /// A folding branch still draws its rows, so focus would otherwise stay on
    /// a row that is about to go, and Tab would start over from the window's top.
    pub(super) fn leave_closed_branches(&self, window: &mut Window, cx: &mut App) {
        let Some(focused) = window.focused(cx) else {
            return;
        };
        let branch = self.focus.borrow().iter().find_map(|(path, handle)| {
            (*handle == focused)
                .then(|| self.closed_ancestor(path).map(str::to_owned))
                .flatten()
        });
        if let Some(branch) = branch {
            self.focus_handle(&branch, cx).focus(window, cx);
        }
    }

    /// The handle is the tab stop: an element's `tab_index` applies only to a
    /// handle the element creates, not to one it tracks.
    pub(super) fn focus_handle(&self, path: &str, cx: &mut App) -> FocusHandle {
        self.focus
            .borrow_mut()
            .entry(path.to_owned())
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone()
    }
}

/// What a click or Enter or Space press on a built-in row activates.
#[derive(Clone)]
struct RowTarget {
    path: String,
    label: SharedString,
    namespace: Option<String>,
    is_namespace: bool,
}

impl Inspector {
    pub(super) fn tree_select(
        &mut self,
        path: String,
        namespace: Option<String>,
        kinds: &'static [&'static str],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Both activate_row and the command palette guard the entire selection.
        let namespaced = namespace.is_some();
        self.select_namespace(namespace, window, cx);
        self.search
            .update(cx, |input, cx| input.set_value("", window, cx));
        if !namespaced
            && kinds.len() == 1
            && kinds
                .iter()
                .any(|kind| crate::backend::CLUSTER_KINDS.contains(kind))
        {
            self.open_cluster_overview(window, cx);
        }
        self.kind_selection.chosen = Some(kinds.iter().map(|kind| (*kind).to_owned()).collect());
        if kinds
            .iter()
            .any(|kind| crate::backend::CLUSTER_KINDS.contains(kind))
        {
            self.load_cluster(false, cx);
        }
        self.sidebar_tree.selected = Some(path);
        self.close_detail(cx);
        self.filter(cx);
    }

    /// Activates a row the way a click does. Enter and Space select without
    /// toggling, as the web's `selectNode` does.
    fn activate_row(&mut self, row: RowTarget, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_tree.cancel_reveal();
        // Keep the draft and selection intact, but expose the leave prompt.
        self.navigation_open = false;
        self.navigate_or_defer(window, cx, move |this, window, cx| {
            this.select_row_target(row, window, cx);
        });
    }

    fn select_row_target(&mut self, row: RowTarget, window: &mut Window, cx: &mut Context<Self>) {
        let RowTarget {
            path: target,
            label,
            namespace,
            is_namespace,
        } = row;
        if is_namespace {
            let all_namespaced = namespace.is_some() && self.kind_selection.picker.is_none();
            self.select_namespace(namespace, window, cx);
            // A namespace tree row, unlike opening the workspace, includes every
            // namespaced built-in. Keep an explicit picker selection intact.
            if all_namespaced {
                self.sidebar_tree.selected = Some(target);
                self.kind_selection.chosen = Some(
                    self.picker_builtin_kinds()
                        .iter()
                        .filter(|kind| !crate::backend::CLUSTER_KINDS.contains(kind))
                        .map(|kind| (*kind).to_owned())
                        .collect(),
                );
                self.filter(cx);
            }
            return;
        }
        if let Some(ns) = namespace.as_ref()
            && target.starts_with(&format!("{ns}/Custom Resources"))
        {
            if let Some(kind) = self.namespace_custom_target(ns, &target) {
                self.select_namespace(Some(ns.clone()), window, cx);
                self.kind_selection.chosen = None;
                self.live.selected = Some(kind);
                self.live.kind_locked = true;
                self.sidebar_tree.selected = Some(target.clone());
                self.filter(cx);
            }
            return;
        }
        if target.starts_with("RBAC/") {
            let view = RbacView::ALL
                .into_iter()
                .find(|view| view.label() == label.as_ref());
            self.open_rbac(view, window, cx);
            self.sidebar_tree.selected = Some(target.clone());
        } else if target == "RBAC" {
            self.open_rbac(None, window, cx);
            self.sidebar_tree.selected = Some(target.clone());
        } else if target == "Cluster Overview" {
            self.select_namespace(None, window, cx);
            self.open_cluster_overview(window, cx);
            self.sidebar_tree.selected = Some(target.clone());
        } else {
            // A category row, such as Network under "All namespaces", selects its kinds
            // in every workspace namespace, as a kind row selects its one kind.
            let kinds = GROUPS
                .iter()
                .find(|(name, _)| *name == label.as_ref())
                .map(|(_, kinds)| *kinds)
                .unwrap_or_else(|| {
                    GROUPS
                        .iter()
                        .flat_map(|(_, kinds)| kinds.iter())
                        .find(|kind| **kind == label.as_ref())
                        .map(std::slice::from_ref)
                        .expect("builtin kind")
                });
            self.tree_select(target.clone(), namespace.clone(), kinds, window, cx);
        }
    }

    fn toggle_tree_row(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let open = !self.sidebar_tree.open.remove(path);
        if open {
            self.sidebar_tree.open.insert(path.to_owned());
        }
        self.sidebar_tree.folds.start(path, open, cx);
        self.sidebar_tree.leave_closed_branches(window, cx);
        cx.notify();
    }

    /// The rows a branch at `path` shows under its own row: `rows()` while it
    /// is open, cut to the height its fold has reached while it folds.
    pub(super) fn branch_rows(
        &self,
        path: &str,
        cx: &mut Context<Self>,
        rows: impl FnOnce(&Self, &mut Context<Self>) -> Vec<Row>,
    ) -> Vec<Row> {
        let open = self.sidebar_tree.open.contains(path);
        match self.sidebar_tree.folds.branch(path, open, cx) {
            Some(fold) => fold.clip(rows(self, cx)),
            None => Vec::new(),
        }
    }

    pub(super) fn builtin_branch(
        &self,
        label: &'static str,
        namespace: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Vec<Row> {
        let depth = usize::from(namespace.is_some());
        let path = namespace.map_or_else(|| label.to_owned(), |ns| format!("{ns}/{label}"));
        let namespace = namespace.map(str::to_owned);
        let mut rows = vec![self.builtin_row(
            path.clone(),
            label.into(),
            namespace.clone(),
            depth,
            true,
            cx,
        )];
        rows.extend(self.branch_rows(&path, cx, |this, cx| {
            let kinds = GROUPS
                .iter()
                .find(|(name, _)| *name == label)
                .expect("builtin group")
                .1;
            kinds
                .iter()
                .map(|kind| {
                    this.builtin_row(
                        format!("{path}/{kind}"),
                        (*kind).into(),
                        namespace.clone(),
                        depth + 1,
                        false,
                        cx,
                    )
                })
                .collect()
        }));
        rows
    }

    pub(super) fn namespace_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        for ns in self
            .namespaces
            .iter()
            .filter(|ns| self.launcher.shows_namespace(&ns.name))
        {
            rows.push(self.builtin_row(
                ns.name.clone(),
                ns.name.clone().into(),
                Some(ns.name.clone()),
                0,
                true,
                cx,
            ));
            rows.extend(self.branch_rows(&ns.name, cx, |this, cx| {
                let mut rows = Vec::new();
                for (group, _) in &GROUPS[..4] {
                    rows.extend(this.builtin_branch(group, Some(&ns.name), cx));
                }
                rows.extend(this.namespace_custom_rows(&ns.name, cx));
                rows
            }));
        }
        rows.into_iter().map(Row::into_element).collect()
    }

    pub(super) fn builtin_row(
        &self,
        path: String,
        label: SharedString,
        namespace: Option<String>,
        depth: usize,
        expandable: bool,
        cx: &mut Context<Self>,
    ) -> Row {
        let is_namespace = namespace.as_deref() == Some(path.as_str());
        let selected = self.sidebar_tree.selected.as_ref().map_or_else(
            || {
                if is_namespace {
                    self.page == Page::Resources
                        && self.application_workspace_name().is_none()
                        && self.scope.namespace == namespace
                } else {
                    depth == 0
                        && match label.as_ref() {
                            "RBAC" => self.page == Page::Rbac && !self.rbac.kind_location,
                            "Cluster Overview" => self.page == Page::ClusterOverview,
                            _ => false,
                        }
                }
            },
            |id| {
                id == &path
                    && matches!(
                        self.page,
                        Page::Resources | Page::ClusterOverview | Page::Rbac
                    )
            },
        );
        let expanded = self.sidebar_tree.open.contains(&path);
        // A collapsed branch that holds the selection shows it in its label.
        let hides_selection = !expanded && self.sidebar_tree.contains_selection(&path);
        let visual = if is_namespace {
            ("folder-tree", Tokens::muted_foreground())
        } else if expandable {
            match label.as_ref() {
                "Workloads" => ("boxes", Tokens::workload()),
                "Network" => ("network", Tokens::network()),
                "Config" => ("file-cog", Tokens::config()),
                "Storage" => ("hard-drive", Tokens::storage()),
                "RBAC" => ("shield", Tokens::secret()),
                "Cluster Overview" => ("server", Tokens::cluster()),
                _ => ("package", Tokens::muted_foreground()),
            }
        } else {
            match label.as_ref() {
                "Namespace Access" | "Cluster Roles" => ("shield", Tokens::secret()),
                "Roles" | "Service Accounts" => ("key-round", Tokens::secret()),
                "Bindings" => ("workflow", Tokens::secret()),
                _ => model::kind_visual(&label),
            }
        };
        let id = if is_namespace {
            format!("namespace:{path}")
        } else if depth == 0 {
            format!("nav:{path}")
        } else {
            format!("tree:{path}")
        };
        let reveal = self
            .sidebar_tree
            .reveals(&path, expanded)
            .then(|| self.sidebar_tree.reveal_probe());
        // The element keeps its own copy of the handle, so this is decided before
        // the row tracks it.
        let focus = self
            .sidebar_tree
            .focus_handle(&path, cx)
            .tab_stop(!self.sidebar_tree.folds.holds(&path));
        let chevron = path.clone();
        let key_toggle = path.clone();
        let target = RowTarget {
            path,
            label: label.clone(),
            namespace,
            is_namespace,
        };
        let key_row = target.clone();
        let click_row = target;
        let row = div()
            .id(SharedString::from(id))
            .test_support()
            .track_focus(&focus);
        let row = crate::targets::focus_ring(row, false)
            .tab_index(0)
            .role(gpui_kit::Role::TreeItem)
            .aria_label(label.clone())
            .aria_selected(selected)
            .when(expandable, |row| row.aria_expanded(expanded))
            // The focused row announces the hint, as the web treeitem's aria-description does.
            .when(hides_selection, |row| {
                row.aria_description(CONTAINS_SELECTION)
            })
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .h(px(ROW_HEIGHT))
            .pl(px(8. + 16. * depth as f32))
            .pr(px(8.))
            .cursor_pointer()
            .text_color(Tokens::foreground().opacity(if selected { 1. } else { 0.8 }))
            .child(row_fill(selected))
            .when(selected, |row| row.child(selection_bar()))
            .child(
                div()
                    .id(SharedString::from(format!("tree-toggle:{chevron}")))
                    .pointer_target()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(18.))
                    .when(expandable, |row| {
                        row.child(control_motion::eased(
                            SharedString::from(format!("chevron:{chevron}")),
                            expanded,
                            |open| ui::chevron(12., Tokens::muted_foreground(), open),
                        ))
                        .on_click(cx.listener(
                            move |this, _: &ClickEvent, window, cx| {
                                cx.stop_propagation();
                                this.toggle_tree_row(&chevron, window, cx);
                            },
                        ))
                    }),
            )
            .child(ui::icon(
                visual.0,
                if depth == 0 { 12. } else { 14. },
                visual.1,
            ))
            .child(
                ui::xs(label.clone())
                    .line_height(px(12.))
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(depth == 0 && !is_namespace, |text| {
                        text.font_weight(gpui_kit::FontWeight::MEDIUM)
                    })
                    .when(hides_selection, |text| text.text_color(Tokens::primary())),
            )
            .children(reveal)
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.activate_row(click_row.clone(), window, cx);
            }))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "right" if expandable && !expanded => {
                        this.toggle_tree_row(&key_toggle, window, cx);
                    }
                    "left" if expandable && expanded => {
                        this.toggle_tree_row(&key_toggle, window, cx);
                    }
                    "enter" | "space" => {
                        cx.stop_propagation();
                        this.activate_row(key_row.clone(), window, cx);
                    }
                    _ => {}
                }
            }));
        Row::new(row.into_any_element(), ROW_HEIGHT)
    }
}
