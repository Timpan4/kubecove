//! What the Fleet page says about each context, and how contexts are grouped. `fleet-model.ts` has
//! the same texts.

use super::super::request::InFlight;
use crate::preferences::ContextLabels;
use gpui_kit::Task;
use kubecove_lib::models::{
    AppError, FleetArea, FleetContextReport, FleetCoverage, FleetCoverageState, FleetDifference,
    FleetDifferenceState, FleetDifferenceTopic,
};
use std::collections::BTreeMap;

pub(super) const NOT_READ: &str = "Not read";

/// The longest label that is stored. `fleet-labels.ts` has the same limit.
const LABEL_LENGTH: usize = 40;

/// One context's own read. Without a report there are no counts, so nothing can read as zero.
pub(super) struct Slot<T> {
    pub context: String,
    answer: Option<Result<T, String>>,
    /// Dropping it cancels the read.
    read: Option<InFlight>,
}

impl<T> Slot<T> {
    pub(super) fn new(context: String) -> Self {
        Self {
            context,
            answer: None,
            read: None,
        }
    }

    /// Replaces a read in flight. A report stays until the next answer, and an error does not.
    pub(super) fn start(&mut self, read: Task<()>) {
        if self.failure().is_some() {
            self.answer = None;
        }
        self.read = Some(read.into());
    }

    /// An error replaces an older report too, whose counts would no longer be true.
    pub(super) fn settle(&mut self, answer: Result<T, AppError>) {
        self.read = None;
        self.answer = Some(answer.map_err(|error| error.message));
    }

    /// Nothing has answered yet.
    pub(super) fn pending(&self) -> bool {
        self.answer.is_none()
    }

    pub(super) fn fetching(&self) -> bool {
        self.read.is_some()
    }

    pub(super) fn report(&self) -> Option<&T> {
        self.answer.as_ref()?.as_ref().ok()
    }

    pub(super) fn failure(&self) -> Option<&str> {
        self.answer.as_ref()?.as_ref().err().map(String::as_str)
    }
}

pub(super) struct Fact {
    pub label: String,
    pub value: String,
}

pub(super) fn fact(label: impl Into<String>, value: impl Into<String>) -> Fact {
    Fact {
        label: label.into(),
        value: value.into(),
    }
}

pub(super) fn plural(count: usize, noun: &str) -> String {
    format!("{count} {noun}{}", if count == 1 { "" } else { "s" })
}

pub(super) fn coverage(coverage: &[FleetCoverage], area: FleetArea) -> Option<&FleetCoverage> {
    coverage.iter().find(|entry| entry.area == area)
}

pub(super) fn missing(state: FleetCoverageState) -> bool {
    matches!(
        state,
        FleetCoverageState::Partial | FleetCoverageState::Unavailable
    )
}

/// A read that was not asked for and a kind that is not installed are no gaps.
pub(super) fn complete(coverage: &[FleetCoverage], gaps: usize) -> bool {
    gaps == 0 && !coverage.iter().any(|entry| missing(entry.state))
}

/// The line above the contexts, and whether every context was read completely.
pub(super) fn headline(slots: &[Slot<FleetContextReport>]) -> (bool, String) {
    let total = plural(slots.len(), "context");
    if slots.iter().any(Slot::fetching) {
        let answered = slots
            .iter()
            .filter(|slot| !slot.fetching() && slot.report().is_some())
            .count();
        return (false, format!("Read {answered} of {total}."));
    }
    let incomplete = slots
        .iter()
        .filter(|slot| {
            !slot
                .report()
                .is_some_and(|report| complete(&report.coverage, report.gaps.len()))
        })
        .count();
    if incomplete > 0 {
        return (
            false,
            format!("Incomplete: {incomplete} of {total} could not be read completely."),
        );
    }
    (true, format!("Read {total}."))
}

fn workloads(report: &FleetContextReport) -> String {
    let Some((state, known)) = coverage(&report.coverage, FleetArea::Workloads)
        .and_then(|entry| Some((entry.state, entry.known?)))
    else {
        return NOT_READ.into();
    };
    let read = match state {
        FleetCoverageState::Complete => "",
        FleetCoverageState::Partial => " read",
        _ => return NOT_READ.into(),
    };
    let counts = &report.workloads;
    let mut text = format!("{} of {known}{read} unavailable", counts.unavailable);
    if counts.unknown > 0 {
        text += &format!(", {} unknown", counts.unknown);
    }
    text
}

fn nodes(report: &FleetContextReport) -> String {
    let Some(nodes) = &report.nodes else {
        return NOT_READ.into();
    };
    let partial = coverage(&report.coverage, FleetArea::Nodes)
        .is_some_and(|entry| entry.state == FleetCoverageState::Partial);
    let read = if partial { " read" } else { "" };
    let mut text = format!("{} of {}{read} ready", nodes.ready, nodes.total);
    if nodes.cordoned > 0 {
        text += &format!(", {} cordoned", nodes.cordoned);
    }
    if nodes.under_pressure > 0 {
        text += &format!(", {} under pressure", nodes.under_pressure);
    }
    text
}

fn requests(report: &FleetContextReport, resource: &str) -> String {
    let entry = report.nodes.as_ref().and_then(|nodes| {
        nodes
            .resources
            .iter()
            .find(|entry| entry.resource == resource)
    });
    let Some((entry, requested)) = entry.and_then(|entry| Some((entry, entry.requested.as_ref()?)))
    else {
        return NOT_READ.into();
    };
    let percent = entry
        .requested_percent
        .map(|percent| format!(" ({percent}%)"))
        .unwrap_or_default();
    format!("{requested} of {}{percent}", entry.allocatable)
}

