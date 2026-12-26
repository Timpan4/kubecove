//! GitOps page, mirroring `GitOpsSurface.svelte` and `GitOpsView.svelte`
//! inside `SurfaceFrame`. The page is one virtualized list: the frame header,
//! the provider summary, the rail with the table header and first rows, then
//! the remaining card or list rows. Its connection control opens the shared
//! Argo CD session profile controls.

use super::delivery_summary as summary_ui;
use super::delivery_ui::{self as dui, Layout, ViewMode};
use super::friendly_error::Operation;
use super::gitops_card;
use super::loading::Phase;
use super::{Inspector, Page};
use crate::focus_reveal::RevealFocusExt as _;
use crate::gitops::GitOpsInventory;
use crate::gitops_surface::list::{Collapsed, Entry, Group};
use crate::gitops_surface::{self as model, Focus, Provider, Row, Selection, Tone};
use crate::targets::TestSupportExt;
use crate::theme::{Palette, Tokens};
use crate::ui;
use gpui_kit::{
    AnyElement, Context, Div, FocusHandle, ListAlignment, ListState, ScrollHandle, SharedString,
    Window, div, list, prelude::*, px,
};
use kubecove_lib::models::ArgoApplicationSummary;

/// The fewest card rows and list lines the table puts in the top item.
const TOP_ROWS: [usize; 2] = [1, 13];
/// The table header above the first row, with the gap below it.
const TABLE_HEADER: f32 = 73.;
/// The column header above the list lines.
const LIST_HEADER: f32 = 28.;
const LIST_LINE: f32 = 37.;

/// The height of the rail beside the table: `rail_section` headings and `rail_item` rows with
/// their gaps.
fn rail_height(items: &[model::RailItem]) -> f32 {
    let has = |provider| items.iter().any(|item| item.provider == provider);
    let sections = [Provider::Argo, Provider::Flux]
        .into_iter()
        .filter(|provider| has(*provider))
        .count();
    40. * (items.len() + sections) as f32 - 20.
}

/// The rows the top item holds, so the rail never runs past it and leaves a gap above the rest.
fn rows_beside_rail(rail: f32, mode: ViewMode) -> usize {
    let (header, row) = match mode {
        ViewMode::Cards => (TABLE_HEADER, dui::CARD_HEIGHT + dui::CARD_GAP),
        ViewMode::List => (TABLE_HEADER + LIST_HEADER, LIST_LINE),
    };
    let rows = ((rail - header) / row).ceil().max(0.) as usize;
    rows.max(TOP_ROWS[usize::from(mode == ViewMode::List)])
}

pub(super) struct GitOpsPage {
    pub workspace: Option<super::argo::ApplicationWorkspace>,
    pub x_scroll: ScrollHandle,
    pub controllers: super::gitops_controllers::Controllers,
    pub deliveries: super::gitops_deliveries::Deliveries,
    pub focus: Focus,
    /// Outlives the page's header, so the keyboard can return to "All deliveries".
    deliveries_focus: FocusHandle,
    /// The control that opened the page inside GitOps, with that page.
    opener: Option<(Focus, FocusHandle)>,
    /// Where the keyboard goes once the back button has left the window.
    pub return_focus: Option<FocusHandle>,
    pub mode: ViewMode,
    /// The height of the rail for the inventory `rows` came from.
    rail_height: f32,
    /// `buildGitOpsSelections` for `focus`, rebuilt when the inventory changes.
    rows: Vec<Row>,
    rows_for: Option<(u64, Focus)>,
    /// `buildGitOpsListEntries` for `rows`: the list mode's group headers and rows.
    entries: Vec<Entry>,
    collapsed: Collapsed,
    pub layout: Layout,
    list: ListState,
    /// The list's item count, layout and top rows, which `reset` remeasures on change.
    shape: Option<(usize, ViewMode, Layout, usize)>,
    /// Sidebar GitOps and Helm nodes expanded by their chevrons, by label.
    pub nav_open: Vec<&'static str>,
    /// Application focused by a shortcut or entry point, until the inventory settles.
    pub target_application: Option<ApplicationTarget>,
    /// The focused row's selection key, as `selectedGitOpsItem` in the web.
    pub selected: Option<String>,
    /// The inventory's loading phase. List items render after the frame, so
    /// `gitops_page_view` observes it during render.
    status: Phase,
    /// The opacity of the items that replaced the indicator, observed with `status`.
    reveal: Option<f32>,
}

