//! What an Application shows about one Argo CD operation. Pure: it only reads the report.
//!
//! Argo CD gives an operation no ID. `startedAt` is set once and kept through retries, so it tells
//! one operation from another.
mod seen;

use super::revision;
use super::stages::{Basis, Operation, after, stage, unshown};
use super::workloads::Observed;
use crate::commands::delivery::argo::report::{Report, items, slots, text};
use crate::commands::delivery::flux::object::title;
use crate::commands::delivery::redact::without_credentials;
use crate::commands::json::at;
use crate::models::{
    DeliveryBasis, DeliveryEvidence, DeliveryObjectRef, RecoveryAction, RecoveryRequest,
    RecoveryStage, RecoveryStageKind as Kind, RecoveryStageState as State,
};
use chrono::{DateTime, FixedOffset};
use seen::{Seen, seen};
use serde_json::Value;

pub(super) fn operation(request: &RecoveryRequest, report: &Report<'_>) -> Operation {
    match request.action {
        RecoveryAction::ArgoTerminate => terminate(request, report),
        RecoveryAction::ArgoResourceAction => resource_action(request),
        _ => sync(request, report),
    }
}

fn started_at<'a>(report: &Report<'a>) -> Option<&'a str> {
    report.text("/status/operationState/startedAt")
}

fn time(value: &str) -> Option<DateTime<FixedOffset>> {
    DateTime::parse_from_rfc3339(value).ok()
}

/// Whether Argo CD compared the Application after its latest operation ended.
pub(super) fn compared_since_operation(report: &Report<'_>) -> bool {
    let at = |pointer| report.text(pointer).and_then(time);
    match (
        at("/status/reconciledAt"),
        at("/status/operationState/finishedAt"),
    ) {
        (Some(compared), Some(finished)) => compared >= finished,
        _ => false,
    }
}

fn not_applicable(kind: Kind, message: &'static str) -> RecoveryStage {
    stage(kind, State::NotApplicable, message, Vec::new())
}

/// The stages of a request that the Application does not show.
fn unseen(
    request: &RecoveryRequest,
    message: &'static str,
    evidence: Vec<DeliveryEvidence>,
) -> (RecoveryStage, RecoveryStage, RecoveryStage) {
    let (accepted, acknowledged) =
        unshown(request, "Argo CD accepted the request.", message, evidence);
    let finished = after(&acknowledged, Kind::Finished);
    (accepted, acknowledged, finished)
}

fn sync(request: &RecoveryRequest, report: &Report<'_>) -> Operation {
    let shown = |started: Option<&str>| {
        vec![match started {
            Some(started) => report.reported("status.operationState.startedAt", Some(started)),
            None => report.fact(DeliveryBasis::Declared, "operation", None),
        }]
    };
    let (accepted, acknowledged) = match seen(request, report) {
        Seen::Started(started) => (
            stage(
                Kind::Accepted,
                State::Confirmed,
                "Argo CD stored the operation.",
                shown(Some(started)),
            ),
            stage(
                Kind::Acknowledged,
                State::Confirmed,
                format!("Argo CD started the operation at {started}."),
                shown(Some(started)),
            ),
        ),
        Seen::Pending => (
            stage(
                Kind::Accepted,
                State::Confirmed,
                "Argo CD stored the operation.",
                shown(None),
            ),
            stage(
                Kind::Acknowledged,
                State::Waiting,
                "The Argo CD controller has not started the operation.",
                shown(None),
            ),
        ),
        Seen::Unclear { started, message } => {
            return unclear(request, report, started.is_some(), message, shown(started));
        }
        Seen::Other { started, message } => (
            // Only a lost answer leaves open whether Argo CD stored the operation.
            if request.submission_unconfirmed {
                stage(
                    Kind::Accepted,
                    State::Unknown,
                    "The Application does not show this operation, so whether it was stored is not known.",
                    shown(started),
                )
            } else {
                stage(
                    Kind::Accepted,
                    State::Confirmed,
                    "Argo CD accepted the operation, and the Application no longer shows it.",
                    shown(started),
                )
            },
            stage(
                Kind::Acknowledged,
                State::Superseded,
                message,
                shown(started),
            ),
        ),
        Seen::Nothing => {
            let (accepted, acknowledged, _) = unseen(
                request,
                "The Application shows neither a pending nor a new operation.",
                vec![report.reported("status.operationState", started_at(report))],
            );
            (accepted, acknowledged)
        }
    };
    if acknowledged.state != State::Confirmed {
        let finished = after(&acknowledged, Kind::Finished);
        let revision = after(&finished, Kind::Revision);
        return Operation {
            basis: Basis::of(&finished, &revision),
            accepted,
            acknowledged,
            finished,
            revision,
        };
    }
    let finished = finished(report);
    let dry_run = at(
        report.data(),
        "/status/operationState/operation/sync/dryRun",
    ) == Some(&Value::Bool(true));
    let revision = if dry_run {
        not_applicable(Kind::Revision, "A dry run applies nothing.")
    } else if finished.state == State::Confirmed {
        applied(request, report)
    } else if finished.state == State::Failed {
        stage(
            Kind::Revision,
            State::Failed,
            "The operation did not succeed, so Argo CD does not report its revision applied.",
            vec![report.reported("status.operationState.phase", report.operation_time())],
        )
    } else {
        after(&finished, Kind::Revision)
    };
    Operation {
        basis: if dry_run {
            Basis::NoWorkload("A dry run changes no workload.")
        } else {
            Basis::of(&finished, &revision)
        },
        accepted,
        acknowledged,
        finished,
        revision,
    }
}

