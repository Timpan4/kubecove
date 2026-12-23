//! The cases of `details-composition.test.ts`.
use super::*;
use serde_json::{Value, json};

fn evidence() -> Evidence<'static> {
    Evidence {
        uid: None,
        storage: None,
        image_pull: Vec::new(),
        diagnosis: None,
        rollout: None,
        request_path: None,
        gateway_problem: false,
        automation: None,
        delivery: None,
        profile: None,
        controls: ControlFocus::default(),
    }
}

fn storage(severity: &str, next: Option<&str>, phase: &str) -> StorageDiagnosis {
    let object = |kind: &str| json!({ "apiVersion": "v1", "kind": kind, "namespace": "shop", "name": "data", "uid": null });
    serde_json::from_value(json!({
        "cluster": "a", "subject": object("Pod"), "readAt": "", "omittedClaims": 0,
        "claims": [{
            "claim": { "object": object("PersistentVolumeClaim"), "state": "read" }, "phase": phase,
            "binding": "unbound", "configured": [], "observed": [], "unknown": [], "consumers": [],
            "consumersState": "read", "events": [],
            "findings": [{ "severity": severity, "title": "", "detail": "", "next": next.map(object) }]
        }]
    }))
    .unwrap()
}

#[test]
fn only_what_explains_a_current_problem_leads() {
    let leads = |severity, next, phase| {
        let storage = storage(severity, next, phase);
        let evidence = Evidence {
            storage: Some(&storage),
            ..evidence()
        };
        evidence.order().0
    };
    assert_eq!(evidence().order().0, []);
    assert_eq!(leads("error", None, "Pending"), [Storage]);
    // The claim waits for the Pod, so the Pod's own problem has to lead.
    assert_eq!(leads("warning", Some("Pod"), "Pending"), []);
    // A bound claim's warning does not stop anything that runs.
    assert_eq!(leads("warning", None, "Bound"), []);

    for (list, expected) in [
        ("containerStatuses", vec![ImagePull]),
        // Someone's debug container does not stop the Pod.
        ("ephemeralContainerStatuses", vec![]),
    ] {
        let status = json!({ list: [{ "name": "app", "state": { "waiting": { "reason": "ImagePullBackOff" } } }] });
        let evidence = Evidence {
            image_pull: image_pull::pull_evidence(Some(&status), "Pod"),
            ..evidence()
        };
        assert_eq!(evidence.order().0, expected, "{list}");
    }
}

fn rollout(reason: &str) -> RolloutDiagnosis {
    let pod = json!({ "cluster": "a", "apiVersion": "v1", "kind": "Pod", "namespace": "shop", "name": "web", "uid": "p1" });
    serde_json::from_value(json!({
        "cluster": "a", "namespace": "shop", "state": "stuck", "summary": "",
        "health": { "state": "degraded", "completeness": "complete", "winningSources": [], "reasons": [], "evidence": [] },
        "conditions": [], "events": [], "gaps": [], "next": [],
        "failures": [{
            "kind": "crashLoop", "reason": reason, "container": "app", "initContainer": false,
            "evidence": { "source": "containerStatus", "object": pod, "path": "" }, "affected": 1, "pods": [pod]
        }]
    }))
    .unwrap()
}

#[test]
fn delivery_points_to_rollout_only_for_the_same_reason_container_and_pod() {
    let states = |reason: &str, change: Value| {
        let object = json!({ "cluster": "a", "kind": "Pod", "name": "web", "uid": change["uid"].as_str().unwrap_or("p1") });
        let field = change["field"]
            .as_str()
            .unwrap_or("status.containerStatuses[app].state");
        let blocker: DeliveryBlocker = serde_json::from_value(json!({
            "kind": change["kind"].as_str().unwrap_or("rollout"), "intentional": false,
            "message": "container app in Pod web reports CrashLoopBackOff", "inspect": object,
            "evidence": [{ "basis": "liveObservation", "object": object, "field": field }]
        }))
        .unwrap();
        let rollout = rollout(reason);
        let evidence = Evidence {
            rollout: Some(&rollout),
            ..evidence()
        };
        evidence.rollout_states(&blocker)
    };
    assert!(states("CrashLoopBackOff", json!({})));
    // Rollout reports another reason, so both have to stay visible.
    assert!(!states("ImagePullBackOff", json!({})));
    assert!(!states("CrashLoopBackOff", json!({ "uid": "recreated" })));
    let init = json!({ "field": "status.initContainerStatuses[app].state" });
    assert!(!states("CrashLoopBackOff", init));
    assert!(!states("CrashLoopBackOff", json!({ "kind": "source" })));
}