impl GitOpsPage {
    pub(super) fn new(deliveries_focus: FocusHandle) -> Self {
        Self {
            workspace: None,
            x_scroll: ScrollHandle::new(),
            controllers: Default::default(),
            deliveries: Default::default(),
            focus: Focus::Section,
            deliveries_focus,
            opener: None,
            return_focus: None,
            mode: ViewMode::Cards,
            rail_height: 0.,
            rows: Vec::new(),
            rows_for: None,
            entries: Vec::new(),
            collapsed: Collapsed::default(),
            layout: Layout::new(0., 0),
            list: ListState::new(0, ListAlignment::Top, px(400.)),
            shape: None,
            nav_open: Vec::new(),
            target_application: None,
            selected: None,
            status: Phase::Ready,
            reveal: None,
        }
    }

    pub(super) fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// Measures the items again after one changed height.
    pub(super) fn remeasure(&self) {
        self.list.remeasure();
    }

    /// Focuses one Application once the inventory settles. The row cache is
    /// rebuilt so the target resolves even when the focus did not change.
    pub(super) fn target_application(&mut self, target: ApplicationTarget) {
        self.target_application = Some(target);
        self.rows_for = None;
    }

    /// Card rows, or list lines, for the current layout.
    fn row_count(&self) -> usize {
        match self.mode {
            ViewMode::Cards => self.rows.len().div_ceil(self.layout.columns),
            ViewMode::List => self.entries.len(),
        }
    }

    /// Rows drawn in the top item beside the rail.
    fn top_rows(&self) -> usize {
        if !self.layout.rail_beside {
            return 0;
        }
        rows_beside_rail(self.rail_height, self.mode).min(self.row_count())
    }
}

/// An Application opened by name from a shortcut or entry point.
pub(super) struct ApplicationTarget {
    pub context: String,
    /// `None` matches any namespace, as a shortcut names the Application only.
    pub namespace: Option<String>,
    pub name: String,
}

impl ApplicationTarget {
    /// `resolveTargetGitOpsSelection`: same name and context, and same namespace when one is given.
    fn matches(&self, app: &ArgoApplicationSummary) -> bool {
        app.name == self.name
            && app.cluster == self.context
            && self
                .namespace
                .as_ref()
                .is_none_or(|namespace| app.namespace.as_ref() == Some(namespace))
    }
}

/// What one list item draws.
enum Item {
    Header,
    Status,
    Summary,
    Top,
    Rows(usize),
}

impl Inspector {
    /// Opens the GitOps page on a sidebar node, as `selectedNode` does in the web.
    pub(super) fn open_gitops(&mut self, focus: Focus, cx: &mut Context<Self>) {
        if self.page == Page::GitOps && self.gitops_page.focus == focus {
            return;
        }
        if self.page != Page::GitOps {
            if !self.can_leave(cx) {
                self.defer_navigation(move |this, _, cx| this.open_gitops(focus, cx), cx);
                return;
            }
            self.gitops_page.controllers.invalidate_stale();
            self.open_page(Page::GitOps, cx);
            if self.page != Page::GitOps {
                return;
            }
        }
        self.gitops_page.focus = focus;
        self.gitops_page.deliveries.reopen();
        self.sync_areas(cx);
        self.gitops_page.list.scroll_to(Default::default());
        cx.notify();
    }

    /// Keeps the control that had the keyboard when a page inside GitOps opened.
    pub(super) fn track_gitops_opener(&mut self) {
        let focus = self.gitops_page.focus;
        let inside = matches!(
            focus,
            Focus::Deliveries | Focus::Definitions | Focus::Administration
        );
        if self.page != Page::GitOps || !inside {
            self.gitops_page.opener = None;
        } else if self
            .gitops_page
            .opener
            .as_ref()
            .is_none_or(|(page, _)| *page != focus)
        {
            self.gitops_page.opener = self.outside_focus.clone().map(|opener| (focus, opener));
        }
    }

