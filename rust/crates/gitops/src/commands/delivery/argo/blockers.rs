//! What holds an Application's next change and the state that leaves it in.
use super::report::{Report, first_failure, text};
use super::sync_windows::{self, Access, Attempt, Evaluation, Selected, WindowFact};
use crate::commands::delivery::redact::safe;
use crate::commands::json::at;
use crate::models::{
    DeliveryBasis, DeliveryBlocker, DeliveryBlockerKind, DeliveryDestinationState,
    DeliveryEvidence, DeliveryGap, DeliveryGapReason, DeliveryObjectRef, DeliveryRevisionRole,
    DeliveryState,
};
use chrono::{DateTime, Utc};
use kube::api::DynamicObject;
use serde_json::Value;
use std::fmt::Write as _;

/// What Argo CD writes on a running sync that a window stops.
pub(super) const REPORTED_WINDOW: &str = "Sync operation blocked by sync window";
const MAX_MESSAGE: usize = 300;

/// The Application's `AppProject`, or the gap its failed read left.
pub(super) struct Project {
    pub(super) object: DeliveryObjectRef,
    pub(super) read: Result<DynamicObject, DeliveryGap>,
}

#[derive(Debug)]
pub(super) struct Conclusion {
    pub(super) state: DeliveryState,
    pub(super) blockers: Vec<DeliveryBlocker>,
    pub(super) gaps: Vec<DeliveryGap>,
}

/// Where the latest operation stands against the available revision.
struct Progress {
    running: bool,
    failed: bool,
    /// Out of sync, and Argo CD would start a sync for it: not when the comparison is of an earlier
    /// spec or the Application is being deleted.
    pending: bool,
}

impl Progress {
    fn of(report: &Report<'_>) -> Self {
        let phase = report.text("/status/operationState/phase");
        let running = report.requested() || matches!(phase, Some("Running" | "Terminating"));
        let stale = report.compared_to_older_spec();
        let out_of_sync = report.text("/status/sync/status") == Some("OutOfSync");
        Self {
            running,
            failed: !running
                && matches!(phase, Some("Failed" | "Error"))
                && !stale
                && attempted_available(report),
            pending: !running && out_of_sync && !stale && !report.deleting(),
        }
    }
}

/// Whether the latest sync was of the revisions and sources available now. A failed sync of
/// earlier ones does not stop these.
fn attempted_available(report: &Report<'_>) -> bool {
    let available = report.slots(DeliveryRevisionRole::Available);
    let attempted = report.slots(DeliveryRevisionRole::Attempted);
    !report.other_sources(DeliveryRevisionRole::Attempted)
        && (available.is_empty()
            || attempted.is_empty()
            || available.len() == attempted.len()
                && available
                    .iter()
                    .zip(&attempted)
                    .all(|(available, attempted)| {
                        available.is_none() || attempted.is_none() || available == attempted
                    }))
}

/// Whether sync windows can decide anything about the Application now, so its project is needed.
pub(super) fn needs_project(report: &Report<'_>) -> bool {
    let progress = Progress::of(report);
    progress.running || progress.pending
}

