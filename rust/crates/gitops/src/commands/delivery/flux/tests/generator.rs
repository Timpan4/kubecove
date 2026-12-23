//! `ExternalArtifact` sources, which source-watcher composes from other sources.
use super::*;

const COMPOSED: &str = "latest@sha256:cccc";

/// `apps` on an `ExternalArtifact` that `ready` generates from the repository.
fn composed(annotations: Value, ready: Value, spec: Value) -> Cluster {
    let mut cluster = Cluster::apps(
        json!({ "sourceRef": { "kind": "ExternalArtifact", "name": "bundle" } }),
        status(COMPOSED, "True", "ReconciliationSucceeded", ""),
    )
    .with(
        "ExternalArtifact",
        "flux-system/bundle",
        spec,
        json!({ "artifact": { "revision": COMPOSED } }),
    )
    .with(
        "ArtifactGenerator",
        "flux-system/composer",
        json!({ "sources": [{ "alias": "repo", "kind": "GitRepository", "name": "repo" }] }),
        json!({ "conditions": [ready] }),
    );
    let path = Cluster::path("ArtifactGenerator", "flux-system/composer");
    cluster.0.get_mut(&path).expect("generator")["metadata"]["annotations"] = annotations;
    cluster
}

fn generated() -> Value {
    json!({ "sourceRef": {
        "apiVersion": "source.extensions.fluxcd.io/v1beta1",
        "kind": "ArtifactGenerator", "name": "composer", "namespace": "flux-system",
    } })
}

#[tokio::test]
async fn a_generated_artifact_leads_back_to_its_inputs() {
    let ready = condition("Ready", "True", "Succeeded", "");
    let controller = composed(json!({}), ready, generated()).trace().await;
    assert_eq!(controller.state, DeliveryState::Delivered);
    let chain: Vec<_> = controller
        .sources
        .iter()
        .filter_map(|source| source.object.as_ref())
        .map(|object| (object.kind.as_str(), object.uid.as_deref()))
        .collect();
    assert_eq!(
        chain,
        [
            ("ExternalArtifact", Some("uid-bundle")),
            ("ArtifactGenerator", Some("uid-composer")),
            ("GitRepository", Some("uid-repo")),
        ]
    );
    let configured = revision(&controller, DeliveryRevisionRole::Configured).expect("ref");
    assert_eq!(
        (configured.value.as_str(), configured.source_index),
        ("main", Some(2))
    );
}

#[tokio::test]
async fn a_generator_that_fails_or_is_disabled_is_named() {
    let failed = condition("Ready", "False", "SourceFetchFailed", "no artifact");
    let failing = composed(json!({}), failed, generated()).trace().await;
    assert_eq!(failing.state, DeliveryState::Unverified);
    assert_eq!(failing.blockers[0].inspect.name, "composer");

    let ready = condition("Ready", "True", "Succeeded", "");
    let disabled = json!({ "source.extensions.fluxcd.io/reconcile": "Disabled" });
    let held = composed(disabled, ready, generated()).trace().await;
    assert_eq!(held.blockers[0].kind, DeliveryBlockerKind::Suspended);
    assert_eq!(
        held.blockers[0].evidence[0].field,
        "metadata.annotations[\"source.extensions.fluxcd.io/reconcile\"]"
    );
}

#[tokio::test]
async fn an_unknown_producer_is_a_gap() {
    let ready = condition("Ready", "True", "Succeeded", "");
    let spec = json!({ "sourceRef": {
        "apiVersion": "example.com/v1", "kind": "GitRepository", "name": "repo",
    } });
    let controller = composed(json!({}), ready, spec).trace().await;
    assert_eq!(controller.state, DeliveryState::Unverified);
    assert_eq!(controller.sources.len(), 1);
    assert_eq!(controller.gaps[0].reason, DeliveryGapReason::NotReported);
}

#[tokio::test]
async fn a_generator_that_still_reconciles_is_not_delivered() {
    let mut earlier = condition("Ready", "True", "Succeeded", "");
    earlier["observedGeneration"] = json!(1);
    for ready in [
        condition("Ready", "Unknown", "Progressing", "reconciling"),
        // It has not looked at the current spec yet.
        earlier,
    ] {
        let controller = composed(json!({}), ready, generated()).trace().await;
        assert_eq!(controller.state, DeliveryState::Progressing);
    }
}

#[tokio::test]
async fn a_generator_of_a_group_with_the_same_prefix_is_not_followed() {
    let ready = condition("Ready", "True", "Succeeded", "");
    let mut spec = generated();
    spec["sourceRef"]["apiVersion"] = json!("source.extensions.fluxcd.io.example.org/v1");
    let controller = composed(json!({}), ready, spec).trace().await;
    assert_eq!(controller.state, DeliveryState::Unverified);
    assert_eq!(controller.sources.len(), 1);
}