/// Whether nobody has asked for the TLS Secrets that this report leaves out.
pub(super) fn tls_not_requested(report: &FleetContextReport) -> bool {
    coverage(&report.coverage, FleetArea::TlsSecrets)
        .is_some_and(|entry| entry.state == FleetCoverageState::NotRequested)
}

fn tls_secrets(report: &FleetContextReport) -> String {
    if tls_not_requested(report) {
        return "Not read. Ask for them under Certificates.".into();
    }
    let entry = coverage(&report.coverage, FleetArea::TlsSecrets);
    match entry.and_then(|entry| Some((entry.state, entry.known?))) {
        Some((FleetCoverageState::Complete, known)) => format!("{known} read"),
        Some((FleetCoverageState::Partial, known)) => format!("{known} read, incomplete"),
        _ => NOT_READ.into(),
    }
}

pub(super) fn context_facts(
    report: &FleetContextReport,
    labels: Option<&ContextLabels>,
    reading_tls: bool,
) -> Vec<Fact> {
    let version = report
        .version
        .as_ref()
        .map_or(NOT_READ, |version| version.git_version.as_str());
    let tls = if reading_tls {
        "Reading".into()
    } else {
        tls_secrets(report)
    };
    let mut facts = vec![
        fact("Kubernetes", version),
        fact("Workloads", workloads(report)),
        fact("Nodes", nodes(report)),
        fact("CPU requests", requests(report, "cpu")),
        fact("Memory requests", requests(report, "memory")),
        fact("TLS Secrets", tls),
    ];
    if let Some(labels) = labels {
        let assigned = [("Environment", &labels.environment), ("Team", &labels.team)];
        facts.extend(
            assigned
                .into_iter()
                .filter_map(|(label, value)| Some(fact(label, value.clone()?))),
        );
    }
    facts
}

/// `CoreDNS: v1.12.1 → v1.11.3. Different`.
pub(super) fn comparison_line(
    row: &FleetDifference,
    baseline: &FleetContextReport,
    context: &FleetContextReport,
) -> String {
    let side = |report: &FleetContextReport, version: &Option<String>, absent: bool| {
        if let Some(version) = version {
            return version.clone();
        }
        let found = row.topic == FleetDifferenceTopic::AddOn
            && report.add_ons.iter().any(|add_on| add_on.name == row.label);
        let text = match (absent, found) {
            (true, _) => "Not found",
            // The add-on is there, and nothing names its version.
            (false, true) => "Unknown version",
            (false, false) => NOT_READ,
        };
        text.to_owned()
    };
    let left = side(
        baseline,
        &row.baseline,
        row.state == FleetDifferenceState::OnlyContext,
    );
    let right = side(
        context,
        &row.context,
        row.state == FleetDifferenceState::OnlyBaseline,
    );
    let state = match row.state {
        FleetDifferenceState::Same => "Same",
        FleetDifferenceState::Different => "Different",
        FleetDifferenceState::OnlyBaseline => "Only in the baseline",
        FleetDifferenceState::OnlyContext => "Only here",
        FleetDifferenceState::Unknown => "Unknown",
    };
    format!("{}: {left} → {right}. {state}", row.label)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Grouping {
    #[default]
    None,
    Environment,
    Team,
}

impl Grouping {
    pub(super) const ALL: [(Self, &'static str); 3] = [
        (Self::None, "None"),
        (Self::Environment, "Environment"),
        (Self::Team, "Team"),
    ];
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Group {
    /// Apart from every label, so a label that reads "No team" is its own group.
    pub key: String,
    pub label: String,
    pub contexts: Vec<String>,
}

/// Groups in the order of their first context, and the contexts without a label last.
pub(super) fn groups<'a>(
    contexts: impl Iterator<Item = &'a str>,
    labels: &BTreeMap<String, ContextLabels>,
    by: Grouping,
) -> Vec<Group> {
    let rest = match by {
        Grouping::None => return Vec::new(),
        Grouping::Environment => "No environment",
        Grouping::Team => "No team",
    };
    let mut groups: Vec<Group> = Vec::new();
    let mut unlabeled = Vec::new();
    for context in contexts {
        let label = labels.get(context).and_then(|labels| match by {
            Grouping::Team => labels.team.as_deref(),
            _ => labels.environment.as_deref(),
        });
        let Some(label) = label else {
            unlabeled.push(context.to_owned());
            continue;
        };
        match groups.iter_mut().find(|group| group.label == label) {
            Some(group) => group.contexts.push(context.to_owned()),
            None => groups.push(Group {
                key: format!("label:{label}"),
                label: label.to_owned(),
                contexts: vec![context.to_owned()],
            }),
        }
    }
    if !unlabeled.is_empty() {
        groups.push(Group {
            key: "unlabeled".into(),
            label: rest.into(),
            contexts: unlabeled,
        });
    }
    groups
}

/// A label as it is stored. Blank text is no label.
pub(super) fn label(text: &str) -> Option<String> {
    let text: String = text.trim().chars().take(LABEL_LENGTH).collect();
    let text = text.trim_end();
    (!text.is_empty()).then(|| text.to_owned())
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
