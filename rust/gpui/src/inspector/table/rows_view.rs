//! The table's header and rows as a view of their own, which GPUI replays while
//! nothing they show changes. A map pulse, a keystroke in the search box or a
//! watch event for a row on another page then costs the table no row building,
//! layout or paint.
//!
//! The view sits exactly where the clipped rows block sat. That block already
//! lays out its rows as a separate root at its snapped bounds, so the boundary
//! moves no pixel. What the rows read must be in `Stamp`, `Prepared` or `Key`.
//! The rows are drawn afresh in every frame while:
//! - a row's change tint fades,
//! - the pointer is over the table, so hover always follows this frame's hit test,
//! - GPUI refreshes the window, as focus changes and clicks do.

use super::super::Inspector;
use super::super::table_columns::{Column, resource_id};
use super::super::table_controls::{group_row_id, pin_id_of, sort_id};
use super::super::table_status::row_height_key;
use super::super::windowed::row_id;
use super::sticky;
use crate::model::{Entry, RowsId, SelectionIdentity, TablePage, TableView, project_table_page};
use crate::preferences::{ResourceGrouping, TimestampTimezone};
use crate::table_sort::{self, Sort};
use crate::theme::Tokens;
use gpui_kit::{
    AnyElement, AnyView, AppContext, Context, Div, ElementId, Entity, Render, SharedString,
    StyleRefinement, WeakEntity, Window, div, prelude::*, px,
};
use std::collections::HashSet;
use std::rc::Rc;

/// The inputs a page is projected from. An equal stamp projects an equal page.
struct Stamp {
    rows: (RowsId, u64),
    generation: u64,
    order: u64,
    page: usize,
    sort: Sort,
    grouping: ResourceGrouping,
    metrics: u64,
    narrow: bool,
    multi_context: bool,
    collapsed: HashSet<String>,
    selected: Option<SelectionIdentity>,
}

impl Stamp {
    fn holds(&self, inspector: &Inspector, narrow: bool, multi_context: bool) -> bool {
        let selected = match (&self.selected, inspector.detail.resource()) {
            (None, None) => true,
            (Some(identity), Some(row)) => identity.matches(row),
            _ => false,
        };
        selected
            && self.rows == inspector.visible.source().revision()
            && self.generation == inspector.visible.generation()
            && self.order == inspector.visible.order_generation()
            && self.page == inspector.table_page
            && self.sort == inspector.table_sort
            && self.grouping == inspector.persisted.preferences.resource_grouping
            && self.metrics == inspector.metrics.revision
            && self.narrow == narrow
            && self.multi_context == multi_context
            && self.collapsed == inspector.collapsed_groups
    }
}

/// The page the table shows, kept until a `Stamp` input changes.
pub(super) struct Prepared {
    stamp: Stamp,
    /// Equal for two pages whose header and rows show the same.
    content: u64,
    pub page: TablePage<usize>,
    pub columns: Vec<Column>,
    /// Each page row's `resource_id`, in `page.rows` order, formatted once for
    /// the row's cells and controls.
    pub ids: Vec<SharedString>,
    /// Each entry's height key.
    pub heights: Vec<u64>,
    pub min_width: f32,
}

impl Prepared {
    /// Whether `next` shows what this page shows: the same header, entries and
    /// rows, none of which a patch has replaced since.
    fn shows(&self, next: &Self, inspector: &Inspector) -> bool {
        let (rows, revision) = self.stamp.rows;
        let source = inspector.visible.source();
        rows == next.stamp.rows.0
            && self.stamp.sort == next.stamp.sort
            && self.stamp.metrics == next.stamp.metrics
            && self.columns == next.columns
            && self.page.rows == next.page.rows
            && self.page.selected_row == next.page.selected_row
            && self.page.entries == next.page.entries
            && !next
                .page
                .rows
                .iter()
                .any(|&index| source.replaced_since(index, revision))
    }
}

