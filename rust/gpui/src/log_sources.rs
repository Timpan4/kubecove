//! What an aggregate log stream reads and what it lacks, ported from
//! `src/features/resource-detail/log-sources.ts`. Both clients render the same text.

use crate::logs::MAX_RETAINED_LOG_LINES;
use crate::preferences::TimestampTimezone;
use chrono::{DateTime, Local, Utc};
use kubecove_lib::models::{
    LogLineSource, LogPodSelection, LogSourceSelection, LogSourceState, LogSourceStatus,
    ResourceSummary,
};
use std::collections::{HashMap, HashSet};

/// The last `StreamMessage::LogSources`.
pub struct SourceReport {
    pub sources: Vec<LogSourceState>,
    pub unlisted: usize,
    pub limit: usize,
    pub unverified: Option<String>,
    /// Pod names that stand for more than one Pod in this stream.
    pub reused: HashSet<String>,
}

impl SourceReport {
    pub fn new(
        sources: Vec<LogSourceState>,
        unlisted: usize,
        limit: usize,
        unverified: Option<String>,
    ) -> Self {
        let mut uids = HashMap::new();
        let mut reused = HashSet::new();
        for source in &sources {
            let uid = uids
                .entry(source.pod_name.as_str())
                .or_insert(&source.pod_uid);
            if *uid != &source.pod_uid {
                reused.insert(source.pod_name.clone());
            }
        }
        Self {
            unlisted,
            limit,
            unverified,
            reused,
            sources,
        }
    }

    /// Containers read, and those that could be.
    pub fn progress(&self) -> (usize, usize) {
        let read = |state: &&LogSourceState| {
            matches!(
                state.status,
                LogSourceStatus::Streaming | LogSourceStatus::Complete
            )
        };
        let present = self
            .sources
            .iter()
            .filter(|state| state.status != LogSourceStatus::Left);
        (
            self.sources.iter().filter(read).count(),
            present.count() + self.unlisted,
        )
    }

    /// Present Pods with a container the selection reads, and all present Pods.
    pub fn pod_counts(&self, selection: &LogSourceSelection) -> (usize, usize) {
        let mut pods = HashMap::new();
        for state in &self.sources {
            if state.status == LogSourceStatus::Left {
                continue;
            }
            let uid = state.pod_uid.as_deref();
            *pods.entry((state.pod_name.as_str(), uid)).or_insert(false) |=
                includes(selection, uid, Some(&state.container));
        }
        let selected = pods.values().filter(|selected| **selected).count();
        (selected, pods.len())
    }

    /// `selectsNoLogSource`: the selection leaves out every container of the current Pods, so
    /// no line can arrive.
    pub fn selects_none(&self, selection: &LogSourceSelection) -> bool {
        let (selected, total) = self.pod_counts(selection);
        // A followed workload without Pods still waits for its next Pod.
        !self.sources.is_empty()
            && selected == 0
            && (total > 0 || matches!(selection.pods, LogPodSelection::Pinned { .. }))
    }

    pub fn containers(&self) -> Vec<String> {
        let mut names: Vec<_> = self
            .sources
            .iter()
            .map(|state| state.container.clone())
            .collect();
        names.sort_unstable();
        names.dedup();
        names
    }

    pub fn pods(&self, selection: &LogSourceSelection) -> Vec<LogPod<'_>> {
        let mut pods: Vec<LogPod<'_>> = Vec::new();
        for state in &self.sources {
            let uid = state.pod_uid.as_deref().unwrap_or_default();
            let left = state.status == LogSourceStatus::Left;
            match pods
                .iter_mut()
                .find(|pod| pod.name == state.pod_name && pod.uid == uid)
            {
                Some(pod) => {
                    pod.left &= left;
                    pod.sources.push(state);
                }
                None => pods.push(LogPod {
                    name: &state.pod_name,
                    uid,
                    label: pod_label(&state.pod_name, Some(uid), &self.reused),
                    left,
                    included: pod_included(selection, uid),
                    sources: vec![state],
                }),
            }
        }
        pods
    }
}

pub struct LogPod<'a> {
    pub name: &'a str,
    pub uid: &'a str,
    pub label: String,
    pub left: bool,
    pub included: bool,
    pub sources: Vec<&'a LogSourceState>,
}