/// `project` is needed only when [`needs_project`] says so.
pub(super) fn conclude(
    report: &Report<'_>,
    project: Option<&Project>,
    now: DateTime<Utc>,
) -> Conclusion {
    let progress = Progress::of(report);
    let mut blockers = Vec::new();
    let mut gaps = Vec::new();
    let automated = automated(report);
    if progress.failed {
        blockers.push(failure(report));
    }
    let mut windows_known = true;
    if let Some(project) = project
        && (progress.running || progress.pending)
        && report.text("/status/operationState/phase") != Some("Terminating")
    {
        let access = window_blocker(
            report,
            project,
            attempt(report, &progress, automated.is_ok()),
            now,
            &mut blockers,
            &mut gaps,
        );
        windows_known = access != Access::Unknown;
    }
    if progress.pending
        && let Err(field) = automated
    {
        blockers.push(DeliveryBlocker {
            kind: DeliveryBlockerKind::ManualSync,
            intentional: true,
            message: "Automated sync is off, so a person has to start the sync".into(),
            evidence: vec![report.fact(DeliveryBasis::Declared, field, None)],
            inspect: report.object.clone(),
            next_eligible_at: None,
        });
    }
    let state = if progress.failed {
        DeliveryState::Failed
    } else if !blockers.is_empty() {
        DeliveryState::Held
    } else if progress.running {
        DeliveryState::Progressing
    } else {
        match undelivered(report, windows_known) {
            None => DeliveryState::Delivered,
            Some(message) => {
                gaps.push(DeliveryGap {
                    reason: DeliveryGapReason::NotReported,
                    message,
                    object: Some(report.object.clone()),
                });
                DeliveryState::Unverified
            }
        }
    };
    Conclusion {
        state,
        blockers,
        gaps,
    }
}

/// Why the report does not show the available revision delivered, or `None` when it does.
fn undelivered(report: &Report<'_>, windows_known: bool) -> Option<String> {
    if report.compared_to_older_spec() {
        return Some(
            "Argo CD last compared an earlier version of this Application's spec, so its sync status is out of date.".into(),
        );
    }
    let sync = report.text("/status/sync/status");
    let available = report.every_revision(DeliveryRevisionRole::Available);
    if sync == Some("OutOfSync") {
        return Some(if report.deleting() {
            "The Application is being deleted, so Argo CD no longer syncs it.".into()
        } else if !windows_known {
            "The Application is OutOfSync with automated sync on. Whether a sync window holds it is unverified.".into()
        } else if available.is_none()
            || report
                .every_revision(DeliveryRevisionRole::Attempted)
                .is_none()
        {
            "The Application is OutOfSync with automated sync on. Argo CD does not report both the revision it compared and the one it last synced, so why it waits is unknown.".into()
        } else if available == report.every_revision(DeliveryRevisionRole::Attempted)
            && !report.other_sources(DeliveryRevisionRole::Attempted)
            && report.text("/status/operationState/phase") == Some("Succeeded")
        {
            "The Application is still OutOfSync after Argo CD synced this revision. Automated sync retries it only for self-heal, and prunes only when pruning is on.".into()
        } else {
            "The Application is OutOfSync with automated sync on, and no window in its own project holds it. Sync windows inherited from a global project are not read.".into()
        });
    }
    if sync != Some("Synced") {
        return Some(format!(
            "Argo CD reports sync status {}, so what is pending is unknown.",
            sync.unwrap_or("nothing")
        ));
    }
    let slots = report.slots(DeliveryRevisionRole::Applied);
    let none = slots.is_empty();
    let applied = report.of_every_source(slots);
    let other_sources = report.other_sources(DeliveryRevisionRole::Applied);
    if none {
        Some("Argo CD reports no completed sync in its history.".into())
    } else if available.is_none() {
        Some("Argo CD does not report which revision it compared for every source.".into())
    } else if other_sources && !report.names_compared_sources() {
        Some("Argo CD found nothing to sync, but its last completed sync was from other sources than the spec names now, and it does not report which ones it compared.".into())
    } else if !other_sources && applied.is_none() {
        Some("Argo CD does not report which revision it last synced for every source.".into())
    } else if (other_sources || available != applied)
        && matches!(
            report.text("/status/operationState/phase"),
            Some("Failed" | "Error")
        )
    {
        // Synced does not cover hooks, and Argo CD does not run a failed one again for a later
        // commit that changes nothing.
        Some("Argo CD found nothing to sync at the available revision, but its last sync, of another one, failed. What that sync left undone, such as a hook, is unknown.".into())
    } else {
        // The applied revision can be an earlier one, or of an earlier source: Argo CD starts no
        // sync, and adds no history, for a change that leaves the Application's objects as they
        // are. Synced covers the available revision of the sources it compared.
        None
    }
}