/// What the rows show besides their page.
#[derive(PartialEq)]
struct Key {
    content: u64,
    tops: Rc<[f32]>,
    pinned: Vec<bool>,
    exact_timestamps: bool,
    timezone: TimestampTimezone,
    updates_current: bool,
    fading: bool,
    hovered: bool,
    /// Focus rings show only after keyboard input.
    keyboard: bool,
    window_active: bool,
    reduced_motion: bool,
}

#[derive(Default)]
pub(in crate::inspector) struct RowsState {
    prepared: Option<Rc<Prepared>>,
    contents: u64,
    view: Option<Entity<RowsView>>,
    key: Option<Key>,
    /// Changes with each frame that must draw the rows afresh.
    revision: u16,
}

pub(super) struct RowsView {
    owner: WeakEntity<Inspector>,
    shown: Option<(Rc<Prepared>, Rc<[f32]>)>,
}

impl Render for RowsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _profile = crate::frame_profile::scope("table", "rows_render");
        let Some((prepared, tops)) = self.shown.clone() else {
            return div().into_any_element();
        };
        let Ok(header) = self
            .owner
            .update(cx, |owner, cx| owner.table_header(&prepared.columns, cx))
        else {
            return div().into_any_element();
        };
        let owner = self.owner.clone();
        sticky::rows(tops, header, prepared, move |prepared, index, app| {
            owner
                .update(app, |owner, cx| owner.table_entry(prepared, index, cx))
                .unwrap_or_else(|_| div().into_any_element())
        })
        .into_any_element()
    }
}

impl Inspector {
    /// The page the table shows. `narrow` drops the columns that the group rows
    /// repeat.
    pub(super) fn prepared_table(&mut self, narrow: bool, multi_context: bool) -> Rc<Prepared> {
        let previous = self.table_scroll.rows.prepared.take();
        if let Some(prepared) = &previous
            && prepared.stamp.holds(self, narrow, multi_context)
        {
            let prepared = prepared.clone();
            self.table_scroll.rows.prepared = previous;
            return prepared;
        }
        let mut prepared = self.prepare_table(narrow, multi_context);
        prepared.content = match &previous {
            Some(previous) if previous.shows(&prepared, self) => previous.content,
            _ => {
                self.table_scroll.rows.contents += 1;
                self.table_scroll.rows.contents
            }
        };
        self.drop_departed_controls(&prepared);
        let prepared = Rc::new(prepared);
        self.table_scroll.rows.prepared = Some(prepared.clone());
        prepared
    }

    fn prepare_table(&mut self, narrow: bool, multi_context: bool) -> Prepared {
        let grouping = self.persisted.preferences.resource_grouping;
        let view = TableView {
            page: self.table_page,
            sort: self.table_sort,
            collapsed: &self.collapsed_groups,
            selected: self.detail.resource(),
        };
        let page = self
            .with_table_order(|order| project_table_page(&self.visible, &view, order, grouping));
        self.table_page = self.table_page.min(page.page_count - 1);
        let mut columns = self.columns(&page.rows, multi_context);
        if narrow
            && grouping == ResourceGrouping::OwnerKind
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
        let rows = self.visible.all_rows();
        Prepared {
            stamp: Stamp {
                rows: self.visible.source().revision(),
                generation: self.visible.generation(),
                order: self.visible.order_generation(),
                page: self.table_page,
                sort: self.table_sort,
                grouping,
                metrics: self.metrics.revision,
                narrow,
                multi_context,
                collapsed: self.collapsed_groups.clone(),
                selected: self.detail.resource().map(SelectionIdentity::from),
            },
            content: 0,
            ids: page
                .rows
                .iter()
                .map(|&index| SharedString::from(resource_id(&rows[index])))
                .collect(),
            heights: page
                .entries
                .iter()
                .map(|entry| match entry {
                    Entry::Row(index) => row_height_key(&rows[page.rows[*index]]),
                    _ => row_id(std::mem::discriminant(entry)),
                })
                .collect(),
            min_width: columns.iter().map(|column| column.width()).sum(),
            columns,
            page,
        }
    }

