//! Picking rows for one bulk action: a checkbox per row, ranges with Shift, and the bar that starts
//! the review.

use super::super::controls::{Variant, button};
use super::super::navigation_state::PickerSelection;
use super::super::overlay_motion::Tooltip;
use super::super::resource_filter_controls::check_box;
use super::super::table_columns::{Column, cell};
use super::super::{Inspector, Load};
use super::bulk::{Matching, Scope, uid};
use super::rows_view::Prepared;
use super::{RowHandle, sticky};
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui;
use gpui_kit::accesskit::Toggled;
use gpui_kit::base::A11yDisabledExt;
use gpui_kit::{
    AnyElement, ClickEvent, Context, Div, KeyDownEvent, Role, SharedString, Window, div,
    prelude::*, px,
};
use kubecove_lib::models::{PlanIntent, PlanRequest, ResourceActionKind, ResourceSummary};

pub(super) const SELECT_PAGE_ID: &str = "bulk-select-page";
const NO_UID: &str = "This object has no known UID, so it cannot be picked.";

/// The element id of the checkbox of the row whose `resource_id` is `id`.
pub(super) fn select_id_of(id: &str) -> String {
    format!("select:{}", id.strip_prefix("resource:").unwrap_or(id))
}

/// The checkbox with room for its focus ring.
fn frame(checkbox: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .size(px(20.))
        .rounded(px(6.))
        .border_1()
        .border_color(gpui_kit::transparent_black())
        .child(checkbox)
}

fn toggled(checked: bool) -> Toggled {
    if checked {
        Toggled::True
    } else {
        Toggled::False
    }
}

impl Inspector {
    fn bulk_scope(&self) -> Scope {
        let all_kinds = self.workspace_kind_picker()
            && matches!(self.kind_selection.picker, Some(PickerSelection::All));
        Scope {
            epoch: self.recovery_epoch(),
            page: self.page,
            contexts: self.resource_contexts(),
            context_filter: self.filters.contexts.clone(),
            namespaces: self.selected_namespaces(),
            all_kinds,
            kinds: (self.kind_selection.chosen.clone()).filter(|_| !all_kinds),
            custom_kind: (self.live.selected.as_ref())
                .map(|kind| (kind.api_version.clone(), kind.kind.clone())),
            application: (self.focused_application())
                .map(|app| (app.namespace.clone(), app.name.clone())),
        }
    }

    /// Clears picks from another scope and drops objects that are gone. Runs before the rows are
    /// drawn and before every use of the picks.
    pub(super) fn sync_bulk_scope(&mut self) {
        if self.table_scroll.bulk.is_empty() {
            return;
        }
        if self.table_scroll.bulk.scope.as_ref() != Some(&self.bulk_scope()) {
            self.table_scroll.bulk.clear();
            return;
        }
        // While a read is on its way, a missing row says nothing about its object.
        let revision = self.visible.source().revision();
        if self.table_scroll.bulk.checked != Some(revision)
            && matches!(self.page_load(), Load::Ready)
        {
            self.table_scroll.bulk.checked = Some(revision);
            self.table_scroll.bulk.retain(self.visible.all_rows());
        }
    }

    pub(in crate::inspector) fn clear_bulk_selection(&mut self, cx: &mut Context<Self>) {
        self.table_scroll.bulk.clear();
        cx.notify();
    }

    /// Gives `rows` one state, bound to the scope the table shows now.
    fn pick_rows(&mut self, rows: &[RowHandle], picked: bool, cx: &mut Context<Self>) {
        self.sync_bulk_scope();
        self.table_scroll.bulk.scope = Some(self.bulk_scope());
        for handle in rows {
            if let Some(row) = self.table_row(handle) {
                self.table_scroll.bulk.set(&row, picked);
            }
        }
        cx.notify();
    }

    fn pick_matching(&mut self, cx: &mut Context<Self>) {
        self.sync_bulk_scope();
        self.table_scroll.bulk.scope = Some(self.bulk_scope());
        for row in self.visible.iter() {
            self.table_scroll.bulk.set(row, true);
        }
        cx.notify();
    }

