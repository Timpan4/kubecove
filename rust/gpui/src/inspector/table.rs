//! Resource table panel, mirroring the table in `ResourceBrowser.svelte`
//! (`TABLE_CLASS`, sortable headers, group rows, `ResourceTableStatus` and the pager).

mod sticky;

use super::resources::Panel;
use super::table_columns::{
    Column, EMPTY, READINESS_NOT_REPORTED, RESTART_COUNT_NOT_REPORTED, cell, name_text, ready_chip,
    ready_text, resource_id, restart_text, text_cell, value_cell,
};
use super::table_controls::{GroupRow, group_row_id, pin_id_of, sort_id};
use super::table_status::{health_badge, lifecycle_status, row_height_key};
use super::{Inspector, surface, timestamp_text};
use crate::model::{
    Entry, OwnerRef, SelectionIdentity, TableView, group_visual, kind_visual, owner_ref,
    project_table_page,
};
use crate::preferences::ResourceGrouping;
use crate::table_sort;
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui::{self, Tone};
use gpui_kit::{
    AnyElement, BoxShadow, Context, Div, FocusHandle, KeyDownEvent, SharedString, div, point,
    prelude::*, px,
};
use kubecove_lib::models::ResourceSummary;

#[derive(Default)]
pub(super) struct TableScroll {
    handle: gpui_kit::ScrollHandle,
    pub(super) revealed: Option<SelectionIdentity>,
}

/// A rendered row's index in `Visible::all_rows`, its `resource_id` and API
/// version. Row controls keep this instead of a copy of the row, and `table_row`
/// finds the row when their input arrives. The element id omits the API version,
/// so two custom-resource groups with the same kind and object names need it to
/// tell their rows apart.
#[derive(Clone)]
pub(super) struct RowHandle {
    pub index: usize,
    pub id: SharedString,
    pub api_version: Option<String>,
}

impl RowHandle {
    /// Whether `row` is this handle's resource. Compares fields against the id
    /// in place, so the fallback scan formats nothing.
    fn is(&self, row: &ResourceSummary) -> bool {
        fn field<'a>(rest: &'a str, value: &str) -> Option<&'a str> {
            rest.strip_prefix(value)?.strip_prefix(':')
        }
        row.api_version == self.api_version
            && self
                .id
                .strip_prefix("resource:")
                .and_then(|rest| field(rest, &row.kind))
                .and_then(|rest| field(rest, row.namespace.as_deref().unwrap_or("")))
                .and_then(|rest| field(rest, &row.name))
                .is_some_and(|cluster| cluster == row.cluster)
    }
}

impl Inspector {
    /// The table's columns. `multi_context` comes from the workspace, not the
    /// rows, so the Context column stays while a context fails or lists nothing.
    fn columns(&self, indices: &[usize], multi_context: bool) -> Vec<Column> {
        let rows = || indices.iter().map(|&index| &self.visible.all_rows()[index]);
        let mut columns = vec![Column::Name, Column::Status];
        if multi_context {
            columns.push(Column::Context);
        }
        columns.extend([Column::Namespace, Column::Kind]);
        if rows().any(|row| row.ready.is_some()) {
            columns.push(Column::Ready);
        }
        if rows().any(|row| row.restarts.is_some()) {
            columns.push(Column::Restarts);
        }
        if rows().any(|row| {
            self.resource_metric(row)
                .and_then(|m| m.cpu_millicores)
                .is_some()
        }) {
            columns.push(Column::Cpu);
        }
        if rows().any(|row| {
            self.resource_metric(row)
                .and_then(|m| m.memory_bytes)
                .is_some()
        }) {
            columns.push(Column::Memory);
        }
        if rows().any(|row| owner_ref(row).is_some()) {
            columns.push(Column::Owner);
        }
        columns.extend([Column::Age, Column::Pin]);
        columns
    }

    fn usage(&self, row: &ResourceSummary) -> table_sort::Usage {
        let metric = self.resource_metric(row);
        table_sort::Usage {
            cpu_millicores: metric.and_then(|m| m.cpu_millicores),
            memory_bytes: metric.and_then(|m| m.memory_bytes),
        }
    }