pub fn status_label(status: LogSourceStatus) -> &'static str {
    match status {
        LogSourceStatus::Connecting => "connecting",
        LogSourceStatus::Streaming => "streaming",
        LogSourceStatus::Complete => "read",
        LogSourceStatus::Waiting => "not started",
        LogSourceStatus::Denied => "denied",
        LogSourceStatus::Failed => "failed",
        LogSourceStatus::Ended => "ended or cut off",
        LogSourceStatus::Left => "Pod gone",
        LogSourceStatus::OverLimit => "over the limit",
        LogSourceStatus::Excluded => "not included",
        LogSourceStatus::NotFollowed => "not followed",
        LogSourceStatus::Unverified => "owner not verified",
    }
}

fn pod_label(name: &str, uid: Option<&str>, reused: &HashSet<String>) -> String {
    match uid.filter(|uid| !uid.is_empty() && reused.contains(name)) {
        Some(uid) => format!("{name} ({})", uid.chars().take(8).collect::<String>()),
        None => name.to_owned(),
    }
}

/// `logSourceLabel`: the Pod, told apart by UID when its name was reused, the container and
/// how often it had restarted.
pub fn source_label(source: &LogLineSource, reused: &HashSet<String>) -> String {
    let pod = pod_label(&source.pod_name, source.pod_uid.as_deref(), reused);
    let label = match named_container(source) {
        Some(container) => format!("{pod}/{container}"),
        None => pod,
    };
    match source.restart.filter(|restart| *restart > 0) {
        Some(restart) => format!("{label}#{restart}"),
        None => label,
    }
}

fn named_container(source: &LogLineSource) -> Option<&str> {
    source.container.as_deref().filter(|name| !name.is_empty())
}