    fn drawn_handles(&mut self) -> Vec<RowHandle> {
        let Some(page) = self.current_page() else {
            return Vec::new();
        };
        page.drawn_rows(self.visible.all_rows())
            .map(|(_, handle)| handle)
            .collect()
    }

    /// The rows from the last picked one to `target`, or only `target` when that one is not on the
    /// page.
    fn bulk_range(&mut self, target: &RowHandle) -> Vec<RowHandle> {
        let drawn = self.drawn_handles();
        let rows = self.visible.all_rows();
        let anchor = self.table_scroll.bulk.anchor.as_ref();
        let from = drawn.iter().position(|own| {
            let row = &rows[own.index];
            anchor.is_some_and(|(context, own)| {
                row.cluster == *context && uid(row) == Some(own.as_str())
            })
        });
        let to = drawn
            .iter()
            .position(|own| own.id == target.id && own.api_version == target.api_version);
        match (from, to) {
            (Some(from), Some(to)) => drawn[from.min(to)..=from.max(to)].to_vec(),
            _ => vec![target.clone()],
        }
    }

    /// Changes the row, or with `range` gives every row since the last picked one its new state.
    fn toggle_bulk_row(&mut self, target: &RowHandle, range: bool, cx: &mut Context<Self>) {
        self.sync_bulk_scope();
        let Some(row) = self.table_row(target) else {
            return;
        };
        let Some(uid) = uid(&row) else {
            return;
        };
        let picked = !self.table_scroll.bulk.contains(&row);
        let rows = if range {
            self.bulk_range(target)
        } else {
            vec![target.clone()]
        };
        self.pick_rows(&rows, picked, cx);
        self.table_scroll.bulk.anchor = Some((row.cluster.clone(), uid.to_owned()));
    }

    /// Picks every drawn row of the page, or leaves them all out when all are picked.
    fn toggle_bulk_page(&mut self, cx: &mut Context<Self>) {
        self.sync_bulk_scope();
        let Some(page) = self.current_page() else {
            return;
        };
        let (pickable, picked) = self.bulk_page_state(&page);
        let rows = self.drawn_handles();
        self.pick_rows(&rows, picked < pickable, cx);
    }

    /// How many drawn rows can be picked, and how many are.
    fn bulk_page_state(&self, page: &Prepared) -> (usize, usize) {
        let rows = self.visible.all_rows();
        let (mut pickable, mut picked) = (0, 0);
        for (_, handle) in page.drawn_rows(rows) {
            let row = &rows[handle.index];
            pickable += usize::from(uid(row).is_some());
            picked += usize::from(self.table_scroll.bulk.contains(row));
        }
        (pickable, picked)
    }

    /// Moves the focus to the next checkbox up or down the page, scrolled into view first: a row
    /// that is not drawn cannot hold focus. With `extend` that row takes the state of this one.
    fn step_bulk_focus(
        &mut self,
        from: &RowHandle,
        down: bool,
        extend: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sync_bulk_scope();
        let Some(page) = self.current_page() else {
            return;
        };
        let rows = self.visible.all_rows();
        let free: Vec<_> = page
            .drawn_rows(rows)
            .filter(|(_, own)| own.id == from.id || uid(&rows[own.index]).is_some())
            .collect();
        let Some(at) = free.iter().position(|(_, own)| own.id == from.id) else {
            return;
        };
        let next = if down {
            Some(at + 1)
        } else {
            at.checked_sub(1)
        };
        let Some((entry, next)) = next.and_then(|next| free.get(next)).cloned() else {
            return;
        };
        if extend
            && let (Some(this), Some(other)) = (self.table_row(from), self.table_row(&next))
            && self.table_scroll.bulk.contains(&this) != self.table_scroll.bulk.contains(&other)
        {
            self.toggle_bulk_row(&next, false, cx);
        }
        if let Some(tops) = self.table_rows.fixed_tops(0, &page.heights) {
            let scroll = &self.table_scroll.handle;
            let inset = px(sticky::inset(&page.page.entries, &tops, entry));
            let mut offset = scroll.offset();
            let top = offset.y + px(sticky::HEADER + tops[entry]);
            let bottom = offset.y + px(sticky::HEADER + tops[entry + 1]);
            let height = scroll.bounds().size.height;
            if top < inset {
                offset.y += inset - top;
            } else if bottom > height {
                offset.y += height - bottom;
            }
            scroll.set_offset(offset);
        }
        self.table_tab_stop(&select_id_of(&next.id), cx)
            .focus(window, cx);
        cx.notify();
    }

