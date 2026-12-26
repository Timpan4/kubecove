//! Discovered kinds retain their API identity even before they contain objects.
use super::sidebar_fold::Row;
use super::sidebar_tree::ROW_HEIGHT;
use super::{
    Inspector, Page, exec::LeaveIntent, overlay_motion::Overlay, sidebar_discovery::ClusterRead,
};
use crate::backend::ScopeResult;
use crate::targets::TestSupportExt;
use crate::{theme::Tokens, ui};
use gpui_kit::{
    AnyElement, Context, Focusable, SharedString, Window, deferred, div, prelude::*, px,
};
use kubecove_lib::models::AppError;
use std::time::Instant;

/// The custom-resource read that follows the built-in resource read.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum CustomLoad {
    /// No custom read was started for the current scope.
    #[default]
    Idle,
    Loading,
    Ready,
    Failed,
}

impl Inspector {
    /// The resource summary card's detail, as `customResourcesStatus` in
    /// `ResourceBrowserTopBar.svelte`. `None` renders as "available".
    pub(super) fn custom_status(&self) -> Option<&'static str> {
        if !self.persisted.preferences.show_custom_resources {
            return Some("Custom Resources off");
        }
        let custom = self.observation.custom();
        let phase = self
            .loading
            .phase("custom-resources-status", custom == CustomLoad::Loading);
        match custom {
            CustomLoad::Failed => Some("Custom Resources unavailable"),
            _ if phase.shown() => Some("Loading Custom Resources"),
            _ if !phase.ready() => None,
            CustomLoad::Loading => None,
            CustomLoad::Ready | CustomLoad::Idle if !self.live.kinds().is_empty() => {
                Some("Custom Resources added")
            }
            CustomLoad::Ready | CustomLoad::Idle => None,
        }
    }

    /// Adds a context's custom rows after its built-in rows have rendered,
    /// keeping the rows in context rank order.
    pub(super) fn apply_custom_resources(
        &mut self,
        context: &str,
        result: Result<ScopeResult, AppError>,
        scope_started: Instant,
        cx: &mut Context<Self>,
    ) {
        self.observation
            .install_custom(context, result, scope_started);
        self.warnings = self.scope_warnings(self.observation.warnings());
        self.filter(cx);
        cx.notify();
    }

    /// The "All namespaces" Custom Resources row selects the custom kinds present
    /// in the workspace across every namespace, as a category row selects its
    /// kinds, and lists the kinds below it.
    pub(super) fn select_custom_resources(
        &mut self,
        window: &mut gpui_kit::Window,
        cx: &mut Context<Self>,
    ) {
        self.navigate_or_defer(window, cx, Self::show_custom_resources);
    }

    fn show_custom_resources(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.live.custom_open = true;
        // Leaving a namespace rediscovers the present kinds; `fill_custom_selection` runs when they land.
        self.select_namespace(None, window, cx);
        self.search
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.kind_selection.chosen = Some(Default::default());
        self.sidebar_tree.selected = Some(CUSTOM_RESOURCES.to_owned());
        self.fill_custom_selection();
        self.close_detail(cx);
        self.filter(cx);
    }

    /// Checks the present custom kinds while the Custom Resources selection is
    /// still waiting for them. Returns whether it checked any.
    pub(super) fn fill_custom_selection(&mut self) -> bool {
        if self.sidebar_tree.selected.as_deref() == Some(CUSTOM_RESOURCES)
            && let Some(chosen) = &mut self.kind_selection.chosen
            && chosen.is_empty()
        {
            chosen.extend(
                self.live
                    .kinds()
                    .iter()
                    .map(super::kind_selection::identity),
            );
            return !chosen.is_empty();
        }
        false
    }
}

const CUSTOM_RESOURCES: &str = "Custom Resources";
/// The fold of the Custom Resources section. No namespace can have this name.
const SECTION_FOLD: &str = "section:Custom Resources";
/// `py-1` around the search input, which lays out 32 px high natively where
/// the web's `h-7` input is 28 px.
pub(super) const SEARCH_HEIGHT: f32 = 40.;
/// `py-1` around one `text-xs` line.
const MESSAGE_HEIGHT: f32 = 24.;

/// The fold of one API group's kinds in the Custom Resources section.
fn group_fold(group: &str) -> String {
    format!("custom-group:{group}")
}

/// The disabled loading and error rows in the Custom Resources section, as the web's
/// `SidebarTree` renders them. The web shows the discovery message as the row's tooltip, so
/// the native row keeps it as its accessible description rather than as visible text.
fn discovery_row(title: &'static str, description: Option<&str>) -> Row {
    Row::new(
        div()
            .flex_none()
            .h(px(MESSAGE_HEIGHT))
            .pl(px(28.))
            .py(px(4.))
            .id(title)
            .test_support()
            .aria_label(title)
            .when_some(description, |row, message| {
                row.aria_description(message.to_owned())
            })
            .child(ui::xs(title))
            .into_any_element(),
        MESSAGE_HEIGHT,
    )
}

