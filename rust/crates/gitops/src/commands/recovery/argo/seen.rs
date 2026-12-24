//! Which operation of an Application is the submitted one. Pure.
use super::super::earliest_after;
use super::super::reviewed::{self, Fit};
use super::{started_at, time};
use crate::commands::delivery::argo::report::{Report, items, text};
use crate::commands::json::at;
use crate::models::RecoveryRequest;
use chrono::{DateTime, FixedOffset};
use serde_json::Value;

/// What the Application shows of the submitted operation. `started` is `None` for an operation that
/// still waits.
pub(super) enum Seen<'a> {
    Started(&'a str),
    Pending,
    /// It can be the submitted one, and nothing tells it from another.
    Unclear {
        started: Option<&'a str>,
        message: &'static str,
    },
    /// Not the submitted one.
    Other {
        started: Option<&'a str>,
        message: &'static str,
    },
    Nothing,
}

const OTHER_SETTINGS: &str = "Argo CD ran an operation with other settings than the reviewed ones, so it is not this request.";
const UNEXPLAINED_SETTINGS: &str =
    "An operation has settings that KubeCove cannot match to the reviewed ones.";

pub(super) fn seen<'a>(request: &RecoveryRequest, report: &Report<'a>) -> Seen<'a> {
    let before = request.snapshot.operation.id.as_deref();
    let earliest = earliest_after(&request.submitted_at);
    let latest = started_at(report)
        .filter(|started| Some(*started) != before)
        // One from before the submission is not a result of it, nor did it replace it.
        .filter(|started| {
            time(started)
                .zip(earliest)
                .is_none_or(|(started, earliest)| started >= earliest)
        })
        .map(|started| latest(request, report, started));
    // Once an earlier report saw ours start, a waiting one is a later one.
    let waiting =
        (request.request_token.is_none() && report.requested()).then(|| waiting(request, report));
    match (latest, waiting) {
        (Some(started @ Seen::Started(_)), _) => started,
        // The one that ran is not known to be ours, and the one that waits can be.
        (_, Some(waiting @ (Seen::Pending | Seen::Unclear { .. }))) => waiting,
        (Some(latest), _) => latest,
        (None, Some(waiting)) => waiting,
        (None, None) => Seen::Nothing,
    }
}

/// Judges the operation in the status, which started at `started`.
fn latest<'a>(request: &RecoveryRequest, report: &Report<'a>, started: &'a str) -> Seen<'a> {
    const LATER: &str =
        "A later operation replaced this one, so its result can no longer be observed.";
    let other = |message| Seen::Other {
        started: Some(started),
        message,
    };
    let unclear = |message| Seen::Unclear {
        started: Some(started),
        message,
    };
    let operation = at(report.data(), "/status/operationState/operation").unwrap_or(&Value::Null);
    if at(operation, "/initiatedBy/automated") == Some(&Value::Bool(true)) {
        return other(
            "Argo CD ran an automated sync, so the result of this request can no longer be observed.",
        );
    }
    let now = time(started);
    // Another value than a time cannot be the start of an operation.
    let known = request.request_token.as_deref().and_then(time);
    if known.is_some() && now.is_some() && known != now {
        return other(LATER);
    }
    let fit = reviewed::fit(request, report.data(), operation);
    if fit == Some(Fit::Different) {
        return other(OTHER_SETTINGS);
    }
    let several = several_started(request, report, now);
    if request.submission_unconfirmed {
        return unclear(match fit {
            _ if several => {
                "More than one operation started since this request was sent, so KubeCove cannot tell which one is this request."
            }
            Some(Fit::Same) => {
                "An operation with the same settings ran. KubeCove cannot tell whether it is this request."
            }
            Some(_) => UNEXPLAINED_SETTINGS,
            None => "An operation ran. KubeCove cannot tell whether it is this request.",
        });
    }
    if several {
        return other(LATER);
    }
    // An earlier report already recognized it, and the Application can have changed since.
    if fit == Some(Fit::Unsure) && known.is_none() {
        return unclear(UNEXPLAINED_SETTINGS);
    }
    Seen::Started(started)
}

/// Whether another operation started before the latest one and can be the submitted one too. Argo
/// CD writes the start of every completed sync to the history, but not of a failed or selective one.
fn several_started(
    request: &RecoveryRequest,
    report: &Report<'_>,
    latest: Option<DateTime<FixedOffset>>,
) -> bool {
    let before = request.snapshot.operation.id.as_deref().and_then(time);
    let earliest = earliest_after(&request.submitted_at);
    items(report.data(), "/status/history")
        .iter()
        .filter_map(|entry| time(text(entry, "/deployStartedAt")?))
        .any(|other| {
            latest.is_some_and(|latest| other < latest)
                && before.is_none_or(|before| other > before)
                && earliest.is_none_or(|earliest| other >= earliest)
        })
}

/// Judges the operation that the controller has not started.
fn waiting<'a>(request: &RecoveryRequest, report: &Report<'a>) -> Seen<'a> {
    let unclear = |message| Seen::Unclear {
        started: None,
        message,
    };
    let operation = at(report.data(), "/operation").unwrap_or(&Value::Null);
    match reviewed::fit(request, report.data(), operation) {
        Some(Fit::Different) => Seen::Other {
            started: None,
            message: "An operation with other settings than the reviewed ones waits, so it is not this request.",
        },
        Some(Fit::Unsure) => unclear(UNEXPLAINED_SETTINGS),
        fit if request.submission_unconfirmed => unclear(if fit.is_some() {
            "An operation with the same settings waits. KubeCove cannot tell whether it is this request."
        } else {
            "An operation waits. KubeCove cannot tell whether it is this request."
        }),
        _ => Seen::Pending,
    }
}
