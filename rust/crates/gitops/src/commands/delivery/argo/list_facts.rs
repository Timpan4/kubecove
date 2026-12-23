//! The delivery facts one Application in a list establishes on its own.
//!
//! Its `AppProject` is not read here, so a sync window is known only when Argo CD itself reports
//! it on a running sync. The delivery trace evaluates the windows.
use super::blockers::{REPORTED_WINDOW, automated, conclude, with_reason};
use super::report::{Report, text};
use crate::commands::json::at;
use crate::models::{DeliveryListFacts, DeliveryObjectRef, DeliveryProblem, DeliveryState};
use chrono::{DateTime, Utc};
use kube::api::DynamicObject;
use std::borrow::Cow;

pub(super) fn facts(
    cluster: &str,
    app: &DynamicObject,
    now: DateTime<Utc>,
) -> (DeliveryListFacts, DeliveryObjectRef) {
    let report = Report::new(cluster, app);
    let sync = report.text("/status/sync/status");
    let health = report.text("/status/health/status");
    let phase = report.text("/status/operationState/phase");
    let older = report.compared_to_older_spec();
    let compared = report.text("/status/reconciledAt");
    let (problem, reason) = problem(&report, sync, health, older, now);
    let facts = DeliveryListFacts {
        problem,
        reason,
        readiness: if report.requested() {
            "Requested".into()
        } else {
            phase.map_or("Not reported".into(), |phase| phase.to_string().into())
        },
        suspension: if automated(&report).is_ok() {
            "On"
        } else {
            "Off"
        }
        .into(),
        freshness: match (older, sync.or(compared)) {
            (true, _) => "Compared an earlier spec",
            (false, Some(_)) => "No newer spec seen",
            (false, None) => "Not reported",
        }
        .into(),
        reported_at: compared.map(str::to_string),
        // The row names the sync status, health and project itself.
        sync: None,
        workload_health: None,
        owner: None,
    };
    (facts, report.object)
}

fn problem(
    report: &Report<'_>,
    sync: Option<&str>,
    health: Option<&str>,
    older: bool,
    now: DateTime<Utc>,
) -> (DeliveryProblem, Cow<'static, str>) {
    let error = at(report.data(), "/status/conditions")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .find_map(|condition| {
            // A comparison of an earlier spec says nothing about the current one.
            let kind = text(condition, "/type")
                .filter(|kind| kind.ends_with("Error") && !(older && *kind == "ComparisonError"))?;
            Some((kind, text(condition, "/message")))
        });
    if let Some((kind, message)) = error {
        return (
            DeliveryProblem::Failed,
            with_reason(&["Argo CD reports ", kind].concat(), message).into(),
        );
    }
    let mut conclusion = conclude(report, None, now);
    let blocker = conclusion
        .blockers
        .into_iter()
        .next()
        .map_or_default(|blocker| blocker.message);
    match conclusion.state {
        DeliveryState::Failed => (DeliveryProblem::Failed, blocker.into()),
        DeliveryState::Held | DeliveryState::Blocked => (DeliveryProblem::Held, blocker.into()),
        DeliveryState::Progressing => {
            let phase = report.text("/status/operationState/phase");
            let stopped = report
                .text("/status/operationState/message")
                .is_some_and(|message| message.starts_with(REPORTED_WINDOW));
            let (problem, reason) = if report.requested() {
                (
                    DeliveryProblem::InProgress,
                    "A sync is requested, but Argo CD has not started it",
                )
            } else if phase == Some("Terminating") {
                (
                    DeliveryProblem::InProgress,
                    "Argo CD is stopping the running sync",
                )
            } else if stopped {
                (
                    DeliveryProblem::Held,
                    "Argo CD reports that a sync window stops the running sync",
                )
            } else {
                (DeliveryProblem::InProgress, "A sync is running")
            };
            (problem, reason.into())
        }
        DeliveryState::Unverified
            if sync == Some("OutOfSync")
                && !report.deleting()
                && !older =>
        {
            (
                DeliveryProblem::Unverified,
                "OutOfSync with automated sync on. The list does not show whether a sync window holds it. Open it for the delivery trace.".into(),
            )
        }
        DeliveryState::Unverified => (
            DeliveryProblem::Unverified,
            conclusion.gaps.pop().map_or_else(
                || "Argo CD does not report what is pending.".into(),
                |gap| gap.message.into(),
            ),
        ),
        DeliveryState::Delivered => synced(health),
    }
}

/// The report shows the available revision synced. What its workloads do is a separate fact.
fn synced(health: Option<&str>) -> (DeliveryProblem, Cow<'static, str>) {
    let (problem, reason) = match health {
        Some("Healthy") => (
            DeliveryProblem::NoneReported,
            "Argo CD last reported the available revision synced. Live Pods were not read.",
        ),
        Some("Degraded") => (
            DeliveryProblem::Failed,
            "The available revision is synced, but Argo CD reports its workloads Degraded",
        ),
        Some("Progressing") => (
            DeliveryProblem::InProgress,
            "The available revision is synced and its workloads are still rolling out",
        ),
        Some("Suspended") => (
            DeliveryProblem::Held,
            "The available revision is synced, but Argo CD reports a suspended workload",
        ),
        Some("Missing") => (
            DeliveryProblem::Unverified,
            "Argo CD reports Synced, but also that objects are missing",
        ),
        _ => (
            DeliveryProblem::Unverified,
            "Argo CD reports Synced, but not the health of the workloads",
        ),
    };
    (problem, reason.into())
}