impl Inspector {
    /// Opens or closes the Custom Resources section as the user toggled it,
    /// which folds its rows.
    pub(super) fn toggle_custom_resources(
        &mut self,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.live.custom_open != open {
            self.live.custom_open = open;
            self.sidebar_tree.folds.start(SECTION_FOLD, open, cx);
            self.leave_closed_custom_section(window, cx);
        }
        cx.notify();
    }

    /// Moves focus from the search input of the closed section to the section's row.
    pub(super) fn leave_closed_custom_section(&self, window: &mut Window, cx: &mut Context<Self>) {
        let search = self.kind_selection.sidebar.focus_handle(cx);
        if !self.live.custom_open && search.contains_focused(window, cx) {
            self.sidebar_tree
                .focus_handle(CUSTOM_RESOURCES, cx)
                .focus(window, cx);
        }
    }

    /// What the Custom Resources section shows under its row: the search input
    /// and the kind rows, cut to the height its fold has reached.
    pub(super) fn custom_section(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let folds = &self.sidebar_tree.folds;
        let Some(fold) = folds.branch(SECTION_FOLD, self.live.custom_open, cx) else {
            return Vec::new();
        };
        let search = if folds.folding(SECTION_FOLD) {
            self.custom_search_stand_in(cx)
        } else {
            self.custom_search_input()
        };
        let mut rows = vec![Row::new(search, SEARCH_HEIGHT)];
        rows.extend(self.custom_kind_rows(cx));
        fold.clip(rows).into_iter().map(Row::into_element).collect()
    }

