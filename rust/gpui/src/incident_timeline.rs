//! Incident timeline entries for the Details tab, ported from
//! `src/features/resource-detail/incident-timeline.ts` and
//! `incident-timeline-labels.ts`. The latest log line is not an entry here.

mod containers;
mod window;

pub use window::evidence_window;

use crate::incident::{
    ConditionRow, SignalTone, completed_readiness, disruption_target, is_warning, millis, parse,
    succeeded_pod,
};
use crate::preferences::TimestampTimezone;
use chrono::{DateTime, FixedOffset, Local, Utc};
use kubecove_lib::models::{ResourceEventSummary, ResourceSummary};
use serde_json::Value;

/// `IncidentTimelineItem`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimelineItem {
    pub id: String,
    pub source: &'static str,
    pub tone: SignalTone,
    pub title: String,
    pub detail: String,
    /// The reported exit code of a container's current state.
    pub exit_code: Option<i64>,
    pub timestamp: Option<String>,
}

impl TimelineItem {
    /// `entryKey` in `ResourceTimeline.svelte`.
    pub fn key(&self) -> String {
        format!(
            "{}:{}",
            self.id,
            self.timestamp.as_deref().unwrap_or_default()
        )
    }
}

/// `buildIncidentTimeline` for conditions, warning events and a Pod's containers, oldest first.
pub fn incident_timeline(
    resource: &ResourceSummary,
    conditions: &[ConditionRow],
    events: &[ResourceEventSummary],
    status: Option<&Value>,
) -> Vec<TimelineItem> {
    let mut items: Vec<TimelineItem> = Vec::new();
    let mut push = |item: TimelineItem| {
        if !items.iter().any(|existing| existing.id == item.id) {
            items.push(item);
        }
    };
    let succeeded = succeeded_pod(resource);
    for condition in conditions {
        let disruption = disruption_target(condition);
        if (succeeded && completed_readiness(condition))
            || (condition.status == "True" && !disruption)
        {
            continue;
        }
        push(TimelineItem {
            id: format!("condition:{}:{}", condition.kind, condition.status),
            source: "condition",
            tone: match (disruption, condition.status.as_str()) {
                (true, _) => SignalTone::Info,
                (false, "False") => SignalTone::Error,
                _ => SignalTone::Warning,
            },
            title: format!("{}={}", condition.kind, condition.status),
            detail: [condition.reason.as_deref(), condition.message.as_deref()]
                .into_iter()
                .flatten()
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(" · "),
            exit_code: None,
            timestamp: condition.last_transition.clone(),
        });
    }
    for event in events.iter().filter(|event| is_warning(event)) {
        let repeats = if event.count > 1 {
            format!(" · {} repeats", event.count)
        } else {
            String::new()
        };
        push(TimelineItem {
            id: format!(
                "event:{}:{}:{}",
                event.reason,
                event.last_seen_at.as_deref().unwrap_or("unknown"),
                event.message
            ),
            source: "event",
            tone: SignalTone::Warning,
            title: format!("Warning {}", event.reason),
            detail: format!("{}{repeats}", event.message),
            exit_code: None,
            timestamp: event.last_seen_at.clone(),
        });
    }
    if let Some(status) = status.filter(|_| resource.kind == "Pod") {
        containers::entries(status).for_each(push);
    }
    let order = |item: &TimelineItem| millis(item.timestamp.as_deref()).unwrap_or(i64::MAX);
    items.sort_by(|a, b| order(a).cmp(&order(b)).then_with(|| a.id.cmp(&b.id)));
    items
}

/// `IncidentTimelineDayGroup`; `key` is `None` for entries without a time.
pub struct DayGroup<'a> {
    pub key: Option<String>,
    pub label: String,
    pub items: Vec<&'a TimelineItem>,
}

/// `time` formatted in the Timestamp timezone setting.
fn in_zone(time: DateTime<FixedOffset>, timezone: TimestampTimezone, format: &str) -> String {
    match timezone {
        TimestampTimezone::Local => time.with_timezone(&Local).format(format).to_string(),
        TimestampTimezone::Utc => time.with_timezone(&Utc).format(format).to_string(),
    }
}

/// `groupIncidentTimelineByDay` in the Timestamp timezone. Labels follow the en-GB
/// `toLocaleDateString` the web captures render (`29 Jun 2026`); undated entries go last.
pub fn group_by_day(items: &[TimelineItem], timezone: TimestampTimezone) -> Vec<DayGroup<'_>> {
    let mut groups: Vec<DayGroup> = Vec::new();
    let mut unknown: Vec<&TimelineItem> = Vec::new();
    for item in items {
        let Some(time) = parse(item.timestamp.as_deref()) else {
            unknown.push(item);
            continue;
        };
        let key = in_zone(time, timezone, "%Y-%m-%d");
        match groups
            .iter_mut()
            .find(|group| group.key.as_deref() == Some(&key))
        {
            Some(group) => group.items.push(item),
            None => groups.push(DayGroup {
                key: Some(key),
                label: in_zone(time, timezone, "%-d %b %Y"),
                items: vec![item],
            }),
        }
    }
    if !unknown.is_empty() {
        groups.push(DayGroup {
            key: None,
            label: "Time not reported".into(),
            items: unknown,
        });
    }
    groups
}

