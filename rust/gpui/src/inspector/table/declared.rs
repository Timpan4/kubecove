//! The columns a custom resource's served version declares, mirroring
//! `declaredTableColumns` in `src/lib/printer-columns.ts`. They stand between
//! the Owner and Age columns, and a table of built-in kinds has none.

use super::super::overlay_motion::Tooltip;
use super::super::table_columns::EMPTY;
use super::super::table_controls::sort_icon;
use super::super::{Inspector, timestamp_text};
use super::RowHandle;
use crate::table_sort::{Column as SortColumn, PrinterSort, Sort};
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui;
use gpui_kit::{Context, Div, FontWeight, SharedString, div, prelude::*, px};
use kubecove_lib::models::{
    PrinterCell, PrinterColumn, PrinterColumnType, PrinterUnavailable, ResourceSummary,
};
use std::collections::BTreeSet;
use std::sync::Arc;

const BUILT_IN_HEADERS: [&str; 11] = [
    "Name",
    "Status",
    "Context",
    "Namespace",
    "Kind",
    "Ready",
    "Restarts",
    "CPU",
    "Memory",
    "Owner",
    "Age",
];

#[derive(PartialEq)]
pub(super) struct DeclaredColumn {
    definition: PrinterColumn,
    pub sort: PrinterSort,
    /// `printer:<type>:<name>`, which tells it from a generic column's label.
    key: String,
}

impl DeclaredColumn {
    fn new(definition: &PrinterColumn) -> Self {
        Self {
            sort: PrinterSort::of(definition),
            key: PrinterSort::of(definition).stored(),
            definition: definition.clone(),
        }
    }

    fn is(&self, other: &PrinterColumn) -> bool {
        self.definition.name == other.name && self.definition.column_type == other.column_type
    }

    pub fn width(&self) -> f32 {
        match self.definition.column_type {
            PrinterColumnType::String => 140.,
            _ => 90.,
        }
    }

    /// The element id of the column's sort header.
    pub fn sort_id(&self) -> String {
        format!("sort:{}", self.key)
    }

    /// The column's name, with its type when another header of the table has
    /// the same name: `printerColumnLabel` on the web.
    fn label(&self, columns: &[Self]) -> String {
        let PrinterColumn {
            name, column_type, ..
        } = &self.definition;
        let is_shared = BUILT_IN_HEADERS.contains(&name.as_str())
            || (columns.iter()).any(|other| other.definition.name == *name && other != self);
        if !is_shared {
            return name.clone();
        }
        let column_type = match column_type {
            PrinterColumnType::Integer => "integer",
            PrinterColumnType::Number => "number",
            PrinterColumnType::String => "string",
            PrinterColumnType::Boolean => "boolean",
            PrinterColumnType::Date => "date",
        };
        format!("{name} (declared {column_type})")
    }

    fn frame(&self) -> Div {
        div()
            .flex()
            .items_center()
            .px(px(10.))
            .w(px(self.width()))
            .flex_none()
            .overflow_hidden()
    }

    /// The hover text of the `cell` of `row`: `printerCellTitle` on the web.
    /// Another cluster can declare the same column with a path that `KubeCove` reads.
    fn cell_title(&self, row: &ResourceSummary, cell: Option<&PrinterCell>) -> String {
        let own = (row.printer.as_ref())
            .and_then(|printer| printer.columns.items.iter().find(|own| self.is(own)));
        match cell {
            Some(cell) if cell.truncated => format!("{} (value shortened)", cell.text),
            Some(cell) => cell.text.clone(),
            None if own.is_some_and(|own| own.unavailable) => {
                "KubeCove cannot read this column's definition".into()
            }
            None => "No value to show".into(),
        }
    }
}

#[derive(Default, PartialEq)]
pub(super) struct DeclaredColumns {
    pub items: Vec<DeclaredColumn>,
    /// Declared columns past the limit, which no row carries.
    omitted: usize,
    /// The contexts whose definition could not be read, by reason.
    unavailable: Vec<(PrinterUnavailable, BTreeSet<String>)>,
    /// How many contexts the rows come from.
    contexts: usize,
}

