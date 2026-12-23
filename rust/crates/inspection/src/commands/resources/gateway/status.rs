//! Controller-reported conditions and the verdicts drawn from them.

use super::lookup::kube_failure_text;
use crate::models::{
    GatewayCondition, GatewayFreshness, GatewayObjectState, GatewayTone, GatewayVerdict,
    ResourceDetailRow,
};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::Condition;

pub(super) fn verdict(tone: GatewayTone, text: impl Into<String>) -> GatewayVerdict {
    GatewayVerdict {
        tone,
        text: text.into(),
    }
}

pub(super) fn row(label: &str, value: impl Into<String>) -> ResourceDetailRow {
    ResourceDetailRow {
        label: label.into(),
        value: value.into(),
    }
}

/// Conditions with their freshness against `generation`.
pub(super) fn conditions(
    reported: &[Condition],
    controller: Option<&str>,
    generation: Option<i64>,
) -> Vec<GatewayCondition> {
    let text = |value: &str| (!value.trim().is_empty()).then(|| value.to_owned());
    reported
        .iter()
        .map(|condition| GatewayCondition {
            controller: controller.map(str::to_owned),
            condition_type: condition.type_.clone(),
            status: condition.status.clone(),
            reason: text(&condition.reason),
            message: text(&condition.message),
            observed_generation: condition.observed_generation,
            generation,
            freshness: match (condition.observed_generation, generation) {
                (Some(observed), Some(current)) if observed < current => GatewayFreshness::Stale,
                (Some(_), Some(_)) => GatewayFreshness::Current,
                _ => GatewayFreshness::Unknown,
            },
        })
        .collect()
}

/// Marks a negative outcome that describes an older generation.
pub(super) fn stale_suffix(freshness: GatewayFreshness) -> &'static str {
    if freshness == GatewayFreshness::Stale {
        " (stale status)"
    } else {
        ""
    }
}

/// What the conditions of one type say together. Several controllers can
/// report on one parent, so the least favorable report wins.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Report {
    Absent,
    True,
    /// `True`, but for an older generation.
    StaleTrue,
    /// `True`, without the generation it applies to.
    UndatedTrue,
    False(String),
    Unknown,
}

pub(super) fn report(conditions: &[GatewayCondition], condition_type: &str) -> Report {
    let rank = |report: &Report| match report {
        Report::Absent => 0,
        Report::True => 1,
        Report::UndatedTrue => 2,
        Report::StaleTrue => 3,
        Report::Unknown => 4,
        Report::False(_) => 5,
    };
    conditions
        .iter()
        .filter(|condition| condition.condition_type == condition_type)
        .map(
            |condition| match (condition.status.as_str(), condition.freshness) {
                ("True", GatewayFreshness::Current) => Report::True,
                ("True", GatewayFreshness::Stale) => Report::StaleTrue,
                ("True", GatewayFreshness::Unknown) => Report::UndatedTrue,
                ("False", freshness) => Report::False(format!(
                    "{}{}",
                    condition.reason.as_deref().unwrap_or("no reason reported"),
                    stale_suffix(freshness)
                )),
                _ => Report::Unknown,
            },
        )
        .max_by_key(rank)
        .unwrap_or(Report::Absent)
}

/// The verdict for a condition that should be `True`, such as `Accepted`.
pub(super) fn positive(
    conditions: &[GatewayCondition],
    condition_type: &str,
    word: &str,
) -> GatewayVerdict {
    if conditions.is_empty() {
        return verdict(GatewayTone::Warning, "No controller status");
    }
    match report(conditions, condition_type) {
        Report::True => verdict(GatewayTone::Success, word),
        Report::StaleTrue => verdict(GatewayTone::Warning, format!("{word}, stale status")),
        Report::UndatedTrue => verdict(
            GatewayTone::Warning,
            format!("{word}, status generation not reported"),
        ),
        Report::False(reason) => verdict(
            GatewayTone::Error,
            format!("Not {}: {reason}", word.to_lowercase()),
        ),
        Report::Unknown => verdict(GatewayTone::Warning, format!("{word}: unknown")),
        Report::Absent => verdict(
            GatewayTone::Warning,
            format!("{condition_type} not reported"),
        ),
    }
}

/// Replaces a favorable verdict when references are reported unresolved.
pub(super) fn with_resolved_refs(
    base: GatewayVerdict,
    conditions: &[GatewayCondition],
) -> GatewayVerdict {
    if base.tone == GatewayTone::Error {
        return base;
    }
    match report(conditions, "ResolvedRefs") {
        Report::False(reason) => verdict(
            GatewayTone::Error,
            format!("{}, references unresolved: {reason}", base.text),
        ),
        Report::Unknown => verdict(
            GatewayTone::Warning,
            format!("{}, reference status unknown", base.text),
        ),
        Report::StaleTrue if base.tone == GatewayTone::Success => verdict(
            GatewayTone::Warning,
            format!("{}, stale reference status", base.text),
        ),
        Report::UndatedTrue if base.tone == GatewayTone::Success => verdict(
            GatewayTone::Warning,
            format!("{}, reference status generation not reported", base.text),
        ),
        _ => base,
    }
}

pub(super) fn state_text(state: GatewayObjectState, message: Option<&str>) -> String {
    match state {
        GatewayObjectState::Found => "Found".into(),
        GatewayObjectState::Missing => "Not found".into(),
        GatewayObjectState::Denied => "Permission denied".into(),
        GatewayObjectState::Failed => kube_failure_text(message),
        GatewayObjectState::Unsupported => "Not checked: this kind is not looked up".into(),
        GatewayObjectState::NotRead => "Not checked: too many references in one route".into(),
    }
}
