//! Looks up what was observed about the resources of one incident read.
use super::restarts::RestartEvidence;
use super::{ResourceEventMatch, write_match_key};
use crate::models::{ResourceEventSummary, ResourceSummary};
use std::collections::BTreeMap;

/// What was observed about each resource, by its `resource_match_key`.
pub(super) struct ObservedEvidence {
    events_by_resource: BTreeMap<String, Vec<ResourceEventSummary>>,
    restarts_by_resource: BTreeMap<String, RestartEvidence>,
    /// Reused, so that looking up a row does not allocate.
    key: String,
}

impl ObservedEvidence {
    pub(super) fn new(
        warning_events: Vec<ResourceEventMatch>,
        restarts_by_resource: BTreeMap<String, RestartEvidence>,
    ) -> Self {
        let mut events_by_resource: BTreeMap<String, Vec<ResourceEventSummary>> = BTreeMap::new();
        for event in warning_events {
            events_by_resource
                .entry(event.key)
                .or_default()
                .push(event.summary);
        }

        Self {
            events_by_resource,
            restarts_by_resource,
            key: String::new(),
        }
    }

    /// Hands out the events once: only the first resource with a key gets them.
    pub(super) fn take_for(
        &mut self,
        resource: &ResourceSummary,
    ) -> (Vec<ResourceEventSummary>, Option<&RestartEvidence>) {
        if self.events_by_resource.is_empty() && self.restarts_by_resource.is_empty() {
            return (Vec::new(), None);
        }

        self.key.clear();
        write_match_key(
            &mut self.key,
            &resource.kind,
            resource.api_version.as_deref(),
            resource.namespace.as_deref(),
            &resource.name,
        );

        let events = self
            .events_by_resource
            .remove(&self.key)
            .unwrap_or_default();
        (events, self.restarts_by_resource.get(&self.key))
    }
}
