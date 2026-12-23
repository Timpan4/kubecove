//! Restarts and container states in the incident timeline: the container part of
//! `buildIncidentTimeline` in `incident-timeline.ts`.

use super::TimelineItem;
use crate::incident::SignalTone;
use crate::incidents::signals::{Container, clean_completed, containers};
use serde_json::Value;

fn restart(container: &Container) -> Option<TimelineItem> {
    let (current, last) = (&container.current, &container.last);
    if container.restarts <= 0 {
        return None;
    }
    let timestamp = last
        .finished_at
        .as_ref()
        .or(last.started_at.as_ref())
        .or(current.finished_at.as_ref())
        .or(current.started_at.as_ref())
        .cloned();
    let noun = if container.restarts == 1 {
        "restart"
    } else {
        "restarts"
    };
    let reason = last
        .reason
        .as_deref()
        .filter(|reason| !reason.is_empty())
        .map_or(String::new(), |reason| format!(" · {reason}"));
    Some(TimelineItem {
        id: format!(
            "restart:{}:{}",
            container.name,
            timestamp.as_deref().unwrap_or("unknown")
        ),
        source: "restart",
        tone: match last.exit_code {
            Some(code) if code != 0 => SignalTone::Error,
            _ => SignalTone::Warning,
        },
        title: format!("{} restarted", container.name),
        detail: format!("{} {noun}{reason}", container.restarts),
        exit_code: None,
        timestamp,
    })
}

/// A state that needs attention: not ready, waiting, or ended with an error.
fn state(container: &Container) -> Option<TimelineItem> {
    let current = &container.current;
    let state = current.state.as_deref()?;
    let not_ready = container.ready == Some(false);
    if clean_completed(container)
        || !(not_ready
            || state == "waiting"
            || (state == "terminated" && current.exit_code != Some(0)))
    {
        return None;
    }
    let exit = current.exit_code.map(|code| format!("exit {code}"));
    let timestamp = if state == "terminated" {
        current.finished_at.as_ref().or(current.started_at.as_ref())
    } else {
        current.started_at.as_ref().or(current.finished_at.as_ref())
    };
    Some(TimelineItem {
        id: format!("container:{}:{state}", container.name),
        source: "container",
        tone: if state == "waiting" {
            SignalTone::Warning
        } else if not_ready || current.exit_code.is_some_and(|code| code != 0) {
            SignalTone::Error
        } else {
            SignalTone::Info
        },
        title: format!("{} {state}", container.name),
        detail: [
            current.reason.as_deref(),
            current.message.as_deref(),
            exit.as_deref(),
        ]
        .into_iter()
        .flatten()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · "),
        exit_code: current.exit_code,
        timestamp: timestamp.cloned(),
    })
}

pub(super) fn entries(status: &Value) -> impl Iterator<Item = TimelineItem> {
    containers(status)
        .into_iter()
        .flat_map(|container| [restart(&container), state(&container)])
        .flatten()
}