impl DeclaredColumns {
    /// The declared columns of a table whose rows are all one custom kind.
    /// Clusters can serve different definitions of the kind, so each
    /// contributes the columns the ones before it lack.
    pub fn of<'a>(rows: impl IntoIterator<Item = &'a ResourceSummary>) -> Self {
        let mut rows = rows.into_iter().peekable();
        let Some(first) = rows.peek().copied().filter(|row| row.dynamic == Some(true)) else {
            return Self::default();
        };
        let mut declared = Self::default();
        let mut contexts = BTreeSet::new();
        // The rows of one list share their definition, so it is read once.
        let mut read = None;
        for row in rows {
            if row.kind != first.kind || row.group != first.group {
                return Self::default();
            }
            contexts.insert(row.cluster.as_str());
            let Some(printer) = &row.printer else {
                continue;
            };
            if read.is_some_and(|(context, read)| {
                context == &row.cluster && Arc::ptr_eq(read, &printer.columns)
            }) {
                continue;
            }
            read = Some((&row.cluster, &printer.columns));
            for column in &printer.columns.items {
                if !declared.items.iter().any(|known| known.is(column)) {
                    declared.items.push(DeclaredColumn::new(column));
                }
            }
            declared.omitted = declared.omitted.max(printer.columns.omitted);
            if let Some(reason) = printer.columns.unavailable {
                let context = row.cluster.clone();
                match (declared.unavailable.iter_mut()).find(|(known, _)| *known == reason) {
                    Some((_, affected)) => {
                        affected.insert(context);
                    }
                    None => declared.unavailable.push((reason, [context].into())),
                }
            }
        }
        declared.contexts = contexts.len();
        declared
    }

    pub fn width(&self) -> f32 {
        self.items.iter().map(DeclaredColumn::width).sum()
    }

    /// The sort a table with these columns applies: by name while the chosen
    /// declared column has no header there. `effectiveResourceSort` on the web.
    fn effective_sort(&self, sort: &Sort) -> Sort {
        match &sort.column {
            SortColumn::Printer(chosen) if !self.items.iter().any(|own| own.sort == *chosen) => {
                Sort::default()
            }
            _ => sort.clone(),
        }
    }

    /// What the table summary says of declared columns it does not show: `declaredColumnsNote`.
    /// It names contexts only when their results differ.
    pub fn note(&self) -> String {
        let past = match self.omitted {
            0 => String::new(),
            1 => " · 1 more declared column not shown".into(),
            count => format!(" · {count} more declared columns not shown"),
        };
        let mut notes: Vec<_> = (self.unavailable.iter())
            .map(|(reason, affected)| {
                let scope = if affected.len() < self.contexts {
                    let affected: Vec<_> = affected.iter().map(String::as_str).collect();
                    format!(" in {}", affected.join(", "))
                } else {
                    String::new()
                };
                let reason = match reason {
                    PrinterUnavailable::Denied => {
                        "you have no permission to read this kind's definition"
                    }
                    PrinterUnavailable::TimedOut => "reading this kind's definition took too long",
                    PrinterUnavailable::Failed => "this kind's definition could not be read",
                };
                format!(" · Declared columns unavailable{scope}: {reason}")
            })
            .collect();
        notes.sort();
        past + &notes.concat()
    }
}

impl Inspector {
    /// The sort the table applies to its visible rows.
    pub(in crate::inspector) fn effective_sort(&self) -> Sort {
        match self.table_sort.column {
            SortColumn::Printer(_) => {
                DeclaredColumns::of(self.visible.iter()).effective_sort(&self.table_sort)
            }
            _ => self.table_sort.clone(),
        }
    }

