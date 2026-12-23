//! What an incomplete inventory leaves unverified.
use super::*;

#[tokio::test]
async fn only_a_complete_inventory_can_deny_a_claim() {
    let with_entries = |entries: Vec<Value>| {
        let mut status = status(B, "True", "ReconciliationSucceeded", "");
        status["inventory"]["entries"] = json!(entries);
        Cluster::apps(json!({}), status)
    };
    let other =
        |index: usize| json!({ "id": format!("prod_other-{index}_apps_Deployment"), "v": "v1" });
    let managed = deployment();

    let complete = with_entries(vec![other(0)])
        .query("Kustomization", "flux-system/apps", Some(&managed))
        .await;
    assert_eq!(
        complete.confirmation,
        DeliveryClaimConfirmation::NotReported
    );
    assert_eq!(complete.controller.state, DeliveryState::Delivered);

    let truncated = with_entries((0..=MAX_FLUX_INVENTORY_ENTRIES).map(other).collect())
        .query("Kustomization", "flux-system/apps", Some(&managed))
        .await;
    assert_eq!(truncated.confirmation, DeliveryClaimConfirmation::Unknown);
    assert_eq!(
        truncated.controller.gaps[0].reason,
        DeliveryGapReason::Truncated
    );
    // Entries that were not read may name a workload that did not roll out.
    assert_eq!(truncated.controller.state, DeliveryState::Unverified);
}

#[tokio::test]
async fn a_ready_release_without_an_inventory_is_unverified() {
    let release = |inventory: Value| {
        let mut status = json!({
            "observedGeneration": 2, "helmChart": "charts/shop-web",
            "lastAttemptedRevision": "1.1.0",
            "conditions": [condition("Ready", "True", "UpgradeSucceeded", "upgraded")],
            "history": [
                { "version": 1, "status": "deployed", "chartName": "web", "chartVersion": "1.1.0" },
            ],
        });
        merge(&mut status, inventory);
        chart_release(status).release()
    };
    let listed =
        json!({ "inventory": { "entries": [{ "id": "prod_web_apps_Deployment", "v": "v1" }] } });
    assert_eq!(release(listed).await.state, DeliveryState::Delivered);
    let missing = release(json!({})).await;
    assert_eq!(missing.state, DeliveryState::Unverified);
    assert_ne!(missing.gaps, []);
}
