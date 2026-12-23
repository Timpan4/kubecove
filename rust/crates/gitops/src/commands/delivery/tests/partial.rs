//! Pods that ended or were only partly read, and a controller that is no longer the one opened.
use super::*;

#[tokio::test]
async fn a_truncated_pod_list_is_a_sample_of_what_runs() {
    let mut cluster = cluster();
    cluster.get_mut(PODS).expect("pods")["metadata"]["continue"] = json!("more");
    let summary = trace_pod(cluster, None).await.summary;
    let sample = "The Pods read of Deployment api run shop/api:a.";
    assert!(summary.starts_with(sample), "{summary}");
}

#[tokio::test]
async fn a_pod_in_a_terminal_phase_is_not_progressing() {
    for (phase, rollout) in [
        ("Failed", DeliveryRollout::Failed),
        ("Succeeded", DeliveryRollout::Complete),
    ] {
        let mut cluster = cluster();
        let pod = cluster.get_mut(POD).expect("pod");
        pod["metadata"]["ownerReferences"] = json!([]);
        pod["status"] = json!({
            "phase": phase,
            "conditions": [{ "type": "Ready", "status": "False" }],
            "containerStatuses": [
                { "name": "app", "ready": false, "state": { "terminated": { "reason": "Error" } } },
            ],
        });
        let mut trace = trace_pod(cluster, None).await;
        assert_eq!(trace.workloads[0].rollout, rollout, "{phase}");
        trace.controllers = vec![controller(DeliveryState::Delivered, B, B)];
        verdict::conclude(&mut trace);
        let fields: Vec<_> = trace.controllers[0]
            .blockers
            .iter()
            .map(|blocker| blocker.evidence[0].field.as_str())
            .collect();
        let expected: &[&str] = if phase == "Failed" {
            &["status.phase"]
        } else {
            &[]
        };
        assert_eq!(fields, expected);
    }
}

const SHOP: &str = "/apis/argoproj.io/v1alpha1/namespaces/argocd/applications/shop";
const APPLICATION: discovery_fixture::FixtureKind = discovery_fixture::FixtureKind {
    group: "argoproj.io",
    version: "v1alpha1",
    kind: "Application",
    plural: "applications",
    namespaced: true,
};

fn shop(uid: &str) -> DeliveryTraceTarget {
    DeliveryTraceTarget {
        role: DeliveryTargetRole::Controller,
        api_version: Some("argoproj.io/v1alpha1".into()),
        kind: "Application".into(),
        namespace: Some("argocd".into()),
        name: "shop".into(),
        uid: Some(uid.into()),
    }
}

/// An Application on this cluster that lists one Deployment by `name`.
fn listing(name: &str) -> Value {
    json!({
        "apiVersion": "argoproj.io/v1alpha1", "kind": "Application",
        "metadata": { "name": "shop", "namespace": "argocd", "uid": "app-uid" },
        "spec": {
            "source": { "repoURL": "https://git.example/shop.git" },
            "destination": { "server": "https://kubernetes.default.svc", "namespace": "prod" },
        },
        "status": { "resources": [
            { "group": "apps", "version": "v1", "kind": "Deployment", "namespace": "prod", "name": name },
        ] },
    })
}

#[tokio::test]
async fn a_reported_name_that_changes_the_request_is_not_read() {
    for (name, read) in [("api", 1), ("api?x=1", 0), ("../pods/api-1", 0)] {
        let mut answers = cluster();
        answers.insert(SHOP.into(), listing(name));
        let client = discovery_fixture::client_with_lists(&[APPLICATION], answers);
        let trace = trace(&client, "prod", &shop("app-uid"))
            .await
            .expect("trace");
        assert_eq!(trace.workloads.len(), read, "{name}");
        let invalid = trace
            .gaps
            .iter()
            .any(|gap| gap.message == "A reported Deployment has a name that is not valid.");
        assert_eq!(invalid, read == 0, "{name}");
    }
}

