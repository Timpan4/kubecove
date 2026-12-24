//! Watch starts and held changes belong to the observation they describe.
use super::ResourceObservation;
use crate::backend::{CLUSTER_KINDS, Scope};
use crate::inspector::{Inspector, Page};
use crate::model::ObservedNames;
use futures_util::future::{BoxFuture, FutureExt, join_all};
use gpui_kit::Context;
use kubecove_lib::models::{ResourceSummary, WatchResourceKey};
use std::collections::HashSet;
use std::time::Instant;

pub(in crate::inspector) struct Patch {
    pub scope: Scope,
    pub key: WatchResourceKey,
    pub rows: Vec<ResourceSummary>,
    pub resource_version: Option<String>,
    pub names: Option<ObservedNames>,
    pub watch: Option<String>,
    /// A retry for a failed selected-kind list only applies while that error remains current.
    pub kind_recovery: Option<Instant>,
}

impl Patch {
    pub(in crate::inspector) fn superseded(&self, observation: &ResourceObservation) -> bool {
        self.kind_recovery.is_some_and(|started| {
            self.watch
                .as_deref()
                .and_then(|id| observation.kind_error_started(&self.scope.context, id))
                != Some(started)
        })
    }
}

impl ResourceObservation {
    pub(in crate::inspector) fn pending_kind(&self, row: &ResourceSummary) -> bool {
        self.pending.iter().any(|patch| {
            patch.scope.context == row.cluster
                && patch.key.resource_kind.kind == row.kind
                && patch.watch.is_none()
        })
    }

    pub(in crate::inspector) fn accepts(&self, scope: &Scope) -> bool {
        scope.namespaces == self.namespaces && self.has_context(&scope.context)
    }

    pub(in crate::inspector) fn queue(&mut self, patch: Patch) {
        self.pending.push(patch);
    }

    pub(in crate::inspector) fn discard_patches(&mut self) {
        self.pending.clear();
    }

    pub(in crate::inspector) fn retain_watches(&mut self, wanted: &HashSet<&str>) {
        self.pending.retain(|patch| match &patch.watch {
            Some(id) => wanted.contains(id.as_str()),
            None => {
                wanted.contains(crate::backend::watch_id(&patch.scope.context, &patch.key).as_str())
            }
        });
        self.starts.retain(|id, _| wanted.contains(id.as_str()));
        for part in &mut self.parts {
            part.kind_errors
                .retain(|id, _| wanted.contains(id.as_str()));
        }
    }

    /// Each patch waits for its own lists and for shared row preparation.
    pub(in crate::inspector) fn ready_patches(&mut self) -> Vec<Patch> {
        if self.holds_patches() {
            return Vec::new();
        }
        let mut pending = std::mem::take(&mut self.pending);
        pending.retain(|patch| self.accepts(&patch.scope));
        let (held, ready) = pending.into_iter().partition(|patch: &Patch| {
            self.context_loading(&patch.scope.context)
                || (patch.key.resource_kind.api_version.is_some()
                    && self.custom_loading(&patch.scope.context))
        });
        self.pending = held;
        ready
    }
}

impl Inspector {
    pub(in crate::inspector) fn watch_ready(&self, context: &str, key: &WatchResourceKey) -> bool {
        self.rows_settled(context, key)
            || matches!(
                self.observation
                    .starts
                    .get(&crate::backend::watch_id(context, key)),
                Some(Some(_))
            )
    }

    pub(in crate::inspector) fn watch_resume_version(
        &self,
        context: &str,
        key: &WatchResourceKey,
    ) -> Option<String> {
        match self
            .observation
            .starts
            .get(&crate::backend::watch_id(context, key))
        {
            Some(Some(start)) if !self.rows_settled(context, key) => Some(start.clone()),
            _ => self.shown_version(context, key),
        }
    }

    /// Reads the start version of each built-in kind the page watches in each
    /// of `contexts`, in their order. Each entry settles once that context's
    /// versions are read, so the caller lists its rows after them; `None`
    /// when the context reads none. Custom kinds and cluster kinds come from
    /// later reads, so their watches still wait for those rows. So do those of
    /// several namespaces: a version is a list request of its own, and one for
    /// each kind and namespace would double the lists and hold back every row.
    pub(in crate::inspector) fn read_watch_starts(
        &mut self,
        contexts: &[String],
        cx: &mut Context<Self>,
    ) -> Vec<Option<BoxFuture<'static, ()>>> {
        let keys: Vec<_> = self
            .live_keys()
            .filter(|_| {
                self.focused_application().is_none() && self.observation.read_namespaces().len() < 2
            })
            .unwrap_or_default()
            .into_iter()
            .filter(|key| {
                key.resource_kind.plural.is_none()
                    && !CLUSTER_KINDS.contains(&key.resource_kind.kind.as_str())
            })
            .collect();
        contexts
            .iter()
            .map(|context| {
                // The Cluster Overview watches the selected context alone.
                if self.page == Page::ClusterOverview && *context != self.scope.context {
                    return None;
                }
                let scope = self.read_scope(context.clone());
                let reads: Vec<_> = keys
                    .iter()
                    .filter_map(|key| {
                        let read = self
                            .backend
                            .watch_start_version(scope.clone(), key.clone())?
                            .shared();
                        let id = crate::backend::watch_id(context, key);
                        self.observation.starts.insert(id.clone(), None);
                        let version = read.clone();
                        // A failed read leaves the watch to wait for its rows.
                        self.observation
                            .start_tasks
                            .push(cx.spawn(async move |this, cx| {
                                let version = version.await;
                                let _ = this.update(cx, |this, cx| {
                                    match version {
                                        Ok(version) => {
                                            if let Some(slot) = this.observation.starts.get_mut(&id)
                                            {
                                                *slot = Some(version);
                                            }
                                        }
                                        Err(_) => {
                                            this.observation.starts.remove(&id);
                                        }
                                    }
                                    cx.notify();
                                });
                            }));
                        Some(read)
                    })
                    .collect();
                (!reads.is_empty()).then(|| join_all(reads).map(|_| ()).boxed())
            })
            .collect()
    }
}
