//! Going back to the table from a row's details: the scroll position, a mark on
//! the row and, when closing left it nowhere, the focus. `table-return.ts` is
//! the web's version.

use super::Inspector;
use super::detail::Detail;
use super::table_columns::resource_id;
use gpui_kit::{Context, Focusable, Pixels, Point, SharedString, Window};
use kubecove_lib::models::ResourceSummary;

/// Where the table was when a row's details opened.
pub(super) struct TableReturn {
    id: SharedString,
    page: usize,
    offset: Point<Pixels>,
}

impl Inspector {
    /// Remembers the row being opened. Opening another row of the same page while
    /// details show keeps the first scroll position, because the open pane changes
    /// the table's size.
    pub(super) fn opened_from(&mut self, resource: &ResourceSummary) -> TableReturn {
        let offset = self
            .table_scroll
            .opened
            .take()
            .filter(|opened| {
                !matches!(self.detail, Detail::Closed) && opened.page == self.table_page
            })
            .map_or_else(|| self.table_scroll.offset(), |opened| opened.offset);
        TableReturn {
            id: resource_id(resource).into(),
            page: self.table_page,
            offset,
        }
    }

    /// The user's close: the table goes back to where the row was opened.
    pub(super) fn close_detail_to_table(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_detail(cx);
        if !matches!(self.detail, Detail::Closed) {
            // Unsaved changes or a running session ask first, and then close.
            return;
        }
        let Some(opened) = self.table_scroll.opened.take() else {
            return;
        };
        // The scroll position belongs to the page that has the row. Without the
        // details, a collapsed group hides the row they kept visible.
        let drawn = self.table_open && self.table_draws(&opened.id);
        if drawn {
            self.table_scroll.set_offset(opened.offset);
        }
        let kept = window.focused(cx).is_some_and(|focused| {
            focused == self.search.read(cx).focus_handle(cx)
                || self
                    .table_focus
                    .borrow()
                    .values()
                    .any(|handle| *handle == focused)
        });
        if !kept {
            let target = if drawn {
                self.table_tab_stop(&opened.id, cx)
            } else {
                self.focus.clone()
            };
            target.focus(window, cx);
        }
        self.table_scroll.returned = Some(opened.id);
        cx.notify();
    }
}