/// `logSourceIdentity`: the exact stream a line came from. Names are reused and containers
/// restart.
pub fn source_identity(resource: &ResourceSummary, source: &LogLineSource) -> String {
    let path = [
        Some(resource.cluster.as_str()),
        resource.namespace.as_deref(),
        Some(source.pod_name.as_str()),
        named_container(source),
    ];
    let path: Vec<_> = path.into_iter().flatten().collect();
    let uid = source.pod_uid.as_deref().filter(|uid| !uid.is_empty());
    let parts = [
        Some(path.join(" / ")),
        uid.map(|uid| format!("Pod UID {uid}")),
        source.restart.map(|restart| format!("Restart {restart}")),
    ];
    parts.into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

fn pod_included(selection: &LogSourceSelection, uid: &str) -> bool {
    match &selection.pods {
        LogPodSelection::Follow { excluded } => !excluded.iter().any(|item| item == uid),
        LogPodSelection::Pinned { uids } => uids.iter().any(|item| item == uid),
    }
}

/// `logSourceIncluded`.
pub fn included(selection: &LogSourceSelection, source: Option<&LogLineSource>) -> bool {
    source.is_none_or(|source| {
        includes(
            selection,
            source.pod_uid.as_deref(),
            source.container.as_deref(),
        )
    })
}

fn includes(selection: &LogSourceSelection, uid: Option<&str>, container: Option<&str>) -> bool {
    let left_out = container.is_some_and(|name| {
        selection
            .excluded_containers
            .iter()
            .any(|excluded| excluded == name)
    });
    !left_out && uid.is_none_or(|uid| pod_included(selection, uid))
}

fn toggle(items: &mut Vec<String>, item: &str) {
    match items.iter().position(|known| known == item) {
        Some(index) => drop(items.remove(index)),
        None => items.push(item.to_owned()),
    }
}

pub fn toggle_pod(selection: &LogSourceSelection, uid: &str) -> LogSourceSelection {
    let mut next = selection.clone();
    match &mut next.pods {
        LogPodSelection::Follow { excluded } => toggle(excluded, uid),
        LogPodSelection::Pinned { uids } => toggle(uids, uid),
    }
    next
}

pub fn toggle_container(selection: &LogSourceSelection, name: &str) -> LogSourceSelection {
    let mut next = selection.clone();
    toggle(&mut next.excluded_containers, name);
    next
}

/// `setLogFollow`: pins the Pods read now, departed ones included so their lines stay, or
/// follows the workload again.
pub fn set_follow(
    selection: &LogSourceSelection,
    report: &SourceReport,
    follow: bool,
) -> LogSourceSelection {
    let pods = if follow {
        LogPodSelection::default()
    } else {
        LogPodSelection::Pinned {
            uids: report
                .pods(selection)
                .into_iter()
                .filter(|pod| pod.included && !pod.uid.is_empty())
                .map(|pod| pod.uid.to_owned())
                .collect(),
        }
    };
    LogSourceSelection {
        pods,
        excluded_containers: selection.excluded_containers.clone(),
    }
}

fn names(items: impl IntoIterator<Item = String>) -> Option<String> {
    let mut unique: Vec<String> = Vec::new();
    for item in items {
        if !unique.contains(&item) {
            unique.push(item);
        }
    }
    let more = unique.len().saturating_sub(3);
    unique.truncate(3);
    let text = unique.join(", ");
    match (unique.is_empty(), more) {
        (true, _) => None,
        (false, 0) => Some(text),
        (false, more) => Some(format!("{text} and {more} more")),
    }
}

/// `toLocaleString("en-US")`.
fn grouped(value: u64) -> String {
    let digits = value.to_string();
    let mut text = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

fn at(name: String, time: Option<&str>, timezone: TimestampTimezone) -> String {
    let Some(value) = time else {
        return name;
    };
    let clock = match (DateTime::parse_from_rfc3339(value), timezone) {
        (Ok(time), TimestampTimezone::Utc) => {
            time.with_timezone(&Utc).format("%H:%M:%S UTC").to_string()
        }
        (Ok(time), TimestampTimezone::Local) => {
            time.with_timezone(&Local).format("%H:%M:%S").to_string()
        }
        (Err(_), _) => value.to_owned(),
    };
    format!("{name} at {clock}")
}

/// `logSourceNotices`: what the view lacks, then how to read it.
pub fn notices(
    report: Option<&SourceReport>,
    dropped: bool,
    paused_drops: usize,
    searched: Option<i64>,
    timezone: TimestampTimezone,
) -> (String, String) {
    use LogSourceStatus::*;
    let mut problems = Vec::new();
    let mut notes = Vec::new();
    if let Some(report) = report {
        let sources = &report.sources;
        let pod = |state: &LogSourceState| {
            pod_label(&state.pod_name, state.pod_uid.as_deref(), &report.reused)
        };
        let label = |state: &LogSourceState| format!("{}/{}", pod(state), state.container);
        let by = |status| sources.iter().filter(move |state| state.status == status);
        let mut problem = |title: &str, found: Option<String>| {
            problems.extend(found.map(|found| format!("{title}: {found}.")));
        };
        problem("Denied", names(by(Denied).map(label)));
        problem("Not started", names(by(Waiting).map(label)));
        problem("Failed", names(by(Failed).map(label)));
        problem("Ended or cut off", names(by(Ended).map(label)));
        problem(
            "Lines may be missing",
            names(
                by(Streaming)
                    .filter(|state| state.gap)
                    .map(|state| at(label(state), state.gap_at.as_deref(), timezone)),
            ),
        );
        problem(
            "New Pods not followed",
            names(by(NotFollowed).filter(|state| state.joined).map(pod)),
        );
        problem(
            "Owner not verified, so not read",
            names(by(Unverified).map(pod)),
        );
        problem(
            "Line times differ from arrival",
            names(sources.iter().filter_map(|state| {
                let offset = state.clock_offset.filter(|offset| *offset != 0)?;
                let side = if offset > 0 { "ahead" } else { "behind" };
                let seconds = grouped(offset.unsigned_abs());
                Some(format!("{} {seconds} s {side}", label(state)))
            })),
        );
        if let Some(over) = names(by(OverLimit).map(label)) {
            problems.push(format!(
                "Limit of {} parallel streams reached. Not read: {over}.",
                report.limit
            ));
        }
        if report.unlisted > 0 {
            problems.push(format!("{} more sources are not listed.", report.unlisted));
        }
        if let Some(reason) = &report.unverified {
            problems.push(format!("Matched by labels only, because {reason}."));
        }
        let mut note = |title: &str, found: Option<String>| {
            notes.extend(found.map(|found| format!("{title}: {found}.")));
        };
        let joined = sources
            .iter()
            .filter(|state| {
                state.joined && !matches!(state.status, Left | NotFollowed | Unverified)
            })
            .map(|state| at(pod(state), state.joined_at.as_deref(), timezone));
        note("Joined", names(joined));
        note("Left", names(by(Left).map(pod)));
        let left_out = by(Excluded).chain(by(NotFollowed).filter(|state| !state.joined));
        note("Not included", names(left_out.map(label)));
    }
    if let Some(tail) = searched {
        notes.push(format!(
            "Only the newest {} lines per container are searched, so this period can have more.",
            grouped(tail.unsigned_abs())
        ));
    }
    if dropped {
        notes.push(format!(
            "Only the newest {} lines are kept.",
            grouped(MAX_RETAINED_LOG_LINES as u64)
        ));
    }
    if paused_drops > 0 {
        let lines = if paused_drops == 1 { "line" } else { "lines" };
        notes.push(format!(
            "{} {lines} dropped while paused.",
            grouped(paused_drops as u64)
        ));
    }
    let read: HashSet<_> = report
        .into_iter()
        .flat_map(|report| &report.sources)
        .filter(|state| matches!(state.status, Streaming | Complete | Ended | Left))
        .map(|state| state.pod_uid.as_ref().unwrap_or(&state.pod_name))
        .collect();
    if read.len() > 1 {
        notes.push("Lines are ordered by timestamp. Order across Pods is approximate.".into());
    }
    (problems.join(" "), notes.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(sources: serde_json::Value) -> SourceReport {
        SourceReport::new(serde_json::from_value(sources).unwrap(), 0, 50, None)
    }

    #[test]
    fn gaps_joins_and_clocks_are_dated_and_an_unverified_pod_is_not_called_joined() {
        let current = report(serde_json::json!([
            { "podName": "api-0", "podUid": "a", "container": "api", "status": "streaming",
              "joined": true, "joinedAt": "2026-06-29T10:00:09.4Z", "gap": true,
              "gapAt": "2026-06-29T10:00:30Z", "restart": 1, "clockOffset": 1200 },
            { "podName": "api-1", "podUid": "b", "container": "api", "status": "unverified",
              "joined": true, "joinedAt": "2026-06-29T10:00:10Z" },
            { "podName": "api-2", "podUid": "c", "container": "api", "status": "notFollowed",
              "joined": true, "joinedAt": "2026-06-29T10:00:11Z" }
        ]));
        let (problems, notes) = notices(
            Some(&current),
            false,
            1100,
            Some(1000),
            TimestampTimezone::Utc,
        );
        assert_eq!(
            problems,
            "Lines may be missing: api-0/api at 10:00:30 UTC. New Pods not followed: api-2. \
             Owner not verified, so not read: api-1. Line times differ from arrival: api-0/api 1,200 s ahead."
        );
        assert_eq!(
            notes,
            "Joined: api-0 at 10:00:09 UTC. Only the newest 1,000 lines per container are \
             searched, so this period can have more. 1,100 lines dropped while paused."
        );
    }

    #[test]
    fn pods_are_counted_once_and_a_selection_without_them_reads_nothing() {
        let current = report(serde_json::json!([
            { "podName": "api-0", "podUid": "old", "container": "api", "status": "left" },
            { "podName": "api-0", "podUid": "new", "container": "api", "status": "streaming" },
            { "podName": "api-0", "podUid": "new", "container": "proxy", "status": "waiting" },
            { "podName": "api-1", "podUid": "one", "container": "api", "status": "streaming" }
        ]));
        let all = LogSourceSelection::default();
        assert_eq!(current.pod_counts(&all), (2, 2));
        assert!(!current.selects_none(&all));
        let no_api = toggle_container(&all, "api");
        assert_eq!(current.pod_counts(&no_api), (1, 2));
        assert!(!current.selects_none(&no_api));
        let none = toggle_container(&no_api, "proxy");
        assert_eq!(current.pod_counts(&none), (0, 2));
        assert!(current.selects_none(&none));

        let gone = report(serde_json::json!([
            { "podName": "api-0", "podUid": "old", "container": "api", "status": "left" }
        ]));
        assert!(!gone.selects_none(&all));
        assert!(gone.selects_none(&set_follow(&all, &gone, false)));
        assert!(!report(serde_json::json!([])).selects_none(&none));
    }
}
