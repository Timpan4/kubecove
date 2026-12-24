//! Failure modes: a failed or unsettled read reported as a result, reads that stop before the
//! operation settled, a later Argo CD operation credited to the submitted one, and a lost answer
//! shown as accepted before a report found the request, or repeated while it can still arrive.
use super::model::{Observation, operation_token};
use kubecove_lib::models::{
    AppError, AppErrorKind, RecoveryAction, RecoveryReport, RecoveryStageKind, RecoveryStageState,
};
use serde_json::json;

fn report(verdict: &str, acknowledged: &str) -> RecoveryReport {
    let controller = json!({
        "cluster": "prod", "apiVersion": "argoproj.io/v1alpha1", "kind": "Application",
        "namespace": "argocd", "name": "shop", "uid": "application-uid",
    });
    serde_json::from_value(json!({
        "readAt": "2026-12-23T10:02:00Z",
        "controller": controller,
        "verdict": verdict,
        "summary": format!("Report says {verdict}."),
        "stages": [{
            "kind": "accepted", "state": acknowledged, "message": "Fixture stage.",
            "evidence": [{
                "basis": "controllerReport", "object": controller, "field": "status.operationState",
            }],
        }, {
            "kind": "acknowledged", "state": acknowledged, "message": "Fixture stage.",
            "evidence": [{
                "basis": "controllerReport", "object": controller,
                "field": "status.operationState.startedAt", "recordedAt": "2026-12-23T10:00:05Z",
            }],
        }],
        "workloads": [],
        "gaps": [],
    }))
    .unwrap()
}

/// A `NotRecovered` report whose `kind` stage failed.
fn failed(kind: RecoveryStageKind) -> RecoveryReport {
    let mut report = report("notRecovered", "confirmed");
    let mut stage = report.stages[1].clone();
    stage.kind = kind;
    stage.state = RecoveryStageState::Failed;
    report.stages.push(stage);
    report
}

fn offline() -> AppError {
    AppError::new("Fixture API server offline", AppErrorKind::Network)
}

#[test]
fn a_failed_read_keeps_the_last_report_and_keeps_reading() {
    let mut observation = Observation::started();
    observation.apply(Ok(report("inProgress", "confirmed")), false);
    observation.apply(Err(offline()), false);
    assert!(observation.watching());
    assert_eq!(observation.summary(), "Report says inProgress.");
    assert_eq!(observation.read_error(), Some("Fixture API server offline"));
    // An unknown verdict is no result either.
    observation.apply(Ok(report("unknown", "unknown")), false);
    assert!(observation.watching());
    assert_eq!(observation.read_error(), None);
}

#[test]
fn every_settled_verdict_stops_the_reads() {
    for (verdict, badge, checkable) in [
        ("recovered", "Recovered", false),
        ("completed", "Completed", false),
        ("superseded", "Superseded", false),
        ("finished", "Still failing", true),
        ("revision", "Still failing", true),
    ] {
        let report = match verdict {
            "finished" => failed(RecoveryStageKind::Finished),
            "revision" => failed(RecoveryStageKind::Revision),
            _ => report(verdict, "confirmed"),
        };
        let mut observation = Observation::started();
        observation.apply(Ok(report), false);
        assert!(!observation.watching(), "{verdict} still reads");
        assert!(!observation.still_failing(), "{verdict}");
        assert_eq!(observation.badge().1, badge);
        assert_eq!(observation.checkable(), checkable, "{verdict}");
    }
}

#[test]
fn a_failed_flux_object_is_read_until_it_recovers() {
    let mut late = failed(RecoveryStageKind::Finished);
    late.controller.kind = "Kustomization".into();
    let mut observation = Observation::started();
    observation.apply(Ok(late), false);
    assert!(observation.watching() && observation.still_failing());
}

#[test]
fn a_lost_answer_is_read_until_a_later_operation_settles_it() {
    let mut observation = Observation::unconfirmed("The answer was lost.".into());
    observation.apply(Ok(report("superseded", "unknown")), false);
    assert!(observation.reading());
    observation.apply(Ok(report("superseded", "unknown")), true);
    assert!(!observation.reading());
}

