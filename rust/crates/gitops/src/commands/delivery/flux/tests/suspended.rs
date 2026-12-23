//! A suspended object keeps its last report. Failure modes covered: that report shown as what stops
//! the current revision or source, and a report that still applies being dropped.
use super::*;

const REFUSED: &str =
    "can't access 'GitRepository/other/repo', cross-namespace references have been blocked";

fn suspended(source: Value, status: Value) -> Cluster {
    Cluster::apps(json!({ "suspend": true, "sourceRef": source }), status)
}

fn kinds(controller: &DeliveryController) -> Vec<DeliveryBlockerKind> {
    controller
        .blockers
        .iter()
        .map(|blocker| blocker.kind)
        .collect()
}

#[tokio::test]
async fn a_failure_holds_only_the_revision_it_was_about() {
    let earlier = suspended(git(), status(A, "False", "BuildFailed", "bad yaml"))
        .trace()
        .await;
    assert_eq!(earlier.state, DeliveryState::Held);
    assert_eq!(kinds(&earlier), [DeliveryBlockerKind::Suspended]);
    assert_eq!(
        earlier.gaps[0].message,
        "Kustomization flux-system/apps is suspended, and its last report is about main@sha1:aaaa, not the available main@sha1:bbbb: BuildFailed: bad yaml"
    );
    // The report itself stays where conditions are shown.
    assert_eq!(earlier.statuses[0].value, "False");

    let mut same = status(A, "False", "BuildFailed", "bad yaml");
    same["lastAttemptedRevision"] = json!(B);
    let same = suspended(git(), same).trace().await;
    assert_eq!(same.state, DeliveryState::Held);
    assert_eq!(
        kinds(&same),
        [
            DeliveryBlockerKind::Suspended,
            DeliveryBlockerKind::Reconcile
        ]
    );

    // A source back at the applied revision does not show that the failed attempt left it alone.
    let mut back = status(B, "False", "BuildFailed", "bad yaml");
    back["lastAttemptedRevision"] = json!(A);
    let back = suspended(git(), back).trace().await;
    assert_eq!(back.state, DeliveryState::Unverified);
    assert_eq!(kinds(&back), [DeliveryBlockerKind::Suspended]);
}

#[tokio::test]
async fn a_refusal_holds_only_the_source_it_was_about() {
    let refused = || status(A, "False", "AccessDenied", REFUSED);
    let moved = suspended(git(), refused()).trace().await;
    assert_eq!(moved.state, DeliveryState::Held);
    assert_eq!(kinds(&moved), [DeliveryBlockerKind::Suspended]);
    assert_eq!(value(&moved, DeliveryRevisionRole::Available), Some(B));
    let denied = |gap: &DeliveryGap| gap.reason == DeliveryGapReason::Denied;
    assert!(!moved.gaps.iter().any(denied), "{:?}", moved.gaps);
    assert!(moved.gaps[0].message.contains(REFUSED));

    let other = |name: &str| json!({ "kind": "GitRepository", "name": name, "namespace": "other" });
    let same = suspended(other("repo"), refused()).trace().await;
    assert!(same.gaps.iter().any(denied), "{:?}", same.gaps);
    assert_eq!(value(&same, DeliveryRevisionRole::Available), None);
    assert_eq!(
        kinds(&same),
        [DeliveryBlockerKind::Suspended, DeliveryBlockerKind::Source]
    );

    let renamed = suspended(other("repo-2"), refused()).trace().await;
    assert!(!renamed.gaps.iter().any(denied), "{:?}", renamed.gaps);
}

#[tokio::test]
async fn an_earlier_source_report_does_not_block_a_usable_source() {
    let controller = suspended(git(), status(A, "False", "ArtifactFailed", "no artifact"))
        .trace()
        .await;
    assert_eq!(controller.state, DeliveryState::Held);
    assert_eq!(kinds(&controller), [DeliveryBlockerKind::Suspended]);
    assert!(controller.gaps[0].message.contains("no artifact"));
}

#[tokio::test]
async fn an_earlier_wait_does_not_vouch_for_an_unread_dependency() {
    let mut spec = depends_on(&["infra"]);
    merge(&mut spec, json!({ "suspend": true }));
    let controller = Cluster::apps(spec, waiting("infra"))
        .denied("Kustomization", "flux-system/infra")
        .trace()
        .await;
    assert_eq!(kinds(&controller), [DeliveryBlockerKind::Suspended]);
    assert_eq!(controller.gaps[0].reason, DeliveryGapReason::Denied);
}

#[tokio::test]
async fn a_release_failure_does_not_hold_a_chart_from_another_template() {
    let release = |chart: &str| {
        chart_release(json!({})).with(
            "HelmRelease",
            "shop/web",
            json!({ "suspend": true, "chart": { "spec": {
                "chart": chart, "version": "1.x",
                "sourceRef": { "kind": "HelmRepository", "name": "stable", "namespace": "charts" },
            } } }),
            json!({
                "observedGeneration": 1, "helmChart": "charts/shop-web",
                "lastAttemptedRevision": "1.1.0",
                "conditions": [condition("Ready", "False", "UpgradeFailed", "timed out")],
                "history": [{ "version": 1, "status": "deployed", "chartVersion": "1.0.0" }],
            }),
        )
    };
    let same = release("web").release().await;
    assert!(kinds(&same).contains(&DeliveryBlockerKind::Reconcile));
    let moved = release("api").release().await;
    assert!(!kinds(&moved).contains(&DeliveryBlockerKind::Reconcile));
    let kept = |gap: &DeliveryGap| gap.message.contains("UpgradeFailed: timed out");
    assert!(moved.gaps.iter().any(kept), "{:?}", moved.gaps);
}
