//! Named views of the resource browser: saving the current question, opening a
//! saved one and leaving it. `src/features/named-views/` is the web's version.
//! An opened view's scope is explicit. A context, namespace or kind that is gone
//! is reported and never replaced by a wider scope.

mod dialog;
mod notice;
mod scope;

use super::navigation_state::PickerSelection;
use super::resource_filters::HealthFilter;
use super::{Inspector, Page};
use crate::table_sort::{Column, Sort};
use crate::workspaces::named_views::{self, NamedView, Question};
use crate::workspaces::{ApiKind, SavedKind};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{AppContext, Context, Entity, FocusHandle, Focusable, Subscription, Window};
use kubecove_lib::models::ResourceSummary;
use std::cell::RefCell;
use std::collections::HashMap;

/// The opened view, with what the workspace returns to after it.
#[derive(Clone)]
pub(super) struct Opened {
    pub view: NamedView,
    /// The view was deleted from the workspace after it was opened.
    deleted: bool,
    previous_picker: Option<PickerSelection>,
    previous_map_context: Option<String>,
    /// No row that was read declares the saved sort column, so the table sorts by name.
    pub sort_lost: bool,
    /// The view covers every namespace, and the workspace limits it to the one it reads.
    pub limited: bool,
}

impl Opened {
    /// Notes whether custom kinds are among the `shown` rows and none declares
    /// the saved sort column, and sorts by name instead of by that column.
    fn settle_sort<'a>(
        &mut self,
        table_sort: &mut Sort,
        mut shown: impl Iterator<Item = &'a ResourceSummary>,
    ) {
        let saved = &self.view.question.sort;
        let Column::Printer(column) = &saved.column else {
            return;
        };
        let mut custom = false;
        let declared = shown.any(|row| {
            custom |= row.dynamic == Some(true);
            row.printer
                .as_ref()
                .is_some_and(|printer| column.position(&printer.columns).is_some())
        });
        // Kinds and contexts can be selected again, so the column can come back.
        self.sort_lost = custom && !declared;
        if self.sort_lost && *table_sort == *saved {
            *table_sort = Sort::default();
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditMode {
    Rename,
    Delete,
}

struct Editing {
    id: String,
    mode: EditMode,
    error: Option<String>,
}

pub(super) struct NamedViews {
    pub active: Option<Opened>,
    open: bool,
    /// Why a view did not open.
    open_error: Option<String>,
    save_error: Option<String>,
    /// The last change, for the status line.
    status: Option<String>,
    editing: Option<Editing>,
    name: Entity<InputState>,
    rename: Entity<InputState>,
    dialog_focus: FocusHandle,
    pub trigger_focus: FocusHandle,
    /// Where focus returns when the dialog closes.
    return_focus: Option<FocusHandle>,
    /// One focus handle per dialog button, by element id.
    button_focus: RefCell<HashMap<String, FocusHandle>>,
    _subscriptions: [Subscription; 2],
}

impl NamedViews {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Inspector>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("View name"));
        let rename = cx.new(|cx| InputState::new(window, cx));
        let on_name = cx.subscribe_in(&name, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.save_named_view(window, cx);
            }
        });
        let on_rename = cx.subscribe_in(&rename, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.rename_named_view(window, cx);
            }
        });
        Self {
            active: None,
            open: false,
            open_error: None,
            save_error: None,
            status: None,
            editing: None,
            name,
            rename,
            dialog_focus: cx.focus_handle(),
            trigger_focus: cx.focus_handle().tab_stop(true),
            return_focus: None,
            button_focus: Default::default(),
            _subscriptions: [on_name, on_rename],
        }
    }

    /// Each operation starts without the messages of the one before it.
    fn clear_feedback(&mut self) {
        self.open_error = None;
        self.save_error = None;
        self.status = None;
        if let Some(editing) = &mut self.editing {
            editing.error = None;
        }
    }
}