#[test]
fn a_profile_leads_when_it_reads_something_as_wrong() {
    let leads = |change: Value| {
        let mut profile = json!({ "title": "", "readAt": "", "conditions": [], "facts": [], "links": [], "notes": [] });
        profile
            .as_object_mut()
            .unwrap()
            .extend(change.as_object().unwrap().clone());
        let profile: ResourceProfile = serde_json::from_value(profile).unwrap();
        let evidence = Evidence {
            profile: Some(&profile),
            ..evidence()
        };
        let signal = IncidentSignal {
            label: "Condition".into(),
            value: "Ready=False · Failed".into(),
            tone: crate::incident::SignalTone::Error,
            source: "condition",
        };
        (evidence.order().0, evidence.states_signal(&signal))
    };
    let condition = |tone: &str| json!({ "conditions": [{ "type": "Ready", "status": "False", "reason": "Failed", "tone": tone }] });
    assert_eq!(leads(condition("attention")), (vec![Profile], true));
    // The section shows an earlier generation's value as neutral.
    let mut stale = condition("attention");
    stale["conditions"][0]["stale"] = true.into();
    assert_eq!(leads(stale.clone()), (vec![], false));
    // Another link still leads, and does not state the condition.
    stale["links"] = json!([{ "label": "Secret", "state": "missing" }]);
    assert_eq!(leads(stale), (vec![Profile], false));
    // An idle scaler reports Active=False, and that is how it should be.
    assert_eq!(leads(condition("neutral")), (vec![], false));
    for (state, expected) in [
        ("missing", vec![Profile]),
        ("replaced", vec![Profile]),
        ("unowned", vec![Profile]),
        ("found", vec![]),
        // Refused reads are gaps, not problems.
        ("denied", vec![]),
        ("unavailable", vec![]),
    ] {
        let link = json!({ "links": [{ "label": "Scale target", "state": state }] });
        assert_eq!(leads(link).0, expected, "{state}");
    }
}

#[test]
fn the_summary_leaves_a_container_to_rollout_only_when_both_say_the_same() {
    let mut rollout = rollout("CrashLoopBackOff");
    rollout.failures[0].message = Some("back-off 5m0s".into());
    let states_for = |uid, label: &str, value: &str| {
        let evidence = Evidence {
            uid,
            rollout: Some(&rollout),
            ..evidence()
        };
        evidence.states_signal(&IncidentSignal {
            label: label.into(),
            value: value.into(),
            tone: crate::incident::SignalTone::Error,
            source: "container",
        })
    };
    let states = |label: &str, value: &str| states_for(Some("p1"), label, value);
    let same = ("app waiting", "CrashLoopBackOff · back-off 5m0s");
    assert!(states(same.0, same.1));
    // The rollout does not list a Pod of an older revision, whatever its container reports.
    assert!(!states_for(Some("older"), same.0, same.1));
    assert!(!states_for(None, same.0, same.1));
    assert!(!states(
        "app waiting",
        "ImagePullBackOff · Back-off pulling image"
    ));
    assert!(!states(
        "sidecar waiting",
        "CrashLoopBackOff · back-off 5m0s"
    ));
}

// Failure mode: a Pod's own readiness gate disappears because its Deployment reports the same words.
#[test]
fn a_deployment_condition_explains_only_the_deployments_signal() {
    let mut rollout = serde_json::to_value(rollout("CrashLoopBackOff")).unwrap();
    let deployment = json!({ "cluster": "a", "apiVersion": "apps/v1", "kind": "Deployment", "namespace": "shop", "name": "web", "uid": "dep" });
    rollout["deployment"] = deployment.clone();
    rollout["conditions"] = json!([{ "conditionType": "Available", "status": "False", "reason": "MinimumReplicasUnavailable",
        "evidence": { "source": "condition", "object": deployment, "path": "condition Available" } }]);
    let rollout = serde_json::from_value(rollout).unwrap();
    let states = |uid| {
        let evidence = Evidence {
            uid,
            rollout: Some(&rollout),
            ..evidence()
        };
        evidence.states_signal(&IncidentSignal {
            label: "Condition".into(),
            value: "Available=False · MinimumReplicasUnavailable".into(),
            tone: crate::incident::SignalTone::Error,
            source: "condition",
        })
    };
    assert!(states(Some("dep")));
    assert!(!states(Some("p1")));
    assert!(!states(None));
}

// Failure mode: the summary says the sections above explain every signal when none does.
#[test]
fn a_debug_containers_failed_pull_stays_in_the_summary() {
    let states = |list: &str| {
        let status = json!({ list: [{ "name": "app", "state": { "waiting": { "reason": "ImagePullBackOff" } } }] });
        let evidence = Evidence {
            image_pull: image_pull::pull_evidence(Some(&status), "Pod"),
            ..evidence()
        };
        [("app waiting", "container"), ("Status", "status")].map(|(label, source)| {
            evidence.states_signal(&IncidentSignal {
                label: label.into(),
                value: "ImagePullBackOff".into(),
                tone: crate::incident::SignalTone::Error,
                source,
            })
        })
    };
    assert_eq!(states("ephemeralContainerStatuses"), [false, false]);
    assert_eq!(states("containerStatuses"), [true, true]);
}

// Failure mode: the details and the diagnosis are separate reads, and the newer one's reason is
// hidden because the older one names the same condition type.
#[test]
fn a_condition_is_left_to_a_section_only_while_both_report_the_same_state() {
    let states = |status: &str, reason: &str| {
        let diagnosis: WorkloadDiagnosis = serde_json::from_value(json!({
            "cluster": "a", "readAt": "", "object": { "cluster": "a", "kind": "Pod", "name": "web" },
            "owners": [], "gaps": [],
            "scheduling": {
                "condition": { "conditionType": "PodScheduled", "status": status, "reason": reason },
                "events": [], "requests": [], "constraints": [], "claims": []
            }
        }))
        .unwrap();
        let evidence = Evidence {
            diagnosis: Some(&diagnosis),
            ..evidence()
        };
        evidence.states_signal(&IncidentSignal {
            label: "Condition".into(),
            value: "PodScheduled=False · SchedulingGated · since 2026-06-29 09:12:00.000".into(),
            tone: crate::incident::SignalTone::Error,
            source: "condition",
        })
    };
    assert!(states("False", "SchedulingGated"));
    assert!(!states("False", "Unschedulable"));
    assert!(!states("False", "Scheduling"));
    assert!(!states("Unknown", "SchedulingGated"));
}
