use super::*;
use serde_json::json;

// Failure modes covered here: absent status, source artifact mistaken for applied
// revision, applied revision mistaken for artifact, differing applied/attempted/artifact
// revisions after a failed reconcile, first failed reconcile with no applied revision,
// null/non-string/blank values, Ready reason leaking from other conditions, and wire names.

fn summary_with_status(kind: &str, status: Option<Value>) -> FluxResourceSummary {
    let catalog = flux_kinds()
        .into_iter()
        .find(|candidate| candidate.kind == kind)
        .expect("catalog kind");
    let mut body = json!({
        "apiVersion": catalog.api_version,
        "kind": catalog.kind,
        "metadata": { "name": "apps", "namespace": "flux-system" },
    });
    if let Some(status) = status {
        body["status"] = status;
    }
    let object: DynamicObject = serde_json::from_value(body).expect("dynamic object");
    flux_summary("test-cluster", &Arc::new(catalog), &object)
}

#[test]
fn absent_status_reports_no_revision_facts() {
    let summary = summary_with_status("Kustomization", None);

    assert_eq!(summary.last_applied_revision, None);
    assert_eq!(summary.last_attempted_revision, None);
    assert_eq!(summary.artifact_revision, None);
    assert_eq!(summary.ready_reason, None);
}

#[test]
fn source_artifact_revision_is_not_reported_as_applied() {
    let summary = summary_with_status(
        "GitRepository",
        Some(json!({ "artifact": { "revision": "main@sha1:aaa" } })),
    );

    assert_eq!(summary.artifact_revision.as_deref(), Some("main@sha1:aaa"));
    assert_eq!(summary.last_applied_revision, None);
    assert_eq!(summary.last_attempted_revision, None);
}

#[test]
fn applied_revision_is_not_reported_as_artifact() {
    let summary = summary_with_status(
        "Kustomization",
        Some(json!({ "lastAppliedRevision": "main@sha1:aaa" })),
    );

    assert_eq!(
        summary.last_applied_revision.as_deref(),
        Some("main@sha1:aaa")
    );
    assert_eq!(summary.artifact_revision, None);
}

#[test]
fn failed_reconcile_maps_differing_revisions_to_their_own_fields() {
    let summary = summary_with_status(
        "Kustomization",
        Some(json!({
            "lastAppliedRevision": "main@sha1:old",
            "lastAttemptedRevision": "main@sha1:new",
            "artifact": { "revision": "main@sha1:newest" },
            "conditions": [{
                "type": "Ready",
                "status": "False",
                "reason": "BuildFailed",
                "message": "kustomize build failed"
            }]
        })),
    );

    assert_eq!(
        summary.last_applied_revision.as_deref(),
        Some("main@sha1:old")
    );
    assert_eq!(
        summary.last_attempted_revision.as_deref(),
        Some("main@sha1:new")
    );
    assert_eq!(
        summary.artifact_revision.as_deref(),
        Some("main@sha1:newest")
    );
    assert_eq!(summary.ready_status.as_deref(), Some("False"));
    assert_eq!(summary.ready_reason.as_deref(), Some("BuildFailed"));
}

#[test]
fn first_failed_reconcile_has_attempted_revision_without_applied() {
    let summary = summary_with_status(
        "HelmRelease",
        Some(json!({
            "lastAttemptedRevision": "1.4.2",
            "conditions": [{"type": "Ready", "status": "False", "reason": "InstallFailed"}]
        })),
    );

    assert_eq!(summary.last_applied_revision, None);
    assert_eq!(summary.last_attempted_revision.as_deref(), Some("1.4.2"));
}

#[test]
fn null_numeric_and_blank_revisions_are_absent() {
    let summary = summary_with_status(
        "Kustomization",
        Some(json!({
            "lastAppliedRevision": null,
            "lastAttemptedRevision": 42,
            "artifact": { "revision": "  " },
            "conditions": [{ "type": "Ready", "status": "False", "reason": "" }]
        })),
    );

    assert_eq!(summary.last_applied_revision, None);
    assert_eq!(summary.last_attempted_revision, None);
    assert_eq!(summary.artifact_revision, None);
    assert_eq!(summary.ready_reason, None);
}