    /// The back button of a page inside GitOps. It goes away with the page, so the keyboard
    /// returns to what opened the page.
    pub(super) fn leave_gitops_page(&mut self, cx: &mut Context<Self>) {
        self.gitops_page.return_focus = self.gitops_page.opener.take().map(|(_, opener)| opener);
        self.open_gitops(Focus::Section, cx);
    }

    fn sync_gitops_rows(&mut self) {
        let key = (self.gitops.revision, self.gitops_page.focus);
        if self.gitops_page.rows_for == Some(key) {
            return;
        }
        self.gitops_page.rows = self
            .gitops
            .inventory()
            .map_or_default(|data| model::rows(data, self.gitops_page.focus));
        self.gitops_page.rail_height = self
            .gitops
            .inventory()
            .map_or_default(|data| rail_height(&model::rail_items(data)));
        self.gitops_page.rows_for = Some(key);
        self.sync_gitops_entries();
        // A status change can move a list row between its one-line and two-line
        // forms without changing the item count, which is all `shape` tracks.
        self.gitops_page.list.remeasure();
        self.resolve_gitops_selection();
    }

    fn sync_gitops_entries(&mut self) {
        let page = &mut self.gitops_page;
        page.entries = self
            .gitops
            .inventory()
            .map_or_default(|data| model::list::entries(&page.rows, data, page.collapsed));
    }

    /// Collapses or expands one group of the list.
    pub(super) fn toggle_gitops_group(&mut self, group: Group, cx: &mut Context<Self>) {
        let collapsed = &mut self.gitops_page.collapsed[group as usize];
        *collapsed = !*collapsed;
        self.sync_gitops_entries();
        cx.notify();
    }

    /// Focuses the target Application once the inventory is ready, then clears the
    /// target whether or not it was found, as `resolveTargetGitOpsSelection` does.
    /// Also drops a selection that no longer has a row.
    fn resolve_gitops_selection(&mut self) {
        let Some(data) = self.gitops.inventory() else {
            return;
        };
        let page = &mut self.gitops_page;
        if let Some(target) = page.target_application.take() {
            let found = page
                .rows
                .iter()
                .filter_map(|row| row.resolve(data))
                .find(|selection| matches!(selection, Selection::App(app) if target.matches(app)))
                .map(|selection| selection.key());
            if found.is_some() {
                page.selected = found;
            }
        }
        if let Some(key) = &page.selected {
            let listed = page
                .rows
                .iter()
                .filter_map(|row| row.resolve(data))
                .any(|selection| selection.key() == *key);
            if !listed {
                page.selected = None;
            }
        }
    }

    /// The items the list shows: a header and a status line until the
    /// inventory is ready and has a table to show.
    fn gitops_items(&self) -> usize {
        match self.gitops.inventory() {
            Some(data)
                if self.gitops_page.status.ready()
                    && data.detected()
                    && model::unavailable(data, self.gitops_page.focus).is_none() =>
            {
                let page = &self.gitops_page;
                3 + page.row_count() - page.top_rows()
            }
            _ => 2,
        }
    }

    fn gitops_item(&self, index: usize) -> Item {
        let page = &self.gitops_page;
        match index {
            0 => Item::Header,
            1 if self.gitops_items() == 2 => Item::Status,
            1 => Item::Summary,
            2 => Item::Top,
            _ => Item::Rows(index - 3 + page.top_rows()),
        }
    }

