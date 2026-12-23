//! How an opened view's namespaces and contexts meet the workspace's own.

use crate::backend::{Read, ScopeResult};
use crate::inspector::Inspector;
use futures_util::TryFutureExt;
use gpui_kit::Context;

impl Inspector {
    /// Shows `selection` inside the workspace's namespaces, where empty means
    /// all of them. One namespace to read is a server scope. Several filter
    /// the rows of every namespace, as they do outside a view.
    pub(in crate::inspector) fn scope_named_view(&mut self, selection: Vec<String>) {
        let shown: Vec<_> = if selection.is_empty() {
            self.launcher.active_namespaces().to_vec()
        } else {
            selection
                .iter()
                .filter(|namespace| self.launcher.shows_namespace(namespace))
                .cloned()
                .collect()
        };
        self.scope.namespace = match shown.as_slice() {
            [one] => Some(one.clone()),
            // A namespace outside the workspace, so `view_outside_workspace` stops every read.
            [] => selection.first().cloned(),
            _ => None,
        };
        if let Some(opened) = &mut self.named_views.active {
            opened.limited = selection.is_empty() && self.scope.namespace.is_some();
        }
        self.filters.namespaces = if selection.len() > 1 {
            selection
        } else {
            Vec::new()
        };
    }

    /// None of the opened view's namespaces is in the workspace, so nothing
    /// may be read for it: not the hidden namespace, and not a wider scope.
    pub(in crate::inspector) fn view_outside_workspace(&self) -> bool {
        self.named_views.active.is_some()
            && self
                .scope
                .namespace
                .as_ref()
                .is_some_and(|namespace| !self.launcher.shows_namespace(namespace))
    }

    /// The scope read of a view outside the workspace: only the namespace
    /// names, which the namespace picker and the sidebar list.
    pub(in crate::inspector) fn namespace_names_read(
        &self,
        context: &str,
        cx: &Context<Self>,
    ) -> Read<ScopeResult> {
        let backend = self.backend.clone();
        let context = context.to_owned();
        crate::read_retry::read(cx.background_executor().clone(), move || {
            let read = crate::backend::namespaces_for_context(backend.clone(), context.clone());
            Box::pin(read.map_ok(|namespaces| ScopeResult {
                namespaces,
                ..ScopeResult::default()
            }))
        })
    }

    /// Why a context of a view is not shown, without a final stop.
    pub(super) fn lost_context_reason(&self, context: &str) -> String {
        let saved = self
            .launcher
            .active
            .and_then(|id| self.launcher.saved.iter().find(|saved| saved.id == id));
        match &self.launcher.context_override {
            Some(shown) if saved.is_some_and(|saved| saved.contexts().contains(&context)) => {
                format!(
                    "Context \"{context}\" is not shown while the workspace is switched to \"{shown}\""
                )
            }
            _ => format!("Context \"{context}\" is not in this workspace"),
        }
    }
}