#[tokio::test]
async fn two_markers_of_one_application_are_one_claim() {
    let mut answers = cluster();
    let metadata = &mut answers.get_mut(DEPLOYMENT).expect("deployment")["metadata"];
    metadata["annotations"] =
        json!({ "argocd.argoproj.io/tracking-id": "argocd_shop:apps/Deployment:prod/api" });
    metadata["labels"] = json!({ "argocd.argoproj.io/application": "shop" });
    answers.insert(
        "/apis/argoproj.io/v1alpha1/applications".into(),
        json!({
            "apiVersion": "argoproj.io/v1alpha1", "kind": "ApplicationList",
            "metadata": {}, "items": [listing("api")],
        }),
    );
    answers.insert(SHOP.into(), listing("api"));
    let client = discovery_fixture::client_with_lists(&[APPLICATION], answers);
    let target = DeliveryTraceTarget {
        role: DeliveryTargetRole::Workload,
        api_version: None,
        kind: "Deployment".into(),
        namespace: Some("prod".into()),
        name: "api".into(),
        uid: None,
    };
    let trace = trace(&client, "prod", &target).await.expect("trace");
    let names: Vec<_> = trace.claims.iter().map(|claim| &claim.name).collect();
    assert_eq!(names, ["argocd_shop"]);
    assert_eq!(trace.controllers.len(), 1);
    assert!(!trace.claims_conflict);
}

#[tokio::test]
async fn a_replaced_controller_keeps_the_identity_that_was_opened() {
    let app = json!({
        "apiVersion": "argoproj.io/v1alpha1", "kind": "Application",
        "metadata": { "name": "shop", "namespace": "argocd", "uid": "new-uid" },
    });
    let client = discovery_fixture::client_with_lists(&[APPLICATION], [(SHOP.into(), app)].into());
    let trace = trace(&client, "prod", &shop("old-uid"))
        .await
        .expect("trace");
    assert_eq!(trace.identity, DeliveryIdentity::Replaced);
    assert_eq!(trace.target.uid.as_deref(), Some("old-uid"));
    let found = trace.gaps[0].object.as_ref().expect("object");
    assert_eq!(found.uid.as_deref(), Some("new-uid"));
}

#[tokio::test]
async fn a_daemon_set_is_complete_only_when_every_pod_is_updated_and_available() {
    for (updated, available, expected) in [
        (2, 2, DeliveryRollout::Complete),
        (1, 2, DeliveryRollout::Progressing),
        (2, 1, DeliveryRollout::Progressing),
    ] {
        let set = json!({ "status": {
            "desiredNumberScheduled": 2,
            "updatedNumberScheduled": updated,
            "numberAvailable": available,
        }});
        let trace = trace_pod(standalone("DaemonSet", &set, None), None).await;
        assert_eq!(
            trace.workloads[0].rollout, expected,
            "{updated} {available}"
        );
    }
}

// Failure mode: a controller opened itself is delivered on the word of the workloads that were read.
#[tokio::test]
async fn a_controller_is_not_delivered_while_a_workload_is_unread_or_elsewhere() {
    let mut trace = trace_pod(cluster(), None).await;
    trace.target.kind = "Kustomization".into();
    let here = DeliveryDestinationState::SameCluster;
    for (managed, destination, expected) in [
        (&["api"][..], here, DeliveryState::Delivered),
        (&["api", "worker"], here, DeliveryState::Unverified),
        (
            &["api"],
            DeliveryDestinationState::Unverified,
            DeliveryState::Unverified,
        ),
    ] {
        let mut read = controller(DeliveryState::Delivered, B, B);
        read.managed_workloads = managed
            .iter()
            .map(|name| reference("Deployment", name))
            .collect();
        read.destination.state = destination;
        trace.controllers = vec![read];
        trace.state = DeliveryState::Unverified;
        verdict::conclude(&mut trace);
        assert_eq!(trace.state, expected, "{managed:?}");
    }
}