    fn custom_kind_rows(&self, cx: &mut Context<Self>) -> Vec<Row> {
        if !self.persisted.preferences.show_custom_resources {
            return Vec::new();
        }
        let phase = self.loading.phase(
            "sidebar-custom-kinds",
            matches!(self.cluster_read(), ClusterRead::Loading),
        );
        match self.cluster_read() {
            _ if phase.shown() => {
                return vec![discovery_row("Loading custom resources...", None)];
            }
            _ if !phase.ready() => return Vec::new(),
            ClusterRead::Ready(_) => {}
            ClusterRead::Loading => return Vec::new(),
            ClusterRead::Failed(message) => {
                return vec![discovery_row(
                    "Custom resource discovery unavailable",
                    Some(message),
                )];
            }
        }
        let mut groups = self
            .cluster_kinds()
            .iter()
            .filter(|kind| self.custom_matches(kind, cx))
            .map(|kind| kind.group.clone())
            .collect::<Vec<_>>();
        groups.sort();
        groups.dedup();
        let mut rows = Vec::new();
        if groups.is_empty() {
            rows.push(Row::new(
                div()
                    .flex_none()
                    .h(px(MESSAGE_HEIGHT))
                    .pl(px(28.))
                    .py(px(4.))
                    .child(ui::xs(
                        if self
                            .kind_selection
                            .sidebar
                            .read(cx)
                            .value()
                            .trim()
                            .is_empty()
                        {
                            "No custom resources"
                        } else {
                            "No custom resources match search"
                        },
                    ))
                    .into_any_element(),
                MESSAGE_HEIGHT,
            ));
        }
        for group in groups {
            let expanded = self.live.groups.contains(&group);
            let selected = group.clone();
            let row = div()
                .id(SharedString::from(format!("custom-group:{group}")))
                .test_support()
                .aria_label(group.clone())
                .flex()
                .flex_none()
                .items_center()
                .h(px(ROW_HEIGHT))
                .pl(px(28.))
                .gap(px(4.))
                .cursor_pointer()
                .child(ui::icon(
                    if expanded {
                        "chevron-down"
                    } else {
                        "chevron-right"
                    },
                    12.,
                    Tokens::muted_foreground(),
                ))
                .child(ui::xs(group.clone()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let open = !this.live.groups.remove(&selected);
                    if open {
                        this.live.groups.insert(selected.clone());
                    }
                    this.sidebar_tree
                        .folds
                        .start(&group_fold(&selected), open, cx);
                    cx.notify();
                }));
            rows.push(Row::new(row.into_any_element(), ROW_HEIGHT));
            let folds = &self.sidebar_tree.folds;
            if let Some(fold) = folds.branch(&group_fold(&group), expanded, cx) {
                rows.extend(fold.clip(self.kind_rows(&group, cx)));
            }
        }
        rows
    }

    fn kind_rows(&self, group: &str, cx: &mut Context<Self>) -> Vec<Row> {
        self.cluster_kinds()
            .iter()
            .filter(|kind| kind.group == group)
            .filter(|kind| self.custom_matches(kind, cx))
            .map(|kind| {
                let kind = kind.clone();
                let label = kind.kind.clone();
                let path = format!(
                    "{CUSTOM_RESOURCES}/{}",
                    super::kind_selection::identity(&kind)
                );
                let selected = self.page == Page::Resources
                    && self.sidebar_tree.selected.as_deref() == Some(path.as_str());
                let row = div()
                    .id(SharedString::from(format!(
                        "custom-kind:{}:{}",
                        kind.api_version, kind.kind
                    )))
                    .test_support()
                    .role(gpui_kit::Role::TreeItem)
                    .aria_label(label.clone())
                    .aria_selected(selected)
                    .aria_description(format!("{} / {}", kind.api_version, kind.plural))
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(px(ROW_HEIGHT))
                    .pl(px(36.))
                    .pr(px(8.))
                    .cursor_pointer()
                    .hover(|row| row.bg(Tokens::muted()))
                    .child(ui::xs(label))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let kind = kind.clone();
                        let path = path.clone();
                        this.navigate_or_defer(window, cx, move |this, window, cx| {
                            this.close_detail(cx);
                            if this.scope.namespace.is_some()
                                || this.gitops_page.workspace.is_some()
                            {
                                this.select_namespace(None, window, cx);
                            }
                            this.set_page(Page::Resources);
                            this.sidebar_tree.selected = Some(path);
                            this.palette.kind = None;
                            this.live.selected = Some(kind);
                            this.kind_selection.chosen = None;
                            this.live.kind_locked = true;
                            this.live.picker_open = false;
                            // An Application's workspace can leave reads of its namespaces.
                            if this.reads_cover_choice() {
                                this.filter(cx);
                            } else {
                                this.load_scope(false, window, cx);
                            }
                        });
                    }));
                Row::new(row.into_any_element(), ROW_HEIGHT)
            })
            .collect()
    }

    fn fixed_kind(&self) -> Option<&str> {
        if self.live.kind_locked {
            return self.live.selected.as_ref().map(|kind| kind.kind.as_str());
        }
        if let Some(kind) = self.palette.kind {
            return Some(kind);
        }
        let kind = self.sidebar_tree.selected.as_deref()?.rsplit('/').next()?;
        let chosen = self.kind_selection.chosen.as_ref()?;
        (chosen.len() == 1 && chosen.contains(kind)).then_some(kind)
    }

    pub(super) fn back_to_kinds(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.fixed_kind().is_none() || self.defer_leave(LeaveIntent::WorkspaceKinds, cx) {
            return;
        }
        // Keep both the sidebar namespace and any subsequent toolbar selection.
        self.close_detail(cx);
        self.set_page(Page::Resources);
        self.sidebar_tree.cancel_reveal();
        self.sidebar_tree.selected = None;
        self.palette.kind = None;
        self.live.selected = None;
        self.live.kind_locked = false;
        self.live.picker_open = false;
        self.kind_selection
            .search
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.restore_picker_kinds();
        self.table_page = 0;
        self.filter(cx);
        self.load_topology(cx);
    }

    pub(super) fn kinds_picker(&self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(kind) = self.fixed_kind() {
            let label = SharedString::from(format!("Kind {kind}"));
            return div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    ui::outline_badge(label.clone())
                        .id("fixed-kind-scope")
                        .test_support()
                        .aria_label(label),
                )
                .child(
                    ui::outline_button()
                        .id("back-to-kinds")
                        .test_support()
                        .role(gpui_kit::Role::Button)
                        .aria_label("Back to kinds")
                        .h(px(24.))
                        .px(px(8.))
                        .cursor_pointer()
                        .child(ui::xs("Back to kinds"))
                        .on_click(
                            cx.listener(|this, _, window, cx| this.back_to_kinds(window, cx)),
                        ),
                )
                .into_any_element();
        }
        div()
            .relative()
            .child(
                ui::outline_button()
                    .bg(crate::theme::Tokens::surface2())
                    .id("kinds-picker")
                    .test_support()
                    .aria_label("Kinds")
                    .h(px(crate::design::tokens::FIELD))
                    .px(px(10.))
                    .gap(px(6.))
                    .cursor_pointer()
                    .child(ui::muted(ui::xs("Kinds")))
                    .child(ui::xs(self.live.selected.as_ref().map_or_else(
                        || {
                            crate::model::kinds_label(
                                &self
                                    .available_kind_keys()
                                    .into_iter()
                                    .filter(|(key, _, _)| self.kind_selected(key))
                                    .map(|(_, label, _)| label)
                                    .collect::<Vec<_>>(),
                            )
                        },
                        |kind| kind.kind.clone(),
                    )))
                    .child(ui::icon("chevron-down", 14., Tokens::muted_foreground()))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.live.picker_open = !this.live.picker_open;
                        cx.notify();
                    })),
            )
            .when_some(
                self.overlay_motion
                    .sample(Overlay::KindPicker, self.live.picker_open),
                |picker, shown| {
                    picker.child(
                        deferred(
                            shown.surface(
                                div()
                                    .id("kind-popup")
                                    .occlude()
                                    .absolute()
                                    .top(px(34.))
                                    .left_0()
                                    .min_w(px(240.))
                                    .p(px(4.))
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(Tokens::border())
                                    .bg(Tokens::surface2())
                                    .shadow_lg()
                                    .child(self.kind_picker_options(cx)),
                            ),
                        )
                        .with_priority(1),
                    )
                },
            )
            .into_any_element()
    }
}
