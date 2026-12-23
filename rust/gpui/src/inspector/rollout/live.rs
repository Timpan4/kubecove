//! Feeds the history from the resource watches the page already holds.

use super::history::WatchState;
use super::{Rollout, RolloutSlot};
use crate::backend::watch_id;
use crate::inspector::detail::Detail;
use crate::inspector::watch_status::WatchLink;
use crate::inspector::{Inspector, live_data};
use crate::model::ObservedNames;
use chrono::Utc;
use gpui_kit::Context;
use kubecove_lib::models::{ResourceSummary, WatchResourceKey};

impl Rollout {
    /// Whether the watch of `key` in `context` covers the object this rollout is for.
    fn watched_by(&self, context: &str, key: &WatchResourceKey) -> bool {
        let namespace = key.namespace.as_ref();
        key.resource_kind.plural.is_none()
            && key.resource_kind.kind == self.resource.kind
            && context == self.resource.cluster
            && namespace.is_none_or(|namespace| Some(namespace) == self.resource.namespace.as_ref())
    }
}

impl Inspector {
    /// The open detail's rollout. Only it keeps a history, so an incident for
    /// another object cannot replace the investigation.
    fn detail_rollout(&self) -> Option<&Rollout> {
        match &self.detail {
            Detail::Ready(detail) => detail.rollout.as_ref(),
            _ => None,
        }
    }

    pub(in crate::inspector) fn update_observed_changes(&mut self) {
        let changes = self
            .detail_rollout()
            .and_then(|rollout| self.observed.view(&rollout.resource));
        if let Some(Some(rollout)) = self.rollout_slot(RolloutSlot::Detail) {
            rollout.changes = changes;
        }
    }

    /// The watch of the kind of `resource`. A page without one only has the timed reads.
    pub(super) fn rollout_link(&self, resource: &ResourceSummary) -> WatchState {
        let namespace = (!self.observation.read_namespaces().is_empty())
            .then(|| resource.namespace.clone())
            .flatten();
        let key = live_data::key(&resource.kind, namespace);
        match self.live.link(&watch_id(&resource.cluster, &key)) {
            Some((WatchLink::Lost, _)) => WatchState::Lost,
            Some((WatchLink::Denied, message)) => {
                WatchState::Unavailable(message.unwrap_or("Watch access is denied.").to_owned())
            }
            Some((WatchLink::Connected, _)) => WatchState::Connected,
            Some((WatchLink::Opening, _)) | None => WatchState::Opening,
        }
    }

    /// The watch of `key` reported a new state. `dropped` also covers a loss
    /// that recovered within the same batch of messages.
    pub(in crate::inspector) fn rollout_watch_changed(
        &mut self,
        context: &str,
        key: &WatchResourceKey,
        dropped: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(rollout) = self
            .detail_rollout()
            .filter(|rollout| rollout.watched_by(context, key))
        else {
            return;
        };
        let resource = rollout.resource.clone();
        let link = self.rollout_link(&resource);
        let now = Utc::now();
        if dropped {
            self.observed.watch(&resource, WatchState::Lost, now);
        }
        self.observed.watch(&resource, link, now);
        self.update_observed_changes();
        cx.notify();
    }

    /// Rows of `key` changed. `names` is absent when the whole kind was listed again.
    pub(in crate::inspector) fn rollout_rows_changed(
        &mut self,
        context: &str,
        key: &WatchResourceKey,
        names: Option<&ObservedNames>,
    ) {
        let changed = self.detail_rollout().is_some_and(|rollout| {
            let resource = &rollout.resource;
            rollout.task.is_some()
                && rollout.watched_by(context, key)
                && names.is_none_or(|names| {
                    names.iter().any(|(namespace, name)| {
                        *namespace == resource.namespace && *name == resource.name
                    })
                })
        });
        if changed {
            self.refresh_rollout(RolloutSlot::Detail);
        }
    }
}