    /// The text a cell shows. Each cell exposes it as its accessible label.
    pub(super) fn cell_text(&self, column: Column, row: &ResourceSummary) -> String {
        match column {
            Column::Name => row.name.clone(),
            // The lifecycle label replaces the health badge in the cell, so it labels it too.
            Column::Status => crate::topology::node::lifecycle(&row.kind, row.status.as_deref())
                .map_or_else(
                    || surface::health_state_label(row.health_assessment.state).into(),
                    |lifecycle| lifecycle.label.to_string(),
                ),
            Column::Context => row.cluster.clone(),
            Column::Namespace => row.namespace.clone().unwrap_or_else(|| EMPTY.into()),
            Column::Kind => row.kind.clone(),
            Column::Ready => ready_text(row),
            Column::Restarts => restart_text(row),
            Column::Cpu => {
                crate::metrics::cpu(self.resource_metric(row).and_then(|m| m.cpu_millicores))
                    .to_string()
            }
            Column::Memory => {
                crate::metrics::memory(self.resource_metric(row).and_then(|m| m.memory_bytes))
                    .to_string()
            }
            Column::Owner => owner_ref(row)
                .map(OwnerRef::name)
                .or_else(|| row.helm_release.clone())
                .unwrap_or_else(|| EMPTY.into()),
            Column::Age => self.timestamp_label(&row.age, row.created_at.as_deref()),
            Column::Pin => String::new(),
        }
    }

