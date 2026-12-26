//! The table's header and rows as a view of their own, which GPUI replays while
//! nothing they show changes. A map pulse, a keystroke in the search box or a
//! watch event for a row on another page then costs the table no row building,
//! layout or paint.
//!
//! The view sits exactly where the clipped rows block sat. That block already
//! lays out its rows as a separate root at its snapped bounds, so the boundary
//! moves no pixel. What the rows read must be in `PageInputs`, `Prepared` or
//! `Appearance`.
//! The rows are drawn afresh in every frame while:
//! - a row's change tint fades,
//! - the pointer is over the table, so hover always follows this frame's hit test,
//! - GPUI refreshes the window, as focus changes and clicks do.

use super::super::Inspector;
use super::super::table_columns::{Column, resource_id};
use super::super::table_controls::{group_row_id, pin_id_of, sort_id};
use super::super::table_status::row_height_key;
use super::super::windowed::row_id;
use super::declared::DeclaredColumns;
use super::select::{SELECT_PAGE_ID, select_id_of};
use super::{RowHandle, sticky};
use crate::model::{Entry, RowsId, SelectionIdentity, TablePage, TableView, project_table_page};
use crate::preferences::{ResourceGrouping, TimestampTimezone};
use crate::table_sort::{self, Sort};
use crate::theme::Tokens;
use gpui_kit::{
    AnyElement, AnyView, AppContext, Context, Div, ElementId, Entity, Pixels, Render, SharedString,
    StyleRefinement, WeakEntity, Window, div, prelude::*, px,
};
use kubecove_lib::models::ResourceSummary;
use std::collections::HashSet;
use std::rc::Rc;

/// The inputs a page is projected from. Equal inputs project an equal page.
struct PageInputs {
    rows_revision: (RowsId, u64),
    visible_generation: u64,
    order_generation: u64,
    page: usize,
    sort: Sort,
    grouping: ResourceGrouping,
    metrics_revision: u64,
    narrow: bool,
    multi_context: bool,
    collapsed_groups: HashSet<String>,
    selected: Option<SelectionIdentity>,
}

impl PageInputs {
    fn of(inspector: &Inspector, narrow: bool, multi_context: bool) -> Self {
        Self {
            rows_revision: inspector.visible.source().revision(),
            visible_generation: inspector.visible.generation(),
            order_generation: inspector.visible.order_generation(),
            page: inspector.table_page,
            sort: inspector.table_sort.clone(),
            grouping: inspector.persisted.preferences.resource_grouping,
            metrics_revision: inspector.metrics.revision,
            narrow,
            multi_context,
            collapsed_groups: inspector.collapsed_groups.clone(),
            selected: inspector.detail.resource().map(SelectionIdentity::from),
        }
    }

    /// Whether `of` would give these inputs again, without copying them.
    fn are_current(&self, inspector: &Inspector, narrow: bool, multi_context: bool) -> bool {
        self.selects(inspector.detail.resource())
            && self.rows_revision == inspector.visible.source().revision()
            && self.visible_generation == inspector.visible.generation()
            && self.order_generation == inspector.visible.order_generation()
            && self.page == inspector.table_page
            && self.sort == inspector.table_sort
            && self.grouping == inspector.persisted.preferences.resource_grouping
            && self.metrics_revision == inspector.metrics.revision
            && self.narrow == narrow
            && self.multi_context == multi_context
            && self.collapsed_groups == inspector.collapsed_groups
    }

    fn selects(&self, resource: Option<&ResourceSummary>) -> bool {
        match (&self.selected, resource) {
            (None, None) => true,
            (Some(identity), Some(row)) => identity.matches(row),
            _ => false,
        }
    }
}

/// The page the table shows, kept until one of its inputs changes.
pub(super) struct Prepared {
    inputs: PageInputs,
    /// Equal for two pages whose header and rows show the same.
    content_id: u64,
    pub page: TablePage<usize>,
    pub columns: Vec<Column>,
    /// The columns the listed custom kind declares, before `Column::Age`.
    pub declared: DeclaredColumns,
    /// Each page row's `resource_id`, in `page.rows` order, formatted once for
    /// the row's cells and controls.
    pub ids: Vec<SharedString>,
    /// Each entry's height key.
    pub heights: Vec<u64>,
    pub min_width: f32,
}

impl Prepared {
    /// Whether the page draws the row with this `resource_id`. A collapsed group hides its rows.
    fn draws(&self, id: &SharedString) -> bool {
        let row = self.ids.iter().position(|own| own == id);
        row.is_some_and(|row| self.page.entries.contains(&Entry::Row(row)))
    }

