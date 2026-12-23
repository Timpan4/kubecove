//! Matches warning events to the objects they are about.
use super::{MAX_WARNING_EVENTS_TOTAL, ResourceEventMatch, resource_match_key};
use crate::commands::events::{event_count, event_source, event_timestamp};
use crate::commands::helpers::resource_age_at;
use crate::models::ResourceEventSummary;
use chrono::{DateTime, Datelike, Utc};
use k8s_openapi::api::core::v1::Event;
use std::cmp::Ordering;

/// The most recent warnings, newest first. Only the events that are returned are formatted.
pub(super) fn recent_warning_events(
    events: &[Event],
    now: DateTime<Utc>,
) -> Vec<ResourceEventMatch> {
    let mut recent: Vec<_> = events.iter().filter_map(WarningEvent::new).collect();
    recent.sort_by(WarningEvent::compare_newest_first);
    recent.truncate(MAX_WARNING_EVENTS_TOTAL);

    recent
        .into_iter()
        .map(|warning| warning.into_match(now))
        .collect()
}

/// A warning about a named object.
struct WarningEvent<'a> {
    event: &'a Event,
    kind: &'a str,
    name: &'a str,
    timestamp: Option<DateTime<Utc>>,
    sort_time_ms: i64,
}

impl<'a> WarningEvent<'a> {
    fn new(event: &'a Event) -> Option<Self> {
        if event.type_.as_deref() != Some("Warning") {
            return None;
        }

        let kind = event.involved_object.kind.as_deref()?;
        let name = event.involved_object.name.as_deref()?;
        let timestamp = event_timestamp(event);

        Some(Self {
            event,
            kind,
            name,
            timestamp,
            sort_time_ms: sort_time_ms(timestamp),
        })
    }

    fn compare_newest_first(&self, other: &Self) -> Ordering {
        other
            .sort_time_ms
            .cmp(&self.sort_time_ms)
            .then_with(|| other.count().cmp(&self.count()))
            .then_with(|| self.reason().cmp(other.reason()))
    }

    fn count(&self) -> i32 {
        event_count(self.event)
    }

    fn reason(&self) -> &'a str {
        self.event.reason.as_deref().unwrap_or("Event")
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

/// What `rfc3339_millis` reads from the formatted time. RFC 3339 has four-digit years, so
/// any other year counts as missing.
fn sort_time_ms(timestamp: Option<DateTime<Utc>>) -> i64 {
    timestamp
        .filter(|time| (0..=9999).contains(&time.year()))
        .map_or_default(|time| time.timestamp_millis())
}