    pub(super) fn gitops_page_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match self.gitops_page.focus {
            Focus::Deliveries => return self.deliveries_view(window, cx),
            Focus::Definitions => return self.gitops_definitions_page(window, cx),
            Focus::Administration => return self.gitops_admin_page(window, cx),
            _ => {}
        }
        self.gitops_page.status = self.loading.phase(
            "surface-gitops",
            self.gitops.inventory().is_none() && self.gitops.error().is_none(),
        );
        self.gitops_page.reveal = self.loading.reveal("surface-gitops");
        self.sync_gitops_rows();
        self.sync_gitops_controllers(window, cx);
        let items = self
            .gitops
            .inventory()
            .map_or(0, |_| self.gitops_page.rows.len());
        self.gitops_page.layout = Layout::new(self.frame_width(window), items);
        let count = self.gitops_items();
        let shape = Some((
            count,
            self.gitops_page.mode,
            self.gitops_page.layout,
            self.gitops_page.top_rows(),
        ));
        if self.gitops_page.shape != shape {
            let mut position = self.gitops_page.list.logical_scroll_top();
            if let Some((_, mode, previous, old_top)) = self.gitops_page.shape
                && position.item_ix >= 3
            {
                // Keep the same resource at the top when opening detail moves
                // the rail or changes the number of card columns, and when the
                // mode changes. The list orders resources by group, so a mode
                // change maps the resource, not its line number.
                let page = &self.gitops_page;
                let line = position.item_ix - 3 + old_top;
                let line = match (mode, page.mode) {
                    (ViewMode::List, ViewMode::List) => Some(line),
                    (ViewMode::Cards, ViewMode::Cards) => {
                        Some(line * previous.columns / page.layout.columns)
                    }
                    (ViewMode::Cards, ViewMode::List) => {
                        model::list::line_of(&page.entries, line * previous.columns)
                    }
                    (ViewMode::List, ViewMode::Cards) => model::list::row_at(&page.entries, line)
                        .map(|row| row / page.layout.columns),
                };
                match line {
                    Some(line) => position.item_ix = 3 + line.saturating_sub(page.top_rows()),
                    // The resource has no line in the new mode: start at the top.
                    None => position = Default::default(),
                }
            }
            self.gitops_page.shape = shape;
            self.gitops_page.list.reset(count);
            self.gitops_page.list.scroll_to(position);
        }
        div()
            .id("gitops-list")
            .test_support()
            .size_full()
            .child(
                list(
                    self.gitops_page.list.clone(),
                    cx.processor(|this: &mut Inspector, index: usize, _, cx| {
                        this.gitops_list_item(index, cx)
                    }),
                )
                .size_full(),
            )
            .reveal_focus_in_list(&self.gitops_page.list)
            .into_any_element()
    }

    fn gitops_list_item(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let last = index + 1 == self.gitops_items();
        // The header stays while the inventory loads; the rest replaces the indicator.
        let reveal = self
            .gitops_page
            .reveal
            .filter(|_| !matches!(self.gitops_item(index), Item::Header));
        let item = match self.gitops_item(index) {
            Item::Header => self.gitops_header(cx).pt(px(20.)),
            Item::Status => self.gitops_status(cx).pt(px(16.)),
            Item::Summary => self.gitops_summary(cx).pt(px(16.)),
            Item::Top => self.gitops_top(cx).pt(px(16.)),
            Item::Rows(row) => self.gitops_row(row, cx),
        };
        item.w_full()
            .px(px(20.))
            .when(last, |item| item.pb(px(20.)))
            .when_some(reveal, |item, opacity| item.opacity(opacity))
            .into_any_element()
    }

    fn gitops_header(&self, cx: &mut Context<Self>) -> Div {
        let argo = self
            .gitops
            .inventory()
            .is_some_and(|data| data.argo.is_some());
        let deliveries = crate::targets::focus_ring(
            super::surface::small_button(Some("layers"), "All deliveries")
                .id("open-deliveries")
                .test_support()
                .track_focus(&self.gitops_page.deliveries_focus),
            true,
        )
        .on_click(cx.listener(|this, _, _, cx| this.open_gitops(Focus::Deliveries, cx)))
        .h(px(28.));
        let mut actions = vec![
            deliveries.into_any_element(),
            self.live_control(cx).into_any_element(),
        ];
        actions.extend(self.new_definition_button(cx));
        if argo {
            actions.push(
                super::surface::small_button(Some("link-2"), "Argo CD connection")
                    .id("argo-connect-toolbar")
                    .test_support()
                    .on_click(
                        cx.listener(|this, _, window, cx| {
                            this.open_argo_connection_page(window, cx)
                        }),
                    )
                    .h(px(28.))
                    .into_any_element(),
            );
        }
        dui::frame_header("git-branch", "GitOps", actions)
    }

    fn gitops_status(&self, cx: &mut Context<Self>) -> Div {
        if let Some(slot) = super::surface::pending_slot(self.gitops_page.status) {
            return div().child(slot);
        }
        let body = match (self.gitops.inventory(), self.gitops.error()) {
            // A failed detection read is the web's partial `providerDetection` warning.
            (None, Some(error)) => self.partial_read_failure(
                "Some GitOps providers could not be detected",
                error,
                Operation::ProviderDetection,
                cx,
            ),
            (Some(_), Some(error)) => {
                self.page_read_failure("GitOps data unavailable", error, Operation::Surface, cx)
            }
            (None, None) => div().into_any_element(),
            (Some(data), _) => match model::unavailable(data, self.gitops_page.focus) {
                Some(unavailable) => dui::empty(
                    "gitops-unavailable",
                    unavailable.title,
                    unavailable.description,
                    None,
                )
                .into_any_element(),
                None => dui::empty(
                    "gitops-unavailable",
                    "No GitOps providers detected",
                    "Argo CD and Flux resources were not detected in this cluster.",
                    None,
                )
                .into_any_element(),
            },
        };
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .children(self.gitops_controllers(cx))
            .child(body)
    }

    fn gitops_summary(&self, cx: &mut Context<Self>) -> Div {
        let Some(data) = self.gitops.inventory() else {
            return div();
        };
        let active = model::active_rail_key(data, self.gitops_page.focus);
        let summary = model::summary(data, &active);
        let facts: Vec<summary_ui::Fact> = summary
            .facts
            .iter()
            .map(|fact| summary_ui::Fact {
                label: fact.label,
                value: fact.value,
                color: match fact.tone {
                    Some(Tone::Healthy) => Palette::emerald300(),
                    Some(Tone::Degraded) => Tokens::destructive(),
                    None => Tokens::foreground(),
                },
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .when_some(self.gitops.error().cloned(), |column, error| {
                column.child(self.page_read_failure(
                    "GitOps refresh failed",
                    &error,
                    Operation::Surface,
                    cx,
                ))
            })
            .when_some(data.list_error.clone(), |column, error| {
                column.child(self.partial_read_failure(
                    "Some GitOps resources could not load",
                    &error,
                    Operation::Resources,
                    cx,
                ))
            })
            .children(self.gitops_controllers(cx))
            .child(summary_ui::summary(
                "gitops",
                summary.active_provider.label(),
                summary_ui::Badges::Row(
                    summary
                        .detected_providers
                        .iter()
                        .map(|provider| format!("{} detected", provider.label()))
                        .collect(),
                ),
                (summary.total_objects, "GitOps objects"),
                &facts,
                self.gitops_page.layout.summary_columns,
            ))
    }

    fn gitops_rail(&self, data: &GitOpsInventory) -> Div {
        let beside = self.gitops_page.layout.rail_beside;
        let active = model::active_rail_key(data, self.gitops_page.focus);
        let items = model::rail_items(data);
        let sections = [Provider::Argo, Provider::Flux]
            .into_iter()
            .filter_map(|provider| {
                let rows: Vec<AnyElement> = items
                    .iter()
                    .filter(|item| item.provider == provider)
                    .map(|item| {
                        dui::rail_item(&item.label, item.count, item.key == active, item.disabled)
                            .id(SharedString::from(format!("gitops-rail:{}", item.key)))
                            .test_support()
                            .aria_label(format!("{} {}", item.label, item.count))
                            .into_any_element()
                    })
                    .collect();
                (!rows.is_empty()).then(|| dui::rail_section(beside, provider.label(), rows))
            })
            .collect();
        dui::rail(beside, sections)
    }

    /// The table header: title, description, item count and view toggle.
    fn gitops_table_header(&self, data: &GitOpsInventory, cx: &mut Context<Self>) -> Div {
        let table = model::table(data, self.gitops_page.focus);
        let count = self.gitops_page.rows.len();
        let count = format!("{count} item{}", if count == 1 { "" } else { "s" });
        div()
            .flex()
            .flex_wrap()
            .items_end()
            .justify_between()
            .gap(px(12.))
            .pb(px(12.))
            .border_b_1()
            .border_color(Tokens::border())
            .child(
                div()
                    .child(
                        ui::semibold(ui::text(table.title.clone(), 16., 24.))
                            .id("gitops-table-title")
                            .test_support()
                            .aria_label(table.title),
                    )
                    .child(ui::muted(ui::sm(
                        "Delivery state, source, destination, and revision.",
                    ))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        ui::muted(ui::xs(count.clone()))
                            .id("gitops-count")
                            .test_support()
                            .aria_label(count),
                    )
                    .child(dui::view_toggle(
                        "gitops-view",
                        self.gitops_page.mode,
                        |this, mode| this.gitops_page.mode = mode,
                        cx,
                    )),
            )
    }

    fn gitops_top(&self, cx: &mut Context<Self>) -> Div {
        let Some(data) = self.gitops.inventory() else {
            return div();
        };
        let page = &self.gitops_page;
        let mut section = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(px(16.))
            .child(self.gitops_table_header(data, cx));
        if page.rows.is_empty() {
            let table = model::table(data, page.focus);
            section = section.child(dui::empty(
                "gitops-empty",
                table.empty,
                "Select another GitOps provider or kind from the sidebar.",
                None,
            ));
        } else if page.top_rows() > 0 || page.mode == ViewMode::List {
            let rows: Vec<AnyElement> = (0..page.top_rows())
                .map(|row| self.gitops_row_body(row, cx).into_any_element())
                .collect();
            let closes = page.top_rows() == page.row_count();
            let first = page.rows.first().and_then(|row| row.resolve(data));
            let header = gitops_card::list_header(first, page.layout.grid - 2., &page.x_scroll);
            section = section.child(dui::rows_block(page.mode, header, rows, closes));
        }
        if page.layout.rail_beside {
            div()
                .flex()
                .gap(px(16.))
                .child(self.gitops_rail(data).self_stretch())
                .child(section)
        } else {
            div()
                .flex()
                .flex_col()
                .gap(px(16.))
                .child(self.gitops_rail(data))
                .child(section)
        }
    }

    /// A row after the top item, beside the rail's empty column.
    fn gitops_row(&self, row: usize, cx: &mut Context<Self>) -> Div {
        let page = &self.gitops_page;
        let last = row + 1 == page.row_count();
        // The first card row under the header takes the section's `space-y-4`.
        let gap = if row == 0 { 16. } else { dui::CARD_GAP };
        let body = dui::continuation(page.mode, self.gitops_row_body(row, cx), last, gap);
        dui::with_rail(body, page.layout.rail_beside)
    }

    /// One card row or list row.
    fn gitops_row_body(&self, row: usize, cx: &mut Context<Self>) -> Div {
        let page = &self.gitops_page;
        let Some(data) = self.gitops.inventory() else {
            return div();
        };
        match page.mode {
            ViewMode::Cards => {
                let start = row * page.layout.columns;
                let end = (start + page.layout.columns).min(page.rows.len());
                div().flex().gap(px(dui::CARD_GAP)).children(
                    page.rows[start..end].iter().filter_map(|row| {
                        let selection = row.resolve(data)?;
                        let selected = page.selected.as_deref() == Some(selection.key().as_str());
                        Some(gitops_card::card(selection, page.layout.card, selected, cx))
                    }),
                )
            }
            ViewMode::List => match page.entries.get(row) {
                Some(&Entry::Group {
                    group,
                    position,
                    count,
                    collapsed,
                }) => gitops_card::list_group(group, position, count, collapsed, cx),
                Some(&Entry::Row { row, expanded }) => {
                    match page.rows.get(row).and_then(|row| row.resolve(data)) {
                        Some(selection) => gitops_card::list_row(
                            selection,
                            expanded,
                            page.layout.grid,
                            &page.x_scroll,
                            cx,
                        ),
                        None => div(),
                    }
                }
                None => div(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_top_item_reaches_past_the_rail() {
        let item = |provider| model::RailItem {
            key: String::new(),
            provider,
            label: String::new(),
            count: 1,
            disabled: false,
        };
        let mut items = vec![item(Provider::Argo), item(Provider::Argo)];
        assert_eq!(rows_beside_rail(rail_height(&items), ViewMode::Cards), 1);
        items.extend((0..12).map(|_| item(Provider::Flux)));
        // 14 rows and 2 headings are 620px. One card row ends at 381px, two at 689px.
        assert_eq!(rows_beside_rail(rail_height(&items), ViewMode::Cards), 2);
        assert_eq!(rows_beside_rail(rail_height(&items), ViewMode::List), 15);
    }
}