/// The stages of an operation that can be the submitted one. Whether it still runs is a fact
/// either way, and decides when another submission can no longer collide with it.
fn unclear(
    request: &RecoveryRequest,
    report: &Report<'_>,
    started: bool,
    message: &'static str,
    evidence: Vec<DeliveryEvidence>,
) -> Operation {
    let (accepted, acknowledged, _) = unseen(request, message, evidence.clone());
    let phase = report
        .text("/status/operationState/phase")
        .filter(|phase| started && matches!(*phase, "Succeeded" | "Failed" | "Error"));
    let finished = match phase {
        Some(phase) => stage(
            Kind::Finished,
            State::Unknown,
            format!("That operation ended as {phase}."),
            vec![report.reported("status.operationState.phase", report.operation_time())],
        ),
        None => stage(
            Kind::Finished,
            State::Waiting,
            "That operation has not ended.",
            evidence,
        ),
    };
    let revision = after(&finished, Kind::Revision);
    Operation {
        basis: Basis::of(&finished, &revision),
        accepted,
        acknowledged,
        finished,
        revision,
    }
}

/// Controller text without credentials and without the period that a message adds.
fn message(report: &Report<'_>) -> Option<String> {
    report
        .text("/status/operationState/message")
        .map(|message| {
            without_credentials(message)
                .trim()
                .trim_end_matches('.')
                .to_string()
        })
}

fn finished(report: &Report<'_>) -> RecoveryStage {
    let phase = report
        .text("/status/operationState/phase")
        .unwrap_or_default();
    let because = message(report).map_or_else(String::new, |message| format!(": {message}"));
    let (state, text) = match phase {
        "Succeeded" => (State::Confirmed, "The operation succeeded.".to_string()),
        "Failed" | "Error" => (
            State::Failed,
            format!("The operation ended as {phase}{because}."),
        ),
        "Terminating" => (
            State::Waiting,
            "The operation is being terminated.".to_string(),
        ),
        // Argo CD sets the end of an attempt on a running operation only while it waits to retry.
        "Running" if report.text("/status/operationState/finishedAt").is_some() => (
            State::Waiting,
            format!("An attempt failed and Argo CD will retry{because}."),
        ),
        "Running" => (
            State::Waiting,
            "The operation is still running.".to_string(),
        ),
        _ => (
            State::Unknown,
            "Argo CD reports no known phase for the operation.".to_string(),
        ),
    };
    stage(
        Kind::Finished,
        state,
        text,
        vec![report.reported("status.operationState.phase", report.operation_time())],
    )
}

fn applied(request: &RecoveryRequest, report: &Report<'_>) -> RecoveryStage {
    let result = at(report.data(), "/status/operationState/syncResult").unwrap_or(&Value::Null);
    let applied: Vec<&str> = slots(result)
        .into_iter()
        .map(Option::unwrap_or_default)
        .collect();
    let mut revision = revision::compare(
        &title(&report.object),
        &request.intended_revisions,
        &applied,
        &request.snapshot.applied_revisions,
        vec![
            report.reported("status.operationState.syncResult", report.operation_time()),
            report.reported("status.sync", report.text("/status/reconciledAt")),
        ],
    );
    // A rollback is out of sync with the configured revision on purpose.
    if revision.state == State::Confirmed
        && request.action != RecoveryAction::ArgoRollback
        && compared_since_operation(report)
        && report.text("/status/sync/status") == Some("OutOfSync")
    {
        revision.message = format!(
            "{}, but some of its resources are still OutOfSync.",
            revision.message.trim_end_matches('.')
        );
    }
    revision
}