    /// The entry and row of each row the page draws, in table order. A collapsed group hides its rows.
    pub fn drawn_rows<'a>(
        &'a self,
        rows: &'a [ResourceSummary],
    ) -> impl DoubleEndedIterator<Item = (usize, RowHandle)> + 'a {
        let entries = self.page.entries.iter().enumerate();
        entries.filter_map(move |(entry, own)| {
            let Entry::Row(row) = own else {
                return None;
            };
            let index = self.page.rows[*row];
            let handle = RowHandle {
                index,
                id: self.ids[*row].clone(),
                api_version: rows[index].api_version.clone(),
            };
            Some((entry, handle))
        })
    }

    /// Whether `next` shows what this page shows: the same header, entries and
    /// rows, none of which a patch has replaced since.
    fn shows_same_as(&self, next: &Self, inspector: &Inspector) -> bool {
        let (rows_id, revision) = self.inputs.rows_revision;
        let (next_rows_id, _) = next.inputs.rows_revision;
        let source = inspector.visible.source();

        rows_id == next_rows_id
            && self.inputs.sort == next.inputs.sort
            && self.inputs.metrics_revision == next.inputs.metrics_revision
            && self.columns == next.columns
            && self.declared == next.declared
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

/// Everything that decides how the rows look, their page included.
#[derive(PartialEq)]
struct Appearance {
    content_id: u64,
    tops: Rc<[f32]>,
    pinned: Vec<bool>,
    returned: Option<SharedString>,
    /// Changes with the bulk selection.
    selection: u64,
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

impl Appearance {
    /// The tint and the hover follow the clock and the pointer, which are not held here.
    fn changes_every_frame(&self) -> bool {
        self.fading || self.hovered
    }
}

#[derive(Default)]
pub(in crate::inspector) struct RowsState {
    prepared: Option<Rc<Prepared>>,
    last_content_id: u64,
    view: Option<Entity<RowsView>>,
    /// How the view's rows were last drawn, or `None` while the view is not in use.
    drawn: Option<Appearance>,
    /// Counts the frames that must draw the rows afresh, modulo `REDRAW_MARKS`.
    redraws: u16,
}

impl RowsState {
    fn next_content_id(&mut self) -> u64 {
        self.last_content_id += 1;
        self.last_content_id
    }
}

const REDRAW_MARKS: u16 = 1024;

/// GPUI replays a view only under the text style it was drawn with, so a new
/// size draws the rows in this frame and keeps them for the next. A notification
/// would come too late for this frame. Every text in the rows sets its own size
/// (`ui::text`), so none shows this one.
fn redraw_text_size(redraws: u16) -> Pixels {
    px(16. + f32::from(redraws) / 65536.)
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
            .update(cx, |owner, cx| owner.table_header(&prepared, cx))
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
    /// The page as the rows stand now. A watch patch can move rows between a render and the input
    /// that follows it.
    pub(super) fn current_page(&mut self) -> Option<Rc<Prepared>> {
        let drawn = self.table_scroll.rows.prepared.as_ref()?;
        let (narrow, multi_context) = (drawn.inputs.narrow, drawn.inputs.multi_context);
        Some(self.prepared_table(narrow, multi_context))
    }

    /// Whether the table's page, as it is now, has the row with this `resource_id`.
    pub(in crate::inspector) fn table_draws(&mut self, id: &SharedString) -> bool {
        self.current_page().is_some_and(|page| page.draws(id))
    }

    /// The page the table shows. `narrow` drops the columns that the group rows
    /// repeat.
    pub(super) fn prepared_table(&mut self, narrow: bool, multi_context: bool) -> Rc<Prepared> {
        if let Some(prepared) = &self.table_scroll.rows.prepared
            && prepared.inputs.are_current(self, narrow, multi_context)
        {
            return prepared.clone();
        }

        let mut prepared = self.prepare_table(narrow, multi_context);
        let unchanged_content = self
            .table_scroll
            .rows
            .prepared
            .take()
            .filter(|previous| previous.shows_same_as(&prepared, self))
            .map(|previous| previous.content_id);
        prepared.content_id =
            unchanged_content.unwrap_or_else(|| self.table_scroll.rows.next_content_id());
        self.drop_departed_controls(&prepared);

        let prepared = Rc::new(prepared);
        self.table_scroll.rows.prepared = Some(prepared.clone());
        prepared
    }

    /// Projects the page afresh. The caller sets its `content_id`.
    fn prepare_table(&mut self, narrow: bool, multi_context: bool) -> Prepared {
        let grouping = self.persisted.preferences.resource_grouping;
        let view = TableView {
            page: self.table_page,
            sort: self.table_sort.clone(),
            collapsed: &self.collapsed_groups,
            selected: self.detail.resource(),
        };
        let page = self
            .with_table_order(|order| project_table_page(&self.visible, &view, order, grouping));
        self.table_page = self.table_page.min(page.page_count - 1);

        let columns = self.page_columns(&page, narrow, multi_context);
        let declared = DeclaredColumns::of(self.visible.iter());
        let rows = self.visible.all_rows();
        let ids = page
            .rows
            .iter()
            .map(|&index| SharedString::from(resource_id(&rows[index])))
            .collect();
        let heights = page
            .entries
            .iter()
            .map(|entry| match entry {
                Entry::Row(index) => row_height_key(&rows[page.rows[*index]]),
                _ => row_id(std::mem::discriminant(entry)),
            })
            .collect();

        Prepared {
            inputs: PageInputs::of(self, narrow, multi_context),
            content_id: 0,
            ids,
            heights,
            min_width: columns.iter().map(|column| column.width()).sum::<f32>() + declared.width(),
            columns,
            declared,
            page,
        }
    }

    fn page_columns(
        &self,
        page: &TablePage<usize>,
        narrow: bool,
        multi_context: bool,
    ) -> Vec<Column> {
        let mut columns = self.columns(&page.rows, multi_context);
        let hides_repeated_columns = narrow
            && self.persisted.preferences.resource_grouping == ResourceGrouping::OwnerKind
            && page
                .entries
                .iter()
                .any(|entry| matches!(entry, Entry::Group { .. }));

        if hides_repeated_columns {
            columns.retain(|column| match column {
                Column::Kind => self.table_sort.column == table_sort::Column::Kind,
                Column::Owner => false,
                _ => true,
            });
        }

        columns
    }

    /// Drops the focus handles of controls that left the page.
    fn drop_departed_controls(&mut self, prepared: &Prepared) {
        let mut live_ids: HashSet<String> = prepared
            .ids
            .iter()
            .flat_map(|id| [id.to_string(), pin_id_of(id), select_id_of(id)])
            .collect();
        live_ids.insert(SELECT_PAGE_ID.to_owned());
        live_ids.extend(
            prepared
                .page
                .entries
                .iter()
                .filter_map(|entry| match entry {
                    Entry::Group { key, .. } | Entry::Type { key, .. } => Some(group_row_id(key)),
                    Entry::Row(_) => None,
                }),
        );
        live_ids.extend(prepared.columns.iter().map(|column| sort_id(*column)));
        live_ids.extend(
            prepared
                .declared
                .items
                .iter()
                .map(|column| column.sort_id()),
        );

        self.table_focus
            .get_mut()
            .retain(|id, _| id.starts_with("grouping:") || live_ids.contains(id));
    }

    pub(super) fn table_header(&self, prepared: &Prepared, cx: &mut Context<Self>) -> Div {
        let mut cells = Vec::new();
        let (declared, sort) = (&prepared.declared, self.effective_sort());
        for column in &prepared.columns {
            if *column == Column::Age {
                for own in &declared.items {
                    cells.push(self.declared_header(declared, own, &sort, cx));
                }
            }
            cells.push(if *column == Column::Select {
                self.select_page_cell(prepared, cx)
            } else {
                self.header_cell(*column, &sort, cx)
            });
        }
        div()
            .flex_none()
            .h(px(sticky::HEADER))
            .flex()
            .items_center()
            .bg(Tokens::card())
            .border_b_2()
            .border_color(Tokens::border())
            .children(cells)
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
        self.table_scroll.rows.drawn = None;
        let rows = self
            .table_rows
            .rows(0, prepared.heights.clone(), cx.entity_id(), |index| {
                self.table_entry(prepared, index, cx)
            });
        div()
            .child(self.table_header(prepared, cx))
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
        let height = sticky::height(&tops);
        let appearance = self.rows_appearance(prepared, tops.clone(), window, cx);

        let state = &mut self.table_scroll.rows;
        if appearance.changes_every_frame() || state.drawn.as_ref() != Some(&appearance) {
            state.redraws = (state.redraws + 1) % REDRAW_MARKS;
            state.drawn = Some(appearance);
            let shown = Some((prepared.clone(), tops));
            view.update(cx, |view, _| view.shown = shown);
        }
        let text_size = redraw_text_size(state.redraws);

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
            .text_size(text_size)
            .child(rows)
            .into_any_element()
    }

    fn rows_appearance(
        &self,
        prepared: &Prepared,
        tops: Rc<[f32]>,
        window: &Window,
        cx: &Context<Self>,
    ) -> Appearance {
        let preferences = &self.persisted.preferences;
        let rows = self.visible.all_rows();
        let table_bounds = self.table_scroll.handle.bounds();

        Appearance {
            content_id: prepared.content_id,
            tops,
            pinned: prepared
                .page
                .rows
                .iter()
                .map(|&index| self.resource_pinned(&rows[index]))
                .collect(),
            returned: self.table_scroll.returned.clone(),
            selection: self.table_scroll.bulk.revision(),
            exact_timestamps: preferences.show_exact_timestamps,
            timezone: preferences.timestamp_timezone,
            updates_current: self.table_updates_current(),
            fading: self.row_changes.fading(),
            hovered: table_bounds.contains(&window.mouse_position()),
            keyboard: window.last_input_was_keyboard(),
            window_active: window.is_window_active(),
            reduced_motion: cx.reduce_motion(),
        }
    }
}
