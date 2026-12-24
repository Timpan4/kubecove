//! Which namespaces the resource reads cover. As the web's `kindFetchKeys`
//! does, a selection reads and watches each kind once per namespace, with no
//! limit on the namespaces, and no selection reads every namespace at once.
use super::Inspector;
use crate::backend::{Scope, scoped_keys};
use kubecove_lib::models::WatchResourceKey;

/// The context and the sidebar's namespace. The toolbar's selection is in
/// `ResourceFilters`, and `Inspector::read_scope` is what the two read.
#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct ChosenScope {
    pub(super) context: String,
    pub(super) namespace: Option<String>,
}

fn sorted(mut namespaces: Vec<String>) -> Vec<String> {
    namespaces.sort_unstable();
    namespaces.dedup();
    namespaces
}

impl Inspector {
    /// The open workspace's own namespaces. Empty means every namespace.
    pub(super) fn workspace_namespaces(&self) -> Vec<String> {
        sorted(self.launcher.active_namespaces().to_vec())
    }

    /// The namespaces to read for the current choice: the focused
    /// Application's, the sidebar's one, or the toolbar's selection inside the
    /// workspace's namespaces, which are read when nothing is selected.
    pub(super) fn chosen_namespaces(&self) -> Vec<String> {
        if self.focused_application().is_some()
            && let Some(workspace) = &self.gitops_page.workspace
        {
            return workspace.namespaces.clone();
        }
        if let Some(namespace) = &self.scope.namespace {
            return vec![namespace.clone()];
        }
        let selected: Vec<_> = self
            .filters
            .namespaces
            .iter()
            .filter(|namespace| self.launcher.shows_namespace(namespace))
            .cloned()
            .collect();
        if selected.is_empty() {
            self.workspace_namespaces()
        } else {
            sorted(selected)
        }
    }

    /// The scope reads cover the current choice, so it needs no new read.
    pub(super) fn reads_cover_choice(&self) -> bool {
        let chosen = self.chosen_namespaces();
        self.observation.same_contexts(&self.resource_contexts())
            && (self.observation.read_namespaces() == chosen
                || self.observation.holds_namespaces(&chosen))
    }

    /// The scope the resource reads and watches of `context` cover.
    pub(super) fn read_scope(&self, context: String) -> Scope {
        Scope {
            context,
            namespaces: self.observation.read_namespaces().to_vec(),
        }
    }

    /// `key` in each namespace the resource reads cover.
    pub(super) fn scoped_keys(&self, key: WatchResourceKey) -> Vec<WatchResourceKey> {
        scoped_keys(self.observation.read_namespaces(), key)
    }
}