/// The single dated group's heading is hidden when it is today in the Timestamp timezone.
pub fn hide_today_heading<'a>(
    groups: impl Iterator<Item = Option<&'a str>>,
    timezone: TimestampTimezone,
) -> bool {
    let today = in_zone(Utc::now().fixed_offset(), timezone, "%Y-%m-%d");
    let mut dated = groups.flatten();
    dated.next().is_some_and(|key| key == today) && dated.next().is_none()
}

/// `incidentTimelineTimeFormatter`.
pub fn timeline_time(item: &TimelineItem, timezone: TimestampTimezone) -> String {
    parse(item.timestamp.as_deref()).map_or("No time".to_owned(), |time| {
        in_zone(time, timezone, "%H:%M:%S")
    })
}

/// The text after `prefix`, matched ignoring ASCII case like the web's `/i`
/// patterns. ASCII folding keeps byte offsets, so the match indexes `text`.
fn after<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let start = text
        .to_ascii_lowercase()
        .find(&prefix.to_ascii_lowercase())?
        + prefix.len();
    text.get(start..)
}

fn contains(text: &str, needle: &str) -> bool {
    text.to_lowercase().contains(&needle.to_lowercase())
}

/// `incidentTimelineTitle`: presentation titles for known reasons.
pub fn timeline_title(item: &TimelineItem, resource_kind: &str) -> String {
    let detail = item.detail.as_str();
    let storage = contains(detail, "low on resource: ephemeral-storage");
    let probe = ["startup", "readiness", "liveness"]
        .into_iter()
        .find(|probe| contains(detail, &format!("{probe} probe")));
    if item.source == "event"
        && let Some(probe) = probe
    {
        let name = format!("{}{} probe", probe[..1].to_uppercase(), &probe[1..]);
        if contains(detail, "CONTAINER_EXITED") {
            return format!("{name} could not run: container exited");
        }
        if contains(detail, "timed out") {
            let duration = after(detail, "timed out after ")
                .map(|rest| {
                    rest.split_whitespace()
                        .next()
                        .unwrap_or_default()
                        .to_owned()
                })
                .filter(|duration| duration.chars().next().is_some_and(|c| c.is_ascii_digit()));
            return match duration {
                Some(duration) => format!("{name} timed out after {duration}"),
                None => format!("{name} timed out"),
            };
        }
        if contains(detail, "errored") {
            return format!("{name} could not run");
        }
        if contains(detail, "failed") {
            return format!("{name} failed");
        }
    }
    let or_detail = |fallback: &str| {
        if detail.is_empty() {
            fallback.to_owned()
        } else {
            detail.to_owned()
        }
    };
    match item.title.as_str() {
        "Warning FailedScheduling" => {
            if contains(detail, "untolerated taint") {
                return "Scheduling blocked: node taint not tolerated".into();
            }
            if let Some(resource) = after(detail, "Insufficient ")
                .and_then(|rest| {
                    rest.split(|c: char| !(c.is_alphanumeric() || c == '-' || c == '_'))
                        .next()
                })
                .filter(|resource| !resource.is_empty())
            {
                return format!("Scheduling blocked: insufficient {resource}");
            }
            return or_detail("Pod could not be scheduled");
        }
        "Warning Evicted" if storage => return "Pod evicted: node low on ephemeral storage".into(),
        "Warning Evicted" => return or_detail("Pod evicted"),
        "Warning BackOff" => {
            return match after(detail, "restarting failed container ")
                .and_then(|rest| rest.split_whitespace().next())
            {
                Some(container) => format!("{container} restart delayed after failure"),
                None => or_detail("Container restart delayed"),
            };
        }
        _ => {}
    }
    if item.source == "condition" {
        let failed = if detail.contains("PodFailed") {
            ": pod failed"
        } else {
            ""
        };
        match item.title.as_str() {
            "ContainersReady=False" => return format!("Containers not ready{failed}"),
            "Ready=False" => return format!("{resource_kind} not ready{failed}"),
            "PodReadyToStartContainers=False" => return "Pod not ready to start containers".into(),
            "DisruptionTarget=True" if storage => {
                return "Pod marked for termination: node low on ephemeral storage".into();
            }
            "DisruptionTarget=True" if detail.contains("TerminationByKubelet") => {
                return "Pod marked for termination by kubelet".into();
            }
            "DisruptionTarget=True" => return "Pod marked for disruption".into(),
            _ => return item.title.clone(),
        }
    }
    if item.source == "restart" {
        let count = detail.split(' ').next().unwrap_or_default();
        let times = if count == "1" { "time" } else { "times" };
        return format!("{} {count} {times}", item.title);
    }
    if item.source == "container" {
        return match item.exit_code {
            Some(code) => format!("{} with exit code {code}", item.title),
            None => item.title.clone(),
        };
    }
    if detail.is_empty() {
        item.title
            .strip_prefix("Warning ")
            .unwrap_or(&item.title)
            .to_owned()
    } else {
        detail.to_owned()
    }
}