    fn bulk_key(
        &mut self,
        target: &RowHandle,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let modifiers = event.keystroke.modifiers;
        match event.keystroke.key.as_str() {
            // GPUI turns only an unmodified Space into a click.
            "space" if modifiers.shift => self.toggle_bulk_row(target, true, cx),
            "down" => self.step_bulk_focus(target, true, modifiers.shift, window, cx),
            "up" => self.step_bulk_focus(target, false, modifiers.shift, window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// The row's checkbox. One that cannot be picked says why and still keeps the click from
    /// opening the row.
    pub(super) fn select_cell(
        &self,
        row: &ResourceSummary,
        handle: &RowHandle,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = select_id_of(&handle.id);
        let checked = self.table_scroll.bulk.contains(row);
        let enabled = uid(row).is_some();
        let (clicked, pressed) = (handle.clone(), handle.clone());
        let checkbox = frame(check_box(checked))
            .id(SharedString::from(id.clone()))
            .test_support()
            .role(Role::CheckBox)
            .aria_label(format!("Select {} {}", row.kind, row.name))
            .aria_toggled(toggled(checked))
            .when(!enabled, |checkbox| {
                checkbox
                    .opacity(0.4)
                    .aria_description(NO_UID)
                    .tooltip(|window, cx| Tooltip::new(NO_UID).build(window, cx))
                    .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.stop_propagation()))
            })
            .when(enabled, |checkbox| {
                checkbox
                    .track_focus(&self.table_tab_stop(&id, cx))
                    .focus_visible(|style| style.border_color(Tokens::ring()))
                    .cursor_pointer()
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                        this.bulk_key(&pressed, event, window, cx);
                    }))
                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                        this.toggle_bulk_row(&clicked, event.modifiers().shift, cx);
                        cx.stop_propagation();
                    }))
            })
            .a11y_disabled(!enabled);
        cell(Column::Select, checkbox)
    }

    /// The header's checkbox for the rows on this page.
    pub(super) fn select_page_cell(&self, page: &Prepared, cx: &mut Context<Self>) -> Div {
        let (pickable, picked) = self.bulk_page_state(page);
        let (enabled, all) = (pickable > 0, pickable > 0 && picked == pickable);
        let state = if picked > 0 && !all {
            Toggled::Mixed
        } else {
            toggled(all)
        };
        cell(
            Column::Select,
            frame(check_box(all))
                .id(SELECT_PAGE_ID)
                .test_support()
                .role(Role::CheckBox)
                .aria_label("Select all rows on this page")
                .aria_toggled(state)
                .when(!enabled, |checkbox| checkbox.opacity(0.4))
                .when(enabled, |checkbox| {
                    checkbox
                        .track_focus(&self.table_tab_stop(SELECT_PAGE_ID, cx))
                        .focus_visible(|style| style.border_color(Tokens::ring()))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.toggle_bulk_page(cx);
                        }))
                })
                .a11y_disabled(!enabled),
        )
    }

    /// Reviews one action on the picked objects. The picks stay until the Plan starts.
    fn review_bulk(
        &mut self,
        action: ResourceActionKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sync_bulk_scope();
        let bulk = &self.table_scroll.bulk;
        let offered = bulk.offers().unwrap_or_default();
        let (Some((_, _, subject)), Some(context)) = (
            offered.into_iter().find(|(own, ..)| *own == action),
            bulk.context().map(str::to_owned),
        ) else {
            return;
        };
        let rows = self.visible.all_rows();
        let targets = self.with_table_order(|order| {
            bulk.targets(&context, order.iter().map(|&index| &rows[index]))
        });
        let request = PlanRequest {
            cluster_context: context,
            intent: PlanIntent::BulkAction {
                action,
                targets,
                edits: None,
            },
            on_failure: Default::default(),
            yaml_encoding: Default::default(),
            kubeconfig_env_var: None,
        };
        self.open_plan(subject, request, window, cx);
    }

    /// How many matching rows can be picked, and whether all of them are. Counted once for each
    /// state of the rows, the filters and the picks.
    fn bulk_matching(&self) -> Matching {
        let bulk = &self.table_scroll.bulk;
        let (rows, revision) = self.visible.source().revision();
        let inputs = (rows, revision, self.visible.generation(), bulk.revision());
        if let Some(known) = bulk.matching.get().filter(|known| known.inputs == inputs) {
            return known;
        }
        let (mut pickable, mut all_picked) = (0, true);
        for row in self.visible.iter().filter(|row| uid(row).is_some()) {
            pickable += 1;
            all_picked = all_picked && bulk.contains(row);
        }
        let matching = Matching {
            inputs,
            pickable,
            all_picked,
        };
        bulk.matching.set(Some(matching));
        matching
    }

    /// The bar below the table while something is picked.
    pub(super) fn bulk_bar(&self, page: &Prepared, cx: &mut Context<Self>) -> Option<AnyElement> {
        let bulk = &self.table_scroll.bulk;
        if bulk.is_empty() {
            return None;
        }
        let count = bulk.len();
        let mut text = format!("{count} selected");
        let (_, shown) = self.bulk_page_state(page);
        if shown < count {
            text.push_str(&format!(", {} not shown here", count - shown));
        }
        let matching = self.bulk_matching();
        let ghost = |id: &'static str, label: SharedString| {
            button(Variant::Ghost, 24., false)
                .id(id)
                .test_support()
                .role(Role::Button)
                .aria_label(label.clone())
                .child(label)
        };
        let busy = self.plan_active(cx);
        let (offered, reason) = match bulk.offers() {
            Ok(offered) => (offered, None),
            Err(reason) => (Vec::new(), Some(reason)),
        };
        let buttons: Vec<_> = offered
            .into_iter()
            .map(|(action, label, _)| {
                let variant = if action == ResourceActionKind::Delete {
                    Variant::Destructive
                } else {
                    Variant::Outline
                };
                button(variant, 24., busy)
                    .id(SharedString::from(format!(
                        "bulk-action:{}",
                        action.as_str()
                    )))
                    .test_support()
                    .role(Role::Button)
                    .aria_label(label)
                    .child(label)
                    .when(!busy, |button| {
                        button.on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.review_bulk(action, window, cx);
                        }))
                    })
                    .a11y_disabled(busy)
            })
            .collect();
        Some(
            div()
                .id("bulk-bar")
                .test_support()
                .role(Role::Group)
                .aria_label("Bulk actions")
                .flex()
                .flex_none()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .px(px(12.))
                .py(px(8.))
                .border_t_1()
                .border_color(Tokens::border())
                .child(
                    ui::medium(ui::xs(text.clone()))
                        .id("bulk-count")
                        .test_support()
                        .role(Role::Status)
                        .aria_label(text),
                )
                .when(!matching.all_picked, |bar| {
                    let label = format!("Select all {} matching", matching.pickable);
                    bar.child(
                        ghost("bulk-select-matching", label.into()).on_click(cx.listener(
                            |this, _: &ClickEvent, window, cx| {
                                // The button goes away once every matching row is picked.
                                this.focus.focus(window, cx);
                                this.pick_matching(cx);
                            },
                        )),
                    )
                })
                .child(ghost("bulk-clear", "Clear".into()).on_click(cx.listener(
                    |this, _: &ClickEvent, window, cx| {
                        // The button goes away with the picks.
                        this.focus.focus(window, cx);
                        this.clear_bulk_selection(cx);
                    },
                )))
                .child(div().flex_1())
                .children(reason.map(|reason| {
                    ui::muted(ui::xs(reason))
                        .id("bulk-reason")
                        .test_support()
                        .aria_label(reason)
                }))
                .children(buttons)
                .into_any_element(),
        )
    }
}
