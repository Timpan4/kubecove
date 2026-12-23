//! What a Flux object waits for: dependencies across sources, and a refused chart repository.
use super::*;

#[tokio::test]
async fn a_dependency_that_fails_after_delivery_is_named() {
    let mut idle = waiting("infra");
    idle["observedGeneration"] = json!(2);
    idle["lastAppliedRevision"] = json!(B);
    let controller = Cluster::apps(depends_on(&["infra"]), idle)
        .with(
            "Kustomization",
            "flux-system/infra",
            json!({ "sourceRef": git() }),
            status(B, "False", "HealthCheckFailed", "timeout"),
        )
        .trace()
        .await;
    // Nothing new is known to wait, so this is not a blocked change.
    assert_eq!(controller.state, DeliveryState::Unverified);
    assert_eq!(controller.blockers[0].kind, DeliveryBlockerKind::Dependency);
    assert_eq!(controller.blockers[0].inspect.name, "infra");
}

/// `apps` waits for `b`, which waits for the ready `c`. Both are on another repository.
fn across_sources() -> Cluster {
    let other = json!({ "kind": "GitRepository", "name": "other" });
    let mut b = depends_on(&["c"]);
    b["sourceRef"] = other.clone();
    Cluster::apps(depends_on(&["b"]), waiting("b"))
        .with("Kustomization", "flux-system/b", b, waiting("c"))
        .with(
            "Kustomization",
            "flux-system/c",
            json!({ "sourceRef": other }),
            status(A, "True", "ReconciliationSucceeded", ""),
        )
}

#[tokio::test]
async fn a_chain_onto_another_source_compares_that_source() {
    let controller = across_sources()
        .with(
            "GitRepository",
            "flux-system/other",
            json!({ "url": "https://git.example.com/other" }),
            source_status("main@sha1:cccc", "True", "Succeeded", ""),
        )
        .trace()
        .await;
    let blocker = &controller.blockers[0];
    assert_eq!(blocker.inspect.name, "c");
    assert!(
        blocker.message.contains("has not applied main@sha1:cccc"),
        "{}",
        blocker.message
    );

    let denied = across_sources()
        .denied("GitRepository", "flux-system/other")
        .trace()
        .await;
    assert_eq!(denied.blockers[0].inspect.name, "b");
    assert_eq!(denied.gaps[0].reason, DeliveryGapReason::Denied);
}

#[tokio::test]
async fn a_refused_chart_repository_is_not_read() {
    for chart in [json!({}), json!({ "helmChart": "charts/shop-web" })] {
        let mut refused = json!({
            "observedGeneration": 1,
            "conditions": [condition(
                "Ready", "False", "AccessDenied", "cross-namespace references have been blocked",
            )],
        });
        merge(&mut refused, chart);
        let controller = chart_release(refused).release().await;
        let [source] = controller.sources.as_slice() else {
            panic!("one source, got {:?}", controller.sources);
        };
        assert_eq!(source.label, "HelmRepository charts/stable");
        assert_eq!(
            source
                .object
                .as_ref()
                .and_then(|object| object.uid.as_deref()),
            None
        );
        let refused = |gap: &DeliveryGap| gap.reason == DeliveryGapReason::Denied;
        assert!(controller.gaps.iter().any(refused), "{:?}", controller.gaps);
        assert_eq!(value(&controller, DeliveryRevisionRole::Available), None);
        assert_eq!(controller.blockers[0].inspect.name, "stable");
    }
}