impl Inspector {
    /// The open workspace's views, and how many stored entries this version cannot open.
    pub(super) fn named_view_list(&self) -> (Vec<NamedView>, usize) {
        self.launcher
            .active
            .and_then(|id| self.persisted.named_views.get(&id))
            .map_or_default(|stored| named_views::read(stored))
    }

    /// The kinds the browser shows, in the kind picker's order.
    fn current_kinds(&self) -> Vec<SavedKind> {
        let custom = |kind: &kubecove_lib::models::DiscoveredResourceKind| {
            SavedKind::Api(ApiKind {
                group: kind.group.clone(),
                version: kind.version.clone(),
                api_version: kind.api_version.clone(),
                kind: kind.kind.clone(),
                plural: kind.plural.clone(),
                namespaced: kind.namespaced,
            })
        };
        if let Some(kind) = self.palette.kind {
            return vec![SavedKind::Name(kind.to_owned())];
        }
        if let Some(kind) = &self.live.selected {
            return vec![custom(kind)];
        }
        let chosen = self
            .kind_selection
            .chosen
            .clone()
            .unwrap_or_else(|| self.default_kind_keys());
        let mut kinds: Vec<_> = self
            .picker_builtin_kinds()
            .iter()
            .filter(|kind| chosen.contains(**kind))
            .map(|kind| SavedKind::Name((*kind).to_owned()))
            .chain(
                self.live
                    .catalog
                    .iter()
                    .filter(|kind| chosen.contains(&super::kind_selection::identity(kind)))
                    .map(custom),
            )
            // The catalog is empty while a scope is discovered, and can stay so after a
            // failure. A chosen kind stays chosen, so it is still part of the question.
            .chain(
                self.kind_selection
                    .described
                    .iter()
                    .filter(|(key, _)| chosen.contains(*key))
                    .map(|(_, kind)| custom(kind)),
            )
            // Kinds of the opened view that no cluster serves now stay in it.
            .chain(
                self.named_views
                    .active
                    .iter()
                    .flat_map(|opened| &opened.view.question.kinds)
                    .filter(|kind| chosen.contains(&kind.key()))
                    .cloned(),
            )
            .collect();
        let mut seen = std::collections::HashSet::new();
        kinds.retain(|kind| seen.insert(kind.key()));
        kinds
    }

    /// Every kind is selected, but the clusters' custom kinds are not all known.
    fn all_kinds_incomplete(&self) -> bool {
        self.workspace_kind_picker()
            && matches!(self.kind_selection.picker, Some(PickerSelection::All))
            && self.persisted.preferences.show_custom_resources
            && !(self.live.catalog_loaded && self.live.discovery_warnings.is_empty())
    }

