//! The columns a custom resource's served version declares
//! (`additionalPrinterColumns`), and one object's values for them.

use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// How a declared column's values compare and display.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PrinterColumnType {
    Integer,
    Number,
    #[default]
    String,
    Boolean,
    Date,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrinterColumn {
    pub name: String,
    #[serde(rename = "type")]
    pub column_type: PrinterColumnType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The definition is malformed, or its path is one `KubeCove` does not read.
    /// Every cell of the column is empty.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unavailable: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrinterColumns {
    pub items: Vec<PrinterColumn>,
    /// Declared columns past the limit, which no row carries.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub omitted: usize,
}

#[allow(clippy::trivially_copy_pass_by_ref)] // The signature serde calls.
fn is_zero(count: &usize) -> bool {
    *count == 0
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrinterCell {
    /// The value as the table shows it: a date is relative to when its row was built.
    pub text: String,
    /// A date's value in UTC, to the second.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<String>,
    /// `text` is only the start of the value.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

/// A row's cells with the columns they were read for, so rows from two served
/// versions or clusters never show a value under another column's header.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrinterCells {
    pub columns: Arc<PrinterColumns>,
    /// One entry per column, `None` where the object has no value to show.
    pub cells: Box<[Option<PrinterCell>]>,
}

impl PrinterCells {
    /// The cell under the column with this name and type. `index` is where the
    /// column most likely is.
    pub fn cell(&self, index: usize, column: &PrinterColumn) -> Option<&PrinterCell> {
        let matches =
            |own: &PrinterColumn| own.name == column.name && own.column_type == column.column_type;
        let items = &self.columns.items;
        let index = if items.get(index).is_some_and(matches) {
            index
        } else {
            items.iter().position(matches)?
        };
        self.cells.get(index)?.as_ref()
    }
}