#[test]
fn ready_reason_comes_only_from_the_ready_condition() {
    let reconciling = summary_with_status(
        "Kustomization",
        Some(json!({
            "conditions": [{ "type": "Reconciling", "status": "True", "reason": "Progressing" }]
        })),
    );
    assert_eq!(reconciling.ready_reason, None);
    assert_eq!(reconciling.ready_status, None);

    let ready_without_reason = summary_with_status(
        "Kustomization",
        Some(json!({ "conditions": [{ "type": "Ready", "status": "True" }] })),
    );
    assert_eq!(ready_without_reason.ready_reason, None);
}

#[test]
fn serializes_revision_facts_with_camel_case_keys_and_omits_absent_ones() {
    let present = summary_with_status(
        "Kustomization",
        Some(json!({
            "lastAppliedRevision": "main@sha1:old",
            "lastAttemptedRevision": "main@sha1:new",
            "conditions": [{ "type": "Ready", "status": "False", "reason": "BuildFailed" }]
        })),
    );
    let value = serde_json::to_value(&present).expect("serialize");
    assert_eq!(value["lastAppliedRevision"], "main@sha1:old");
    assert_eq!(value["lastAttemptedRevision"], "main@sha1:new");
    assert_eq!(value["readyReason"], "BuildFailed");
    assert!(value.get("artifactRevision").is_none());

    let absent = summary_with_status("Kustomization", None);
    let value = serde_json::to_value(&absent).expect("serialize");
    for key in [
        "artifactRevision",
        "lastAppliedRevision",
        "lastAttemptedRevision",
        "readyReason",
    ] {
        assert!(value.get(key).is_none(), "{key} should be omitted");
    }
}

#[test]
fn ready_reason_without_status_does_not_establish_readiness() {
    let source = summary_with_status(
        "GitRepository",
        Some(json!({
            "conditions": [{ "type": "Ready", "reason": "SourceArtifactReady" }]
        })),
    );
    assert_eq!(source.ready_status, None);
    assert_eq!(source.ready_reason.as_deref(), Some("SourceArtifactReady"));
}

// Failure mode: the last Ready report of a suspended object shown as its health now.
#[test]
fn a_suspended_object_keeps_its_last_report_without_being_healthy_or_degraded() {
    let summary = |kind: &str, suspend: bool, ready: &str| {
        let catalog = flux_kinds()
            .into_iter()
            .find(|candidate| candidate.kind == kind)
            .expect("catalog kind");
        let object: DynamicObject = serde_json::from_value(json!({
            "metadata": { "name": "apps", "namespace": "flux-system" },
            "spec": { "suspend": suspend },
            "status": { "conditions": [{ "type": "Ready", "status": ready }] },
        }))
        .expect("dynamic object");
        flux_summary("test-cluster", &Arc::new(catalog), &object)
    };
    for kind in ["Kustomization", "HelmRelease"] {
        for ready in ["True", "False"] {
            let held = summary(kind, true, ready);
            let health = &held.health_assessment;
            assert_eq!(health.state, HealthAssessmentState::Unknown, "{kind}");
            assert_eq!(
                health.reasons,
                [
                    "Suspended, so Flux is not reconciling it and its conditions are the last it reported"
                ]
            );
            let report = &health.evidence[0];
            assert_eq!((&report.raw, report.current), (&json!(ready), false));
            assert_eq!(held.ready_status.as_deref(), Some(ready));
            // The rows of a list share it.
            assert!(health.shares(&summary(kind, true, ready).health_assessment));
        }
        let state = |ready| summary(kind, false, ready).health_assessment.state;
        assert_eq!(state("True"), HealthAssessmentState::Healthy);
        assert_eq!(state("False"), HealthAssessmentState::Degraded);
    }
}