fn terminate(request: &RecoveryRequest, report: &Report<'_>) -> Operation {
    const REASON: &str = "A termination delivers nothing.";
    let ended = |phase: Option<&str>| matches!(phase, Some("Succeeded" | "Failed" | "Error"));
    let before = &request.snapshot.operation;
    let phase = report.text("/status/operationState/phase");
    let current = started_at(report);
    let evidence = || vec![report.reported("status.operationState.phase", report.operation_time())];
    let confirmed = |kind, message: &str| stage(kind, State::Confirmed, message, evidence());
    let nothing_ran = before.id.is_none() || ended(before.phase.as_deref());
    let (accepted, acknowledged, finished) = if nothing_ran {
        unseen(
            request,
            "No operation was running before the request, so there was none to terminate.",
            evidence(),
        )
    } else if current.is_none() {
        unseen(
            request,
            "The Application no longer reports the operation.",
            evidence(),
        )
    } else if current == before.id.as_deref() && !ended(phase) {
        if phase == Some("Terminating") {
            (
                confirmed(Kind::Accepted, "Argo CD stored the termination."),
                confirmed(Kind::Acknowledged, "Argo CD is terminating the operation."),
                stage(
                    Kind::Finished,
                    State::Waiting,
                    "The operation is being terminated.",
                    evidence(),
                ),
            )
        } else {
            unseen(
                request,
                "The operation still runs, and Argo CD does not report a termination.",
                evidence(),
            )
        }
    } else {
        let message = if current != before.id.as_deref() {
            "The operation ended and a later one started, and resources it already applied may remain."
                .to_string()
        } else if phase == Some("Succeeded") {
            "The operation succeeded before it was terminated, so what it applied remains.".into()
        } else {
            format!(
                "The operation ended as {}, and resources it already applied may remain.",
                phase.unwrap_or_default()
            )
        };
        (
            confirmed(Kind::Accepted, "The operation no longer runs."),
            confirmed(Kind::Acknowledged, "Argo CD ended the operation."),
            confirmed(Kind::Finished, &message),
        )
    };
    Operation {
        accepted,
        acknowledged,
        finished,
        revision: not_applicable(Kind::Revision, REASON),
        basis: Basis::NoWorkload(REASON),
    }
}

fn resource_action(request: &RecoveryRequest) -> Operation {
    const REASON: &str = "Argo CD records no operation for a resource action, so only the resource shows its result.";
    Operation {
        accepted: not_applicable(Kind::Accepted, REASON),
        acknowledged: not_applicable(Kind::Acknowledged, REASON),
        finished: not_applicable(Kind::Finished, REASON),
        revision: not_applicable(Kind::Revision, REASON),
        basis: Basis::Change {
            lost: request.submission_unconfirmed,
        },
    }
}

/// Whether the latest sync covers `object`. A selective sync names the resources it applies.
pub(super) fn covers(report: &Report<'_>, object: &DeliveryObjectRef) -> bool {
    let selected = items(
        report.data(),
        "/status/operationState/operation/sync/resources",
    );
    let group = object
        .api_version
        .as_deref()
        .and_then(|version| version.split_once('/'))
        .map(|(group, _)| group);
    selected.is_empty()
        || selected.iter().any(|resource| {
            text(resource, "/group") == group
                && text(resource, "/kind") == Some(object.kind.as_str())
                && text(resource, "/name") == Some(object.name.as_str())
                // Without one the resource is in the destination namespace.
                && text(resource, "/namespace")
                    .is_none_or(|namespace| object.namespace.as_deref() == Some(namespace))
        })
}

/// Marks workloads that the sync did not bring to their desired state, so nothing they show is a
/// result of it.
pub(super) fn mark_untouched(
    request: &RecoveryRequest,
    report: &Report<'_>,
    observed: &mut [Observed],
) {
    let compared = compared_since_operation(report);
    for item in observed {
        let object = &item.workload.object;
        item.untouched = if !covers(report, object) {
            Some("the sync did not include it")
        } else if compared
            && request.action != RecoveryAction::ArgoRollback
            && report
                .managed_object(object)
                .is_some_and(|(_, entry)| text(entry, "/status") == Some("OutOfSync"))
        {
            Some("Argo CD still reports it OutOfSync")
        } else {
            None
        };
    }
}
