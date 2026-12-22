//! Matches warning events to the objects they are about.
use super::{MAX_WARNING_EVENTS_TOTAL, ResourceEventMatch, resource_match_key};
use crate::commands::events::{event_source, event_timestamp};
use crate::commands::helpers::resource_age_at;
use crate::models::ResourceEventSummary;
use chrono::{DateTime, Datelike, Utc};
use k8s_openapi::api::core::v1::Event;

/// The most recent warnings, newest first. Only the events that are returned are formatted.
pub(super) fn recent_warning_events(
    events: &[Event],
    now: DateTime<Utc>,
) -> Vec<ResourceEventMatch> {
    let mut recent: Vec<_> = events
        .iter()
        .filter_map(WarningEvent::new)
        .map(|warning| (warning.sort_time_ms(), warning))
        .collect();
    recent.sort_by(|(a_ms, a), (b_ms, b)| {
        b_ms.cmp(a_ms)
            .then_with(|| b.count().cmp(&a.count()))
            .then_with(|| a.reason().cmp(b.reason()))
    });
    recent.truncate(MAX_WARNING_EVENTS_TOTAL);
    recent
        .into_iter()
        .map(|(_, warning)| warning.into_match(now))
        .collect()
}

/// A warning about a named object.
struct WarningEvent<'a> {
    event: &'a Event,
    kind: &'a str,
    name: &'a str,
    timestamp: Option<DateTime<Utc>>,
}

impl<'a> WarningEvent<'a> {
    fn new(event: &'a Event) -> Option<Self> {
        if event.type_.as_deref() != Some("Warning") {
            return None;
        }
        Some(Self {
            event,
            kind: event.involved_object.kind.as_deref()?,
            name: event.involved_object.name.as_deref()?,
            timestamp: event_timestamp(event),
        })
    }

    fn count(&self) -> i32 {
        self.event.count.unwrap_or(1)
    }

    fn reason(&self) -> &'a str {
        self.event.reason.as_deref().unwrap_or("Event")
    }

    /// What `rfc3339_millis` reads from the formatted time. RFC 3339 has four-digit years, so
    /// any other year counts as missing.
    fn sort_time_ms(&self) -> i64 {
        self.timestamp
            .filter(|time| (0..=9999).contains(&time.year()))
            .map_or_default(|time| time.timestamp_millis())
    }

    fn into_match(self, now: DateTime<Utc>) -> ResourceEventMatch {
        let event = self.event;
        let namespace = event.involved_object.namespace.as_deref();
        ResourceEventMatch {
            key: resource_match_key(
                self.kind,
                event.involved_object.api_version.as_deref(),
                namespace,
                self.name,
            ),
            summary: ResourceEventSummary {
                event_type: "Warning".to_string(),
                reason: self.reason().to_string(),
                message: event.message.clone().unwrap_or_default(),
                count: self.count(),
                last_seen: self
                    .timestamp
                    .map_or_else(|| "unknown".to_string(), |time| resource_age_at(time, now)),
                last_seen_at: self.timestamp.as_ref().map(DateTime::to_rfc3339),
                source: event_source(event),
                namespace: event
                    .metadata
                    .namespace
                    .as_deref()
                    .or(namespace)
                    .map(str::to_string),
            },
        }
    }
}
