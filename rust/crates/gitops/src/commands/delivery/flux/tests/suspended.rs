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

    // A gate refuses a source in the object's own namespace too.
    let gate = "can't access 'ExternalArtifact/flux-system/repo', ExternalArtifact feature gate is disabled";
    let gated = suspended(
        json!({ "kind": "ExternalArtifact", "name": "repo" }),
        status(A, "False", "AccessDenied", gate),
    );
    let gated = gated.trace().await;
    assert!(gated.gaps.iter().any(denied), "{:?}", gated.gaps);

    // The same name in another kind is another source.
    let kind = suspended(git(), status(A, "False", "AccessDenied", gate));
    let kind = kind.trace().await;
    assert_eq!(kind.state, DeliveryState::Held);
    assert_eq!(kinds(&kind), [DeliveryBlockerKind::Suspended]);
    assert!(!kind.gaps.iter().any(denied), "{:?}", kind.gaps);
    assert_eq!(value(&kind, DeliveryRevisionRole::Available), Some(B));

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

/// `shop/web`, suspended after the spec that was last attempted.
fn held_release(spec: Value, ready: Value, history: Value) -> Cluster {
    let mut held = json!({ "suspend": true, "generation": 2 });
    merge(&mut held, spec);
    chart_release(json!({}))
        .with(
            "HelmChart",
            "charts/other",
            json!({ "chart": "other", "version": "1.x", "sourceRef": { "kind": "HelmRepository", "name": "stable" } }),
            source_status("1.1.0", "True", "ChartPullSucceeded", ""),
        )
        .with(
            "HelmRelease",
            "shop/web",
            held,
            json!({
                "observedGeneration": 2, "lastAttemptedGeneration": 1,
                "conditions": [ready], "history": history,
            }),
        )
}

// Failure mode: only kustomize-controller's wording is understood, so a release loses a refusal
// that still applies.
#[tokio::test]
async fn a_release_keeps_the_refusal_of_the_chart_it_still_names() {
    let refused = async |spec: &Value, chart: &str| {
        let message = format!("cross-namespace references are not allowed: cannot access {chart}");
        let ready = condition("Ready", "False", "AccessDenied", &message);
        let release = held_release(spec.clone(), ready, json!([])).release().await;
        let denied = |gap: &DeliveryGap| gap.reason == DeliveryGapReason::Denied;
        release.gaps.iter().any(denied)
    };
    let template = json!({ "chart": { "spec": {
        "chart": "web", "version": "1.x",
        "sourceRef": { "kind": "HelmRepository", "name": "stable", "namespace": "charts" },
    } } });
    let direct =
        json!({ "chartRef": { "kind": "HelmChart", "name": "other", "namespace": "charts" } });
    for (spec, same, earlier) in [
        (&template, "charts/shop-web", "old/shop-web"),
        (&direct, "charts/other", "charts/web"),
    ] {
        for separator in [" ", "/"] {
            assert!(refused(spec, &format!("HelmChart{separator}{same}")).await);
            assert!(!refused(spec, &format!("HelmChart{separator}{earlier}")).await);
        }
        assert!(refused(spec, "it").await, "an unknown message is kept");
    }
}

// Failure mode: a release that moved to another chart while suspended credits the version it
// deployed from the earlier one to the new one.
#[tokio::test]
async fn a_version_alone_does_not_tie_a_held_release_to_its_new_chart() {
    let position = async |chart: Value, digest: Option<&str>| {
        let history = json!([{
            "version": 1, "status": "deployed", "chartVersion": "1.1.0", "ociDigest": digest,
        }]);
        let ready = condition("Ready", "True", "UpgradeSucceeded", "");
        let release = held_release(json!({ "chartRef": chart }), ready, history);
        let release = release.release().await;
        let applied = |revision: &&DeliveryRevision| revision.role == DeliveryRevisionRole::Applied;
        release
            .revisions
            .iter()
            .find(applied)
            .expect("applied")
            .source_index
    };
    let chart = json!({ "kind": "HelmChart", "name": "other", "namespace": "charts" });
    assert_eq!(position(chart, None).await, None);
    let oci = json!({ "kind": "OCIRepository", "name": "web" });
    assert_eq!(position(oci, Some("sha256:0123")).await, Some(0));
}