    pub(super) fn declared_header(
        &self,
        columns: &DeclaredColumns,
        column: &DeclaredColumn,
        sort: &Sort,
        cx: &mut Context<Self>,
    ) -> Div {
        let sort_column = SortColumn::Printer(column.sort.clone());
        let icon = sort_icon(sort, &sort_column);
        let id = column.sort_id();
        let focus = self.table_tab_stop(&id, cx);
        let name: SharedString = column.definition.name.clone().into();
        let label = column.label(&columns.items);
        let title: SharedString = match &column.definition.description {
            Some(description) => format!("{label}: {description}").into(),
            None => label.clone().into(),
        };
        column.frame().py(px(6.)).child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .min_w_0()
                .id(SharedString::from(id))
                .test_support()
                .role(gpui_kit::Role::Button)
                .aria_label(format!("Sort by {label}"))
                .aria_description(title.clone())
                .tooltip(move |window, cx| Tooltip::new(title.clone()).build(window, cx))
                .track_focus(&focus)
                .rounded(px(4.))
                .focus_visible(|style| style.bg(Tokens::muted()))
                .cursor_pointer()
                .on_click(
                    cx.listener(move |this, _, _, cx| this.toggle_sort(sort_column.clone(), cx)),
                )
                .child(
                    ui::muted(ui::text(name, crate::design::tokens::LABEL, 16.))
                        .font_weight(FontWeight::MEDIUM)
                        .min_w_0()
                        .whitespace_nowrap()
                        .truncate(),
                )
                .child(ui::icon(icon, 12., Tokens::muted_foreground()).flex_none()),
        )
    }

    /// The row's cell under `columns.items[index]`, labeled with its text as `table_cell` does.
    pub(super) fn declared_cell(
        &self,
        columns: &DeclaredColumns,
        index: usize,
        row: &ResourceSummary,
        handle: &RowHandle,
    ) -> impl IntoElement + use<> {
        let column = &columns.items[index];
        let cell = (row.printer.as_ref()).and_then(|own| own.cell(index, &column.definition));
        let id = format!("{}:{}", column.key, handle.id);
        let time = cell.and_then(|cell| cell.time.clone());
        let text: SharedString = match cell {
            Some(cell) => self.timestamp_label(&cell.text, time.as_deref()).into(),
            None => EMPTY.into(),
        };
        let content = ui::sm(text.clone()).whitespace_nowrap().truncate();
        let title = time.unwrap_or_else(|| column.cell_title(row, cell));
        column
            .frame()
            .py(px(8.))
            .child(div().min_w_0().child(timestamp_text::with_tooltip(
                format!("value:{id}"),
                Some(title),
                content,
            )))
            .id(SharedString::from(format!("cell:{id}")))
            .test_support()
            .aria_label(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(kind: &str, group: &str, columns: &[(&str, &str)], omitted: usize) -> ResourceSummary {
        let items: Vec<_> = (columns.iter())
            .map(|(name, kind)| json!({"name": name, "type": kind}))
            .collect();
        let cells: Vec<_> = (columns.iter())
            .map(|(name, _)| json!({"text": format!("{name} value")}))
            .collect();
        serde_json::from_value(json!({
            "name": "a", "kind": kind, "group": group, "cluster": "dev", "namespace": "x",
            "age": "1d", "dynamic": true,
            "printer": {"columns": {"items": items, "omitted": omitted}, "cells": cells},
        }))
        .unwrap()
    }

    fn names(declared: &DeclaredColumns) -> Vec<&str> {
        (declared.items.iter())
            .map(|column| column.definition.name.as_str())
            .collect()
    }

    // Failure modes: a table of several kinds or API groups shows one kind's
    // columns; a second cluster's own columns are lost or a shared one repeats;
    // a value appears under another column of a differently ordered definition.
    #[test]
    fn one_custom_kind_shows_the_columns_every_cluster_declares() {
        let east = row(
            "Widget",
            "g.io",
            &[("Size", "integer"), ("Phase", "string")],
            0,
        );
        let west = row(
            "Widget",
            "g.io",
            &[("Phase", "string"), ("Size", "string")],
            3,
        );
        let declared = DeclaredColumns::of([&east, &west]);
        assert_eq!(names(&declared), ["Size", "Phase", "Size"]);
        assert_eq!(declared.note(), " · 3 more declared columns not shown");
        let west = west.printer.as_ref().unwrap();
        let texts: Vec<_> = (declared.items.iter().enumerate())
            .map(|(index, column)| {
                west.cell(index, &column.definition)
                    .map(|c| c.text.as_str())
            })
            .collect();
        assert_eq!(texts, [None, Some("Phase value"), Some("Size value")]);

        // Both Size columns say which one they are, and so does a second Status.
        let labels = |declared: &DeclaredColumns| -> Vec<String> {
            let label = |column: &DeclaredColumn| column.label(&declared.items);
            declared.items.iter().map(label).collect()
        };
        assert_eq!(
            labels(&declared),
            ["Size (declared integer)", "Phase", "Size (declared string)"]
        );
        let status = row("Widget", "g.io", &[("Status", "string")], 0);
        assert_eq!(
            labels(&DeclaredColumns::of([&status])),
            ["Status (declared string)"]
        );

        // A table that hides the sorted column goes back to name order.
        let by_size = Sort {
            column: SortColumn::Printer(declared.items[0].sort.clone()),
            desc: true,
        };
        assert_eq!(declared.effective_sort(&by_size), by_size);
        assert_eq!(
            DeclaredColumns::default().effective_sort(&by_size),
            Sort::default()
        );

        for other in [
            row("Gadget", "g.io", &[("Size", "integer")], 0),
            row("Widget", "other.io", &[("Size", "integer")], 0),
        ] {
            assert!(DeclaredColumns::of([&east, &other]).items.is_empty());
        }
        assert!(DeclaredColumns::of([]).items.is_empty());
    }

    // Failure mode: a cluster that reads the column blames its definition for a
    // missing value, or one that cannot read it reports a missing value.
    #[test]
    fn an_empty_cell_is_explained_by_its_own_clusters_definition() {
        let mut east = row("Widget", "g.io", &[("Phase", "string")], 0);
        let west = east.clone();
        let printer = Arc::make_mut(east.printer.as_mut().unwrap());
        Arc::make_mut(&mut printer.columns).items[0].unavailable = true;
        for rows in [[&east, &west], [&west, &east]] {
            let declared = DeclaredColumns::of(rows);
            let title = |row| declared.items[0].cell_title(row, None);
            assert_eq!(
                title(&east),
                "KubeCove cannot read this column's definition"
            );
            assert_eq!(title(&west), "No value to show");
        }
    }

    // Failure modes: one context's denied definition reads as if every context's
    // were, or hides another context's own reason.
    #[test]
    fn the_note_names_the_contexts_that_differ() {
        let read = |context: &str| {
            let mut row = row("Widget", "g.io", &[("Size", "integer")], 0);
            row.cluster = context.into();
            row
        };
        let unread = |context: &str, reason| {
            let mut row = read(context);
            row.printer = serde_json::from_value(json!({
                "columns": {"items": [], "unavailable": reason}, "cells": [],
            }))
            .unwrap();
            row
        };
        let note = |rows: &[ResourceSummary]| DeclaredColumns::of(rows).note();
        let denied = "you have no permission to read this kind's definition";
        for same in ["west", "north"] {
            let rows = [unread("west", "denied"), unread(same, "denied")];
            let expected = format!(" · Declared columns unavailable: {denied}");
            assert_eq!(note(&rows), expected);
        }
        let rows = [
            unread("west", "denied"),
            read("east"),
            unread("north", "denied"),
            unread("south", "timedOut"),
        ];
        assert_eq!(
            note(&rows),
            format!(
                " · Declared columns unavailable in north, west: {denied} · Declared columns \
                 unavailable in south: reading this kind's definition took too long"
            )
        );
    }
}