/// Whether automated sync is on. The error is the field that turns it off.
pub(super) fn automated(report: &Report<'_>) -> Result<(), &'static str> {
    match at(report.data(), "/spec/syncPolicy/automated").filter(|value| value.is_object()) {
        None => Err("spec.syncPolicy.automated"),
        Some(policy) if policy.get("enabled") == Some(&Value::Bool(false)) => {
            Err("spec.syncPolicy.automated.enabled")
        }
        Some(_) => Ok(()),
    }
}

/// The sync that the windows decide about: the running one, or else the next one.
fn attempt(report: &Report<'_>, progress: &Progress, automated: bool) -> Attempt {
    let by_controller =
        |pointer: &str| at(report.data(), pointer).and_then(Value::as_bool) == Some(true);
    if report.requested() {
        return Attempt {
            manual: !by_controller("/operation/initiatedBy/automated"),
            started: None,
        };
    }
    if progress.running {
        return Attempt {
            manual: !by_controller("/status/operationState/operation/initiatedBy/automated"),
            started: report
                .text("/status/operationState/startedAt")
                .and_then(|time| time.parse().ok()),
        };
    }
    Attempt {
        manual: !automated,
        started: None,
    }
}

fn window_blocker(
    report: &Report<'_>,
    project: &Project,
    attempt: Attempt,
    now: DateTime<Utc>,
    blockers: &mut Vec<DeliveryBlocker>,
    gaps: &mut Vec<DeliveryGap>,
) -> Access {
    let evaluation = match &project.read {
        Ok(object) => {
            let destination = |field: &str| {
                report
                    .text(&format!("/spec/destination/{field}"))
                    .unwrap_or("")
            };
            sync_windows::evaluate(
                object
                    .data
                    .pointer("/spec/syncWindows")
                    .unwrap_or(&Value::Null),
                &Selected {
                    application: &report.object.name,
                    destination_name: destination("name"),
                    destination_server: destination("server"),
                    destination_namespace: destination("namespace"),
                },
                attempt,
                now,
            )
        }
        Err(gap) => {
            gaps.push(DeliveryGap {
                message: format!("{} Its sync windows are unknown.", gap.message),
                ..gap.clone()
            });
            return reported_window(report, project, blockers);
        }
    };
    for window in &evaluation.uncertain {
        gaps.push(DeliveryGap {
            reason: DeliveryGapReason::Unavailable,
            message: format!(
                "Project {}: {} {}.",
                project.object.name, window.label, window.reason
            ),
            object: Some(project.object.clone()),
        });
    }
    match evaluation.access {
        Access::Allowed => {}
        Access::Unknown => return reported_window(report, project, blockers),
        Access::Denied => {
            if let Some(reason) = &evaluation.no_next {
                gaps.push(DeliveryGap {
                    reason: DeliveryGapReason::Unavailable,
                    message: format!("When the sync window hold ends is unknown: {reason}."),
                    object: Some(project.object.clone()),
                });
            }
            blockers.push(denied(project, attempt, evaluation));
            return Access::Denied;
        }
    }
    evaluation.access
}

/// Argo CD's own word that a window stops a running sync, for when `KubeCove` cannot tell.
fn reported_window(
    report: &Report<'_>,
    project: &Project,
    blockers: &mut Vec<DeliveryBlocker>,
) -> Access {
    let running = report.text("/status/operationState/phase") == Some("Running");
    let message = report.text("/status/operationState/message").unwrap_or("");
    if !running || !message.starts_with(REPORTED_WINDOW) {
        return Access::Unknown;
    }
    blockers.push(DeliveryBlocker {
        kind: DeliveryBlockerKind::SyncWindow,
        intentional: true,
        message: format!(
            "Argo CD reports that a sync window of project {} stops the running sync",
            project.object.name
        ),
        evidence: vec![report.fact(
            DeliveryBasis::ControllerReport,
            "status.operationState.message",
            None,
        )],
        inspect: project.object.clone(),
        next_eligible_at: None,
    });
    Access::Denied
}

fn denied(project: &Project, attempt: Attempt, evaluation: Evaluation) -> DeliveryBlocker {
    let sync = if attempt.manual {
        "sync"
    } else {
        "automated sync"
    };
    let first = evaluation.denying.first();
    let mut message = format!("Project {} denies {sync}", project.object.name);
    if let Some(WindowFact { label, reason, .. }) = first {
        let _ = write!(message, ": {label} {reason}");
    }
    match evaluation.denying.len() {
        0 | 1 => {}
        2 => message.push_str(", and so does 1 more window"),
        count => {
            let _ = write!(message, ", and so do {} more windows", count - 1);
        }
    }
    if evaluation.manual_allowed {
        message.push_str(". A manual sync is allowed");
    }
    DeliveryBlocker {
        kind: DeliveryBlockerKind::SyncWindow,
        intentional: !evaluation.invalid,
        message,
        evidence: evaluation
            .denying
            .iter()
            .map(|window| DeliveryEvidence {
                basis: DeliveryBasis::Inferred,
                object: project.object.clone(),
                field: format!("spec.syncWindows[{}]", window.index),
                recorded_at: None,
            })
            .collect(),
        inspect: project.object.clone(),
        next_eligible_at: evaluation.next_allowed,
    }
}

/// The latest operation failed at the available revision.
fn failure(report: &Report<'_>) -> DeliveryBlocker {
    let time = report.operation_time();
    let reported = |field: &str| report.fact(DeliveryBasis::ControllerReport, field, time);
    let mut evidence = vec![reported("status.operationState.phase")];
    let operation = report.text("/status/operationState/message");
    let Some(failure) = first_failure(report) else {
        evidence.push(reported("status.operationState.message"));
        return DeliveryBlocker {
            kind: DeliveryBlockerKind::Reconcile,
            intentional: false,
            message: with_reason("The sync failed", operation),
            evidence,
            inspect: report.object.clone(),
            next_eligible_at: None,
        };
    };
    let result = failure.result;
    let hook = text(result, "/hookType").is_some();
    let at = |field: &str| {
        reported(&format!(
            "status.operationState.syncResult.resources[{}].{field}",
            failure.index
        ))
    };
    evidence.push(at(if hook { "hookPhase" } else { "status" }));
    let wave = failure.wave.map_or_else(String::new, |(position, wave)| {
        evidence.push(report.fact(
            DeliveryBasis::ControllerReport,
            &format!("status.resources[{position}].syncWave"),
            None,
        ));
        format!(" wave {wave}")
    });
    let reason = text(result, "/message");
    if reason.is_some() {
        evidence.push(at("message"));
    }
    DeliveryBlocker {
        kind: DeliveryBlockerKind::Reconcile,
        intentional: false,
        message: with_reason(
            &format!(
                "The sync failed in {}{wave} at {}{} {}",
                failure.phase,
                if hook { "hook " } else { "" },
                text(result, "/kind").unwrap_or("resource"),
                text(result, "/name").unwrap_or("without a name"),
            ),
            reason.or(operation),
        ),
        evidence,
        // The failed object is in the destination, which is this context only when it says so and
        // the sync did not go to an earlier one.
        inspect: report
            .resource_ref(result)
            .filter(|_| {
                report.destination().state == DeliveryDestinationState::SameCluster
                    && !report.compared_to_older_spec()
            })
            .unwrap_or_else(|| report.object.clone()),
        next_eligible_at: None,
    }
}

pub(super) fn with_reason(what: &str, reason: Option<&str>) -> String {
    let Some(reason) = reason else {
        return what.to_string();
    };
    let reason = safe(reason.trim());
    match reason.char_indices().nth(MAX_MESSAGE) {
        Some((end, _)) => [what, ": ", &reason[..end], "…"].concat(),
        None => [what, ": ", &*reason].concat(),
    }
}