    /// Native equivalent of the web's `title` on values that are not reported.
    fn cell_description(column: Column, row: &ResourceSummary) -> Option<&'static str> {
        match column {
            Column::Ready if ready_chip(row).is_none() => Some(READINESS_NOT_REPORTED),
            Column::Restarts if row.restarts.is_none() => Some(RESTART_COUNT_NOT_REPORTED),
            _ => None,
        }
    }

    /// The focus handle of the table control with element id `id`: a row's name,
    /// a pin, a group row or a sortable header. It is created on first use and kept
    /// while the control stays on the page, so Tab reaches it and keeps its focus
    /// across renders. The handle itself is the tab stop: GPUI applies an element's
    /// `tab_index` only to a handle the element creates, not to one it tracks. GPUI
    /// turns Enter and Space on a focused element into its click.
    pub(super) fn table_tab_stop(&self, id: &str, cx: &mut Context<Self>) -> FocusHandle {
        let mut handles = self.table_focus.borrow_mut();
        if let Some(handle) = handles.get(id) {
            return handle.clone();
        }
        let handle = cx.focus_handle().tab_stop(true);
        handles.insert(id.to_owned(), handle.clone());
        handle
    }

    /// The row a table control rendered for `handle`, as the rows stand now. A
    /// watch patch can move or drop the row between the render and the input.
    pub(super) fn table_row(&self, handle: &RowHandle) -> Option<ResourceSummary> {
        let rows = self.visible.all_rows();
        rows.get(handle.index)
            .filter(|row| handle.is(row))
            .or_else(|| rows.iter().find(|row| handle.is(row)))
            .cloned()
    }

    /// The name cell. Its control takes focus, and Enter or Space opens the resource
    /// as a click does, as the web's name button does.
    fn name_cell(&self, row: &ResourceSummary, handle: &RowHandle, cx: &mut Context<Self>) -> Div {
        let focus = self.table_tab_stop(&handle.id, cx);
        let target = handle.clone();
        cell(
            Column::Name,
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .min_w_0()
                .child(
                    div()
                        .id(handle.id.clone())
                        .test_support()
                        .aria_label(format!("Open resource {}", row.name))
                        .aria_description(format!("{:?}", row.health_assessment.state))
                        .min_w_0()
                        .cursor_pointer()
                        .track_focus(&focus)
                        .rounded(px(4.))
                        // `focus-visible:ring-2 ring-ring/50`: a shadow, so focus never moves the cell.
                        .focus_visible(|style| {
                            style.shadow(vec![BoxShadow {
                                color: Tokens::ring().opacity(0.5),
                                offset: point(px(0.), px(0.)),
                                blur_radius: px(0.),
                                spread_radius: px(2.),
                                inset: false,
                            }])
                        })
                        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                if let Some(resource) = this.table_row(&target) {
                                    this.open_resource(resource, window, cx);
                                }
                                cx.stop_propagation();
                            }
                        }))
                        .child(name_text(row)),
                )
                .child(super::copyable::copy_button(
                    format!(
                        "resource-copy:{}:{}:{}:{}",
                        row.kind,
                        row.namespace.as_deref().unwrap_or(""),
                        row.name,
                        row.cluster
                    ),
                    "resource name",
                    row.name.clone(),
                    cx,
                )),
        )
    }

    /// The cell's content. `text` is `cell_text` for the cell, read once per cell.
    fn row_cell(
        &self,
        column: Column,
        row: &ResourceSummary,
        handle: &RowHandle,
        text: &str,
        ready: Option<(Tone, &'static str)>,
        cx: &mut Context<Self>,
    ) -> Div {
        match column {
            Column::Name => self.name_cell(row, handle, cx),
            Column::Status => {
                let content: AnyElement =
                    match crate::topology::node::lifecycle(&row.kind, row.status.as_deref()) {
                        Some(lifecycle) => {
                            let id = format!(
                                "status:{}:{}:{}",
                                row.kind,
                                row.namespace.as_deref().unwrap_or(""),
                                row.name
                            );
                            lifecycle_status(
                                SharedString::from(id),
                                &lifecycle,
                                self.table_updates_current(),
                            )
                            .into_any_element()
                        }
                        None => health_badge(row).into_any_element(),
                    };
                cell(column, content)
            }
            Column::Context | Column::Namespace | Column::Kind | Column::Owner => value_cell(
                column,
                format!("value:{}:{}", column.label(), handle.id),
                text.to_owned(),
            ),
            Column::Ready => match ready {
                Some((tone, label)) => cell(column, ui::status_badge(tone, label)),
                None => text_cell(column, text.to_owned()),
            },
            Column::Restarts => {
                let content: AnyElement = match row.restarts {
                    None => ui::sm(EMPTY).into_any_element(),
                    Some(0) => ui::sm("0").into_any_element(),
                    Some(count) => ui::status_badge(
                        if count > 5 {
                            Tone::Error
                        } else {
                            Tone::Warning
                        },
                        count.to_string(),
                    )
                    .into_any_element(),
                };
                cell(
                    column,
                    div().flex().w_full().justify_center().child(content),
                )
            }
            Column::Cpu | Column::Memory => {
                let value = text.to_owned();
                let label = format!(
                    "{} usage {value}",
                    if matches!(column, Column::Cpu) {
                        "CPU"
                    } else {
                        "Memory"
                    }
                );
                cell(
                    column,
                    ui::sm(value)
                        .id(SharedString::from(format!(
                            "metric:{}:{}:{}:{}",
                            row.kind,
                            row.namespace.as_deref().unwrap_or(""),
                            row.name,
                            column.label()
                        )))
                        .test_support()
                        .aria_label(label),
                )
            }
            Column::Age => cell(
                column,
                timestamp_text::with_tooltip(
                    format!(
                        "age:{}:{}:{}",
                        row.kind,
                        row.namespace.as_deref().unwrap_or(""),
                        row.name
                    ),
                    row.created_at.clone(),
                    ui::sm(text.to_owned()).whitespace_nowrap(),
                ),
            ),
            Column::Pin => self.pin_cell(row, handle, cx),
        }
    }

    /// A table cell: the column's content, labeled with its text so that tests
    /// and assistive technology read the value the cell shows.
    fn table_cell(
        &self,
        column: Column,
        row: &ResourceSummary,
        handle: &RowHandle,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let id = format!("cell:{}:{}", column.label(), handle.id);
        // The Ready column's chip decides its text, content and description.
        let ready = matches!(column, Column::Ready)
            .then(|| ready_chip(row))
            .flatten();
        let (text, description) = match column {
            Column::Ready => (
                ready.map_or_else(|| ready_text(row), |(_, label)| label.to_owned()),
                ready.is_none().then_some(READINESS_NOT_REPORTED),
            ),
            _ => (
                self.cell_text(column, row),
                Self::cell_description(column, row),
            ),
        };
        self.row_cell(column, row, handle, &text, ready, cx)
            .py(px(8.))
            .id(SharedString::from(id))
            .test_support()
            .aria_label(text)
            .when_some(description, |cell, description| {
                cell.aria_description(description)
            })
    }

    /// Entry `index` of `page`. `ids` holds each page row's `resource_id`, in
    /// `page.rows` order.
    fn table_entry(
        &self,
        page: &crate::model::TablePage<usize>,
        columns: &[Column],
        ids: &[SharedString],
        index: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entry = &page.entries[index];
        match entry {
            Entry::Group {
                key,
                label,
                count,
                collapsed,
            } => self
                .group_row(
                    GroupRow {
                        key: key.clone(),
                        icon: group_visual(label),
                        label: label.clone(),
                        count: format!("{count} resources on this page"),
                        inset: 12.,
                        strong: true,
                        collapsed: *collapsed,
                    },
                    cx,
                )
                .into_any_element(),
            Entry::Type {
                key,
                label,
                kind,
                count,
                collapsed,
            } => self
                .group_row(
                    GroupRow {
                        key: key.clone(),
                        icon: kind_visual(kind),
                        label: label.clone(),
                        count: format!("{count} on this page"),
                        inset: 24.,
                        strong: false,
                        collapsed: *collapsed,
                    },
                    cx,
                )
                .into_any_element(),
            Entry::Row(index) => {
                let row = &self.visible.all_rows()[page.rows[*index]];
                let handle = RowHandle {
                    index: page.rows[*index],
                    id: ids[*index].clone(),
                    api_version: row.api_version.clone(),
                };
                let selected = page.selected_row == Some(*index);
                let tint = self.row_changes.tint(&handle.id);
                let cells: Vec<AnyElement> = columns
                    .iter()
                    .map(|column| {
                        self.table_cell(*column, row, &handle, cx)
                            .into_any_element()
                    })
                    .collect();
                let row_id = SharedString::from(format!("row:{}", handle.id));
                div()
                    .id(row_id)
                    .test_support()
                    .aria_selected(selected)
                    .when(selected, |row| row.bg(Tokens::secondary()))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(resource) = this.table_row(&handle) {
                            this.open_resource(resource, window, cx);
                        }
                    }))
                    .flex()
                    .border_b_1()
                    .border_color(Tokens::border())
                    // A watch notice added or changed this row (`row_changes.rs`).
                    .when_some(tint, |row, tint| row.bg(Tokens::primary().opacity(tint)))
                    // `TableRow.svelte`: `transition-colors` to the hover color.
                    .child(
                        crate::control_motion::hover_fill(
                            gpui_kit::transparent_black(),
                            Tokens::muted().opacity(0.6),
                        )
                        .under_border(0., 0., 1., 0.),
                    )
                    .children(cells)
                    .into_any_element()
            }
        }
    }

    pub(super) fn with_table_order<T>(&self, read: impl FnOnce(&[usize]) -> T) -> T {
        let grouping = self.persisted.preferences.resource_grouping;
        if self.table_sort == table_sort::Sort::default() && grouping != ResourceGrouping::Owner {
            read(self.visible.order(grouping == ResourceGrouping::Flat))
        } else {
            let order = self.visible.cached_order(
                self.table_sort,
                grouping,
                self.metrics.revision,
                |row| self.usage(row),
            );
            read(&order)
        }
    }

    pub(super) fn table_panel(&mut self, width: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let _profile = crate::frame_profile::scope("table", "build");
        let view = TableView {
            page: self.table_page,
            sort: self.table_sort,
            collapsed: &self.collapsed_groups,
            selected: self.detail.resource(),
        };
        let page = std::rc::Rc::new(self.with_table_order(|order| {
            project_table_page(
                &self.visible,
                &view,
                order,
                self.persisted.preferences.resource_grouping,
            )
        }));
        self.observe_row_changes(&page.rows, cx);
        self.table_page = self.table_page.min(page.page_count - 1);
        let contexts = self.workspace_contexts().len();
        let mut columns = self.columns(&page.rows, contexts > 1);
        if width < 1100.
            && self.persisted.preferences.resource_grouping == ResourceGrouping::OwnerKind
            && page
                .entries
                .iter()
                .any(|entry| matches!(entry, Entry::Group { .. }))
        {
            columns.retain(|col| match col {
                Column::Kind => self.table_sort.column == table_sort::Column::Kind,
                Column::Owner => false,
                _ => true,
            });
        }
        // Each page row's id, formatted once for the row's cells and controls.
        let ids: std::rc::Rc<[SharedString]> = page
            .rows
            .iter()
            .map(|&index| SharedString::from(resource_id(&self.visible.all_rows()[index])))
            .collect();
        // Drop the focus handles of controls that left the page.
        let mut live: std::collections::HashSet<String> = ids
            .iter()
            .flat_map(|id| [id.to_string(), pin_id_of(id)])
            .collect();
        live.extend(page.entries.iter().filter_map(|entry| match entry {
            Entry::Group { key, .. } | Entry::Type { key, .. } => Some(group_row_id(key)),
            Entry::Row(_) => None,
        }));
        live.extend(columns.iter().map(|column| sort_id(*column)));
        self.table_focus
            .get_mut()
            .retain(|id, _| id.starts_with("grouping:") || live.contains(id));
        let min_width: f32 = columns.iter().map(|column| column.width()).sum();
        let header = div()
            .flex_none()
            .h(px(sticky::HEADER))
            .flex()
            .items_center()
            .bg(Tokens::card())
            .border_b_2()
            .border_color(Tokens::border())
            .children(columns.iter().map(|column| self.header_cell(*column, cx)));
        let mut body = Vec::new();
        if page.entries.is_empty() {
            body.push(
                div()
                    .id("empty")
                    .test_support()
                    .p(px(32.))
                    .flex()
                    .justify_center()
                    .child(ui::muted(ui::sm(
                        "No resources match current scope and filters.",
                    )))
                    .into_any_element(),
            );
        }
        // Live updates can reorder the rows while the user is reading elsewhere.
        // Only a new selection or an explicit table action requests a reveal.
        let selected = self.detail.resource();
        if !matches!((&self.table_scroll.revealed, selected),
            (Some(identity), Some(row)) if identity.matches(row))
        {
            self.table_scroll.revealed = None;
        }
        let mut reveal = None;
        let body = if page.entries.is_empty() {
            div().child(header).children(body).into_any_element()
        } else {
            let heights: Vec<u64> = page
                .entries
                .iter()
                .map(|entry| match entry {
                    Entry::Row(index) => {
                        row_height_key(&self.visible.all_rows()[page.rows[*index]])
                    }
                    _ => super::windowed::row_id(std::mem::discriminant(entry)),
                })
                .collect();
            if self.table_scroll.revealed.is_none()
                && let (Some(row), Some(i)) = (selected, page.selected_row)
                && let Some(index) = page
                    .entries
                    .iter()
                    .position(|entry| matches!(entry, Entry::Row(index) if *index == i))
            {
                self.table_scroll.revealed = Some(SelectionIdentity::from(row));
                reveal = Some((index, heights.clone()));
            }
            if let Some(tops) = self.table_rows.fixed_tops(0, &heights) {
                let owner = cx.entity();
                let page = page.clone();
                let ids = ids.clone();
                sticky::rows(tops, header, page.clone(), move |index, _, app| {
                    owner.update(app, |this, cx| {
                        this.table_entry(&page, &columns, &ids, index, cx)
                    })
                })
                .into_any_element()
            } else {
                div()
                    .child(header)
                    .child(self.table_rows.rows(0, heights, cx.entity_id(), |index| {
                        self.table_entry(&page, &columns, &ids, index, cx)
                    }))
                    .into_any_element()
            }
        };
        let page_index = self.table_page;
        let page_count = page.page_count;
        let context_count = if contexts > 1 {
            format!(" · {contexts} contexts")
        } else {
            String::new()
        };
        let summary = format!(
            "{} resources{context_count} · page {} of {}",
            page.total,
            page_index + 1,
            page_count
        );
        let pager_button = |id: &'static str, label: &'static str, enabled: bool| {
            ui::outline_button()
                .id(id)
                .test_support()
                .h(px(24.))
                .px(px(8.))
                .when(!enabled, |button| button.opacity(0.5))
                .when(enabled, |button| button.cursor_pointer())
                .child(ui::medium(ui::xs(label)))
        };
        ui::card()
            .size_full()
            .shadow_sm()
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap(px(8.))
                    .px(px(12.))
                    .py(px(10.))
                    .border_b_1()
                    .border_color(Tokens::border())
                    .child(
                        div()
                            .flex_grow(1.)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(ui::icon("table-2", 16., Tokens::muted_foreground()))
                                    .child(ui::semibold(ui::sm("Resource Table"))),
                            )
                            .child(
                                ui::muted(ui::xs(summary.clone()))
                                    .id("resource-table-summary")
                                    .test_support()
                                    .aria_label(summary)
                                    .mt(px(2.)),
                            ),
                    )
                    .child(self.grouping_controls(cx))
                    .child(
                        ui::ghost_icon("panel-right-close", 28., 14.)
                            .id("panel-control:Collapse resource table")
                            .test_support()
                            .aria_label("Collapse resource table")
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_panel_open(Panel::Table, false);
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .id("resource-table")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .overflow_scroll()
                    .track_scroll(&self.table_scroll.handle)
                    .child(
                        div()
                            .min_w(px(min_width))
                            .flex_none()
                            .flex()
                            .flex_col()
                            .child(body)
                            .when_some(reveal, |content, (index, heights)| {
                                // The first render of a grouping measures new header heights.
                                // Read the virtual row bounds after the body has been measured.
                                let page = page.clone();
                                let rows = self.table_rows.clone();
                                let scroll = self.table_scroll.handle.clone();
                                content.on_children_prepainted(move |bounds, window, _| {
                                    let Some(tops) = rows.fixed_tops(0, &heights) else {
                                        return;
                                    };
                                    let viewport = window.content_mask().bounds;
                                    let top = bounds[0].top() + px(sticky::HEADER + tops[index]);
                                    let bottom =
                                        bounds[0].top() + px(sticky::HEADER + tops[index + 1]);
                                    let visible_top = viewport.top()
                                        + px(sticky::inset(&page.entries, &tops, index));
                                    if top < visible_top || bottom > viewport.bottom() {
                                        let mut offset = scroll.offset();
                                        offset.y += if top < visible_top {
                                            visible_top - top
                                        } else {
                                            viewport.bottom() - bottom
                                        };
                                        scroll.set_offset(offset);
                                        window.refresh();
                                    }
                                })
                            })
                            .id("table-content")
                            .test_support(),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(12.))
                    .py(px(8.))
                    .border_t_1()
                    .border_color(Tokens::border())
                    .child(
                        pager_button("previous-page", "Previous", page_index > 0).on_click(
                            cx.listener(|this, _, _, cx| {
                                if this.table_page > 0 {
                                    this.table_page -= 1;
                                    this.table_scroll.revealed = None;
                                    cx.notify();
                                }
                            }),
                        ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .child(
                                ui::muted(ui::xs(format!("{} total rows", page.total)))
                                    .id("table-total")
                                    .test_support()
                                    .aria_label(format!("{} total rows", page.total))
                                    .flex_1()
                                    .flex()
                                    .justify_center(),
                            )
                            .child(
                                ui::muted(ui::xs(format!(
                                    "Page {} of {}",
                                    page_index + 1,
                                    page_count
                                )))
                                .id("table-page")
                                .test_support()
                                .aria_label(format!("Page {} of {}", page_index + 1, page_count))
                                .flex_1()
                                .flex()
                                .justify_center(),
                            ),
                    )
                    .child(
                        pager_button("next-page", "Next", page_index + 1 < page_count).on_click(
                            cx.listener(move |this, _, _, cx| {
                                if this.table_page + 1 < page_count {
                                    this.table_page += 1;
                                    this.table_scroll.revealed = None;
                                    cx.notify();
                                }
                            }),
                        ),
                    ),
            )
    }
}