    /// What "Save current view" would store, or why it cannot be saved.
    fn current_question(&self, cx: &Context<Self>) -> Result<Question, &'static str> {
        if self.page != Page::Resources {
            return Err("Open Resources to save the current view.");
        }
        if self.launcher.context_override.is_some() {
            return Err("Go back to the workspace's own cluster context to save a view.");
        }
        if self.application_workspace_name().is_some() {
            return Err(
                "A view cannot keep an Argo CD Application's focus. Open Resources to save a view.",
            );
        }
        if self.shortcut_owner.is_some() {
            return Err(
                "A view cannot keep a resource shortcut's owner filter. Open Resources to save a view.",
            );
        }
        let question = self.shown_question(cx);
        if question.kinds.is_empty() {
            return Err("Select at least one kind to save a view.");
        }
        if self.all_kinds_incomplete() {
            return Err(
                "The clusters' kinds are not all known yet, so a view cannot keep all of them.",
            );
        }
        if self.filters.query.error.is_some() {
            return Err("Fix the search filter to save a view.");
        }
        if question.contexts.is_empty() {
            return Err("None of the selected contexts is in this workspace.");
        }
        Ok(question)
    }

    /// The question the browser shows, whether or not it can be saved.
    fn shown_question(&self, cx: &Context<Self>) -> Question {
        let mut namespaces = self.selected_namespaces();
        if namespaces.is_empty() {
            // The workspace's own namespaces limit the rows, so they are the scope shown.
            namespaces = self.launcher.active_namespaces().to_vec();
        }
        Question {
            search: self.search.read(cx).value().trim().to_owned(),
            kinds: self.current_kinds(),
            sort: self.table_sort.clone(),
            health: self.filters.health.stored_name().to_owned(),
            git_ops_owner: self.filters.gitops_owner.clone(),
            contexts: self
                .context_selection()
                .unwrap_or_else(|| self.workspace_contexts()),
            namespaces: (!namespaces.is_empty()).then_some(namespaces),
        }
    }

    /// Whether the browser asks something else than the opened view.
    fn named_view_changed(&self, opened: &Opened, cx: &Context<Self>) -> bool {
        opened.view.question.changed(
            &self.shown_question(cx),
            &self.workspace_contexts(),
            self.launcher.active_namespaces(),
            opened.sort_lost,
        )
    }

    /// Opens the view again as it was saved.
    fn restore_named_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(opened) = &self.named_views.active else {
            return;
        };
        let view = opened.view.clone();
        // The button goes away with the change, so the focus moves to the page first.
        self.focus.focus(window, cx);
        self.open_named_view(view, window, cx);
    }

    /// Opens a saved view. The scope is read again through the normal reads.
    pub(super) fn open_named_view(
        &mut self,
        view: NamedView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (available, missing) = view.contexts(&self.workspace_contexts());
        if available.is_empty() {
            // Opening it anyway would either show nothing or fall back to a scope the user did not save.
            let lost: Vec<_> = missing
                .iter()
                .map(|context| format!("{}.", self.lost_context_reason(context)))
                .collect();
            let error = format!("View \"{}\" did not open. {}", view.name, lost.join(" "));
            self.show_named_views(window, cx);
            self.named_views.open_error = Some(error);
            return;
        }
        self.close_named_views(window, cx);
        self.navigate_or_defer(window, cx, move |this, window, cx| {
            this.apply_named_view(view, available, window, cx);
        });
    }

    fn apply_named_view(
        &mut self,
        view: NamedView,
        available: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.leave_named_view(window, cx);
        self.close_detail(cx);
        self.map.read.cancel();
        self.set_page(Page::Resources);
        self.gitops_page.workspace = None;
        self.sidebar_tree.selected = None;
        self.shortcut_owner = None;
        self.palette.kind = None;
        self.live.selected = None;
        self.live.kind_locked = false;

        let question = &view.question;
        let previous_map_context = self.map.context.clone();
        if !available
            .iter()
            .any(|context| context == self.map_context())
        {
            self.map.context = available.first().cloned();
        }
        let mut namespaces = question.namespaces.clone().unwrap_or_default();
        namespaces.sort();
        self.filters.contexts = available;
        self.filters.health =
            HealthFilter::from_stored_name(&question.health).unwrap_or(HealthFilter::All);
        self.filters.gitops_owner = question.git_ops_owner.clone();
        self.table_sort = question.sort.clone();
        self.table_page = 0;
        self.table_open = true;
        let previous_picker = self.kind_selection.picker.replace(PickerSelection::Only(
            question.kinds.iter().map(SavedKind::key).collect(),
        ));
        self.restore_picker_kinds();
        let search = question.search.clone();
        self.named_views.active = Some(Opened {
            view,
            deleted: false,
            previous_picker,
            previous_map_context,
            sort_lost: false,
            limited: false,
        });
        self.scope_named_view(namespaces);
        self.search
            .update(cx, |input, cx| input.set_value(search, window, cx));
        self.load_scope(true, window, cx);
    }

    /// Sorts by name once the opened view's rows are read and none has its
    /// declared sort column. `shown` are the rows its scope and kinds allow.
    pub(super) fn check_view_sort<'a>(&mut self, shown: impl Iterator<Item = &'a ResourceSummary>) {
        // Until then the rows can be from before the view opened, or lack a kind.
        if !self.live.catalog_loaded
            || !self.observation.settled()
            || self.kind_selection.any_loading()
            || self.observation.has_queued_rows()
        {
            return;
        }
        let contexts = self
            .context_selection()
            .unwrap_or_else(|| self.workspace_contexts());
        // A failed read says nothing about the columns of its kinds.
        if !self.observation.custom_rows_read(&contexts) {
            return;
        }
        if let Some(opened) = &mut self.named_views.active {
            opened.settle_sort(&mut self.table_sort, shown);
        }
    }

    /// Drops the opened view's filters when other navigation replaces its scope.
    pub(super) fn leave_named_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(opened) = self.named_views.active.take() else {
            return;
        };
        self.kind_selection.picker = opened.previous_picker;
        self.map.context = opened.previous_map_context;
        self.filters.clear_owner_and_health();
        self.filters.contexts.clear();
        self.filters.namespaces.clear();
        self.search
            .update(cx, |input, cx| input.set_value("", window, cx));
    }

    /// Changes the stored views. A failed save restores them and returns why.
    fn change_named_views(
        &mut self,
        change: impl FnOnce(&mut Vec<serde_json::Value>),
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let id = self.launcher.active?;
        let previous = self.persisted.named_views.clone();
        change(self.persisted.named_views.entry(id).or_default());
        self.save_preferences(cx);
        let error = self.persistence_error.clone()?;
        self.persisted.named_views = previous;
        Some(error)
    }

    fn save_named_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(question) = self.current_question(cx) else {
            return;
        };
        self.named_views.clear_feedback();
        let name = self.named_views.name.read(cx).value().trim().to_owned();
        let (views, _) = self.named_view_list();
        let error = named_views::name_error(&name, &views, None).or_else(|| {
            let view = NamedView {
                id: chrono::Utc::now().timestamp_micros().to_string(),
                name: name.clone(),
                question,
            };
            self.change_named_views(|stored| stored.push(view.store()), cx)
        });
        self.named_views.status = error.is_none().then(|| format!("Saved view \"{name}\"."));
        if error.is_none() {
            self.named_views
                .name
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
        self.named_views.save_error = error;
        cx.notify();
    }

    fn rename_named_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.editing_named_view(EditMode::Rename) else {
            return;
        };
        self.named_views.clear_feedback();
        let name = self.named_views.rename.read(cx).value().trim().to_owned();
        let (views, _) = self.named_view_list();
        let error = named_views::name_error(&name, &views, Some(&id)).or_else(|| {
            self.change_named_views(|stored| named_views::rename(stored, &id, &name), cx)
        });
        if let Some(editing) = &mut self.named_views.editing
            && error.is_some()
        {
            editing.error = error;
            cx.notify();
            return;
        }
        if let Some(opened) = &mut self.named_views.active
            && opened.view.id == id
            && !opened.deleted
        {
            opened.view.name = name.clone();
        }
        self.named_views.status = Some(format!("Renamed view to \"{name}\"."));
        self.cancel_named_view_edit(window, cx);
    }

    fn delete_named_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.editing_named_view(EditMode::Delete) else {
            return;
        };
        let (views, _) = self.named_view_list();
        let Some(position) = views.iter().position(|view| view.id == id) else {
            return;
        };
        self.named_views.clear_feedback();
        if let Some(error) = self.change_named_views(|stored| named_views::delete(stored, &id), cx)
        {
            if let Some(editing) = &mut self.named_views.editing {
                editing.error = Some(error);
            }
            cx.notify();
            return;
        }
        if let Some(opened) = &mut self.named_views.active
            && opened.view.id == id
        {
            // Another stored entry with this ID is not the opened view.
            opened.deleted = true;
        }
        self.named_views.status = Some(format!("Deleted view \"{}\".", views[position].name));
        self.named_views.editing = None;
        let (left, _) = self.named_view_list();
        match left.get(position).or(left.last()) {
            Some(next) => self
                .named_view_button(&format!("named-view-open:{}", next.id), cx)
                .focus(window, cx),
            None => self.focus_named_views_start(window, cx),
        }
        cx.notify();
    }

    fn editing_named_view(&self, mode: EditMode) -> Option<String> {
        self.named_views
            .editing
            .as_ref()
            .filter(|editing| editing.mode == mode)
            .map(|editing| editing.id.clone())
    }

    fn edit_named_view(
        &mut self,
        view: &NamedView,
        mode: EditMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.named_views.clear_feedback();
        self.named_views.editing = Some(Editing {
            id: view.id.clone(),
            mode,
            error: None,
        });
        match mode {
            EditMode::Rename => self.named_views.rename.update(cx, |input, cx| {
                input.set_value(view.name.clone(), window, cx);
                input.focus(window, cx);
            }),
            EditMode::Delete => self
                .named_view_button("named-view-delete-confirm", cx)
                .focus(window, cx),
        }
        cx.notify();
    }

    fn cancel_named_view_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editing) = self.named_views.editing.take() else {
            return;
        };
        let id = match editing.mode {
            EditMode::Rename => format!("named-view-rename:{}", editing.id),
            EditMode::Delete => format!("named-view-delete:{}", editing.id),
        };
        self.named_view_button(&id, cx).focus(window, cx);
        cx.notify();
    }

    pub(super) fn show_named_views(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = &mut self.named_views;
        if !state.open {
            state.return_focus = window
                .focused(cx)
                .filter(|focused| *focused == state.trigger_focus);
            state.open = true;
        }
        state.editing = None;
        state.clear_feedback();
        self.focus_named_views_start(window, cx);
        cx.notify();
    }

    fn close_named_views(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = &mut self.named_views;
        if !state.open {
            return;
        }
        state.open = false;
        state.editing = None;
        state.button_focus.get_mut().clear();
        state
            .return_focus
            .take()
            .unwrap_or_else(|| self.focus.clone())
            .focus(window, cx);
        self.named_views
            .name
            .update(cx, |input, cx| input.set_value("", window, cx));
        cx.notify();
    }

    fn focus_named_views_start(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.current_question(cx).is_ok() {
            self.named_views
                .name
                .read(cx)
                .focus_handle(cx)
                .focus(window, cx);
        } else {
            self.named_view_button("named-views-close", cx)
                .focus(window, cx);
        }
    }

    fn named_view_button(&self, id: &str, cx: &mut Context<Self>) -> FocusHandle {
        self.named_views
            .button_focus
            .borrow_mut()
            .entry(id.to_owned())
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_sort_column_that_comes_back_is_no_longer_lost() {
        let row = |column: &str| -> ResourceSummary {
            serde_json::from_value(json!({
                "kind": "Widget", "cluster": "prod", "name": "one", "namespace": "payments",
                "age": "1d", "dynamic": true, "printer": {
                    "columns": { "items": [{ "name": column, "type": "integer" }] },
                    "cells": [{ "text": "3" }],
                },
            }))
            .expect("row")
        };
        let view = NamedView::parse(&json!({
            "id": "one", "name": "By replicas", "search": "", "kinds": ["Pod"],
            "sort": { "column": "printer:integer:Replicas", "desc": true }, "health": "all",
            "gitOpsOwner": null, "contexts": ["prod"], "allNamespaces": true, "namespaces": [],
        }))
        .expect("view");
        let mut sort = view.question.sort.clone();
        let mut opened = Opened {
            view,
            deleted: false,
            previous_picker: None,
            previous_map_context: None,
            sort_lost: false,
            limited: false,
        };
        opened.settle_sort(&mut sort, [&row("Copies")].into_iter());
        assert!(opened.sort_lost);
        assert_eq!(sort, Sort::default());
        opened.settle_sort(&mut sort, [&row("Copies"), &row("Replicas")].into_iter());
        assert!(!opened.sort_lost);
        // The user restores the view. The table never sorts anew on its own.
        assert_eq!(sort, Sort::default());
    }
}