    /// Drops the focus handles of controls that left the page.
    fn drop_departed_controls(&mut self, prepared: &Prepared) {
        let mut live: HashSet<String> = prepared
            .ids
            .iter()
            .flat_map(|id| [id.to_string(), pin_id_of(id)])
            .collect();
        live.extend(
            prepared
                .page
                .entries
                .iter()
                .filter_map(|entry| match entry {
                    Entry::Group { key, .. } | Entry::Type { key, .. } => Some(group_row_id(key)),
                    Entry::Row(_) => None,
                }),
        );
        live.extend(prepared.columns.iter().map(|column| sort_id(*column)));
        self.table_focus
            .get_mut()
            .retain(|id, _| id.starts_with("grouping:") || live.contains(id));
    }

    pub(super) fn table_header(&self, columns: &[Column], cx: &mut Context<Self>) -> Div {
        div()
            .flex_none()
            .h(px(sticky::HEADER))
            .flex()
            .items_center()
            .bg(Tokens::card())
            .border_b_2()
            .border_color(Tokens::border())
            .children(columns.iter().map(|column| self.header_cell(*column, cx)))
    }

    fn rows_view(&mut self, cx: &mut Context<Self>) -> Entity<RowsView> {
        let owner = cx.weak_entity();
        self.table_scroll
            .rows
            .view
            .get_or_insert_with(|| cx.new(|_| RowsView { owner, shown: None }))
            .clone()
    }

    /// Rows whose heights are still unmeasured, under the view's id, so a row's
    /// element state stays in place when the view takes over.
    pub(super) fn unmeasured_rows(
        &mut self,
        prepared: &Prepared,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view = self.rows_view(cx).entity_id();
        self.table_scroll.rows.key = None;
        let rows = self
            .table_rows
            .rows(0, prepared.heights.clone(), cx.entity_id(), |index| {
                self.table_entry(prepared, index, cx)
            });
        div()
            .child(self.table_header(&prepared.columns, cx))
            .child(div().id(ElementId::View(view)).child(rows))
            .into_any_element()
    }

    /// The header and rows of `prepared`, whose entries start at `tops`.
    pub(super) fn cached_rows(
        &mut self,
        prepared: &Rc<Prepared>,
        tops: Vec<f32>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view = self.rows_view(cx);
        let tops: Rc<[f32]> = tops.into();
        let preferences = &self.persisted.preferences;
        let rows = self.visible.all_rows();
        let key = Key {
            content: prepared.content,
            tops: tops.clone(),
            pinned: prepared
                .page
                .rows
                .iter()
                .map(|&index| self.resource_pinned(&rows[index]))
                .collect(),
            exact_timestamps: preferences.show_exact_timestamps,
            timezone: preferences.timestamp_timezone,
            updates_current: self.table_updates_current(),
            fading: self.row_changes.fading(),
            hovered: self
                .table_scroll
                .handle
                .bounds()
                .contains(&window.mouse_position()),
            keyboard: window.last_input_was_keyboard(),
            window_active: window.is_window_active(),
            reduced_motion: cx.reduce_motion(),
        };
        let height = sticky::height(&tops);
        let state = &mut self.table_scroll.rows;
        if key.fading || key.hovered || state.key.as_ref() != Some(&key) {
            state.revision = (state.revision + 1) % 1024;
            state.key = Some(key);
            let shown = Some((prepared.clone(), tops));
            view.update(cx, |view, _| view.shown = shown);
        }
        let rows = if window.is_a11y_active() {
            // A replayed view adds no accessibility nodes.
            view.into_any_element()
        } else {
            AnyView::from(view)
                .cached(StyleRefinement::default().size_full())
                .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .flex_none()
            .h(px(height))
            // GPUI replays a view only under the text style it was drawn with, so a
            // new size draws the rows in this frame and keeps them for the next. A
            // notification here would come too late for this frame. Every text in
            // the rows sets its own size (`ui::text`), so none shows this one.
            .text_size(px(16. + f32::from(self.table_scroll.rows.revision) / 65536.))
            .child(rows)
            .into_any_element()
    }
}