// A crashing Pod starts again within minutes, also after the fix arrived.
#[test]
fn a_failed_workload_shows_the_failure_and_is_read_until_it_recovers() {
    let mut observation = Observation::started();
    observation.apply(Ok(failed(RecoveryStageKind::Workload)), false);
    assert!(observation.watching());
    assert!(observation.still_failing());
    assert_eq!(observation.badge().1, "Still failing");
    assert!(observation.checkable());
    observation.apply(Ok(report("recovered", "confirmed")), false);
    assert!(!observation.watching());
    assert_eq!(observation.badge().1, "Recovered");
}

#[test]
fn a_failed_operation_that_recovers_late_is_seen_by_a_manual_check() {
    let mut observation = Observation::started();
    observation.apply(Ok(failed(RecoveryStageKind::Finished)), false);
    observation.recheck();
    assert_eq!(observation.badge().1, "Still failing");
    observation.apply(Ok(report("recovered", "confirmed")), false);
    assert_eq!(observation.badge().1, "Recovered");
}

#[test]
fn only_a_started_argo_sync_names_its_operation() {
    let started = report("inProgress", "confirmed");
    assert_eq!(
        operation_token(RecoveryAction::ArgoRetry, &started).as_deref(),
        Some("2026-12-23T10:00:05Z")
    );
    assert_eq!(
        operation_token(RecoveryAction::ArgoRetry, &report("inProgress", "waiting")),
        None
    );
    // A Flux request must keep the token it wrote.
    assert_eq!(
        operation_token(RecoveryAction::FluxReconcile, &started),
        None
    );
}

#[test]
fn a_lost_answer_blocks_until_a_late_read_does_not_find_it() {
    let mut observation = Observation::unconfirmed("The answer was lost.".into());
    observation.apply(Ok(report("inProgress", "waiting")), false);
    assert!(observation.blocks(), "the request can still arrive");
    observation.apply(Err(offline()), true);
    assert!(observation.blocks(), "a failed read tells nothing");
    assert_eq!(observation.read_error(), Some("Fixture API server offline"));
    let mut unread = report("unknown", "unknown");
    unread.stages[0].evidence.clear();
    observation.apply(Ok(unread), true);
    assert!(observation.blocks(), "the Application could not be read");
    let mut running = report("unknown", "unknown");
    running.stages[1].kind = RecoveryStageKind::Finished;
    running.stages[1].state = RecoveryStageState::Waiting;
    observation.apply(Ok(running), true);
    assert!(
        observation.blocks(),
        "an operation that can be this one runs"
    );
    // Another operation with the same settings ran, and nobody can tell whose it is.
    observation.apply(Ok(report("recovered", "unknown")), true);
    assert!(!observation.blocks());
    assert_eq!(observation.badge().1, "Unconfirmed");
    assert_eq!(observation.lost_answer(), Some("The answer was lost."));
}

#[test]
fn a_report_that_finds_the_request_lifts_the_block_at_once() {
    let mut observation = Observation::unconfirmed("The answer was lost.".into());
    observation.apply(Ok(report("completed", "confirmed")), false);
    assert!(!observation.blocks());
    assert_eq!(observation.badge().1, "Completed");
    assert_eq!(observation.lost_answer(), None);
}

#[test]
fn a_changed_workload_does_not_find_a_lost_resource_action() {
    let action = |workload: &str| {
        let mut report = report("recovered", "notApplicable");
        report.stages.push(
            serde_json::from_value(json!({
                "kind": "workload", "state": workload, "message": "Fixture stage.", "evidence": [],
            }))
            .unwrap(),
        );
        report
    };
    let mut observation = Observation::unconfirmed("The answer was lost.".into());
    observation.apply(Ok(action("waiting")), true);
    assert_eq!(observation.badge().1, "Unconfirmed");
    // Someone else can have changed it.
    observation.apply(Ok(action("confirmed")), true);
    assert_eq!(observation.badge().1, "Unconfirmed");
}
