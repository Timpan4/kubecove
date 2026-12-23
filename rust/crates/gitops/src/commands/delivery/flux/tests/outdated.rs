//! A source that no longer is what the spec asks for: a chart built from an earlier template, and
//! a suspended source with another pin.
use super::*;

fn release_status() -> Value {
    json!({
        "observedGeneration": 1, "helmChart": "charts/shop-web", "lastAttemptedRevision": "1.1.0",
        "conditions": [{ "type": "Ready", "status": "True", "observedGeneration": 1 }],
        "history": [{ "version": 1, "status": "deployed", "chartVersion": "1.1.0" }],
        "inventory": { "entries": [] },
    })
}

/// `HelmRelease` web with a new template, while its chart is still made from `charts/stable`.
fn moved(template: Value) -> Cluster {
    let mut cluster = chart_release(json!({}));
    // The old repository is gone.
    cluster
        .0
        .remove(&Cluster::path("HelmRepository", "charts/stable"));
    cluster
        .with(
            "HelmRelease",
            "shop/web",
            json!({ "chart": { "spec": template } }),
            release_status(),
        )
        .with(
            "HelmRepository",
            "charts/next",
            json!({ "url": "https://next.example.com" }),
            source_status("sha256:2", "True", "Succeeded", ""),
        )
}

fn template(chart: &str, repository: &str, namespace: &str) -> Value {
    json!({
        "chart": chart, "version": "1.x",
        "sourceRef": { "kind": "HelmRepository", "name": repository, "namespace": namespace },
    })
}

#[tokio::test]
async fn a_chart_from_an_earlier_template_neither_blocks_nor_offers_anything() {
    let controller = moved(template("web", "next", "charts")).release().await;
    assert_eq!(controller.state, DeliveryState::Progressing);
    assert_eq!(controller.blockers, []);
    assert_eq!(value(&controller, DeliveryRevisionRole::Available), None);
    let labels: Vec<_> = controller
        .sources
        .iter()
        .map(|source| source.label.as_str())
        .collect();
    assert_eq!(labels, ["https://next.example.com"]);
    assert_eq!(controller.gaps[0].reason, DeliveryGapReason::NotReported);
    assert!(controller.gaps[0].message.contains("charts/shop-web"));

    // The old chart's revisions are not from the new repository.
    assert_eq!(
        value(&controller, DeliveryRevisionRole::Applied),
        Some("1.1.0")
    );
    for revision in &controller.revisions {
        let configured = revision.role == DeliveryRevisionRole::Configured;
        assert_eq!(revision.source_index.is_some(), configured);
    }

    // Another namespace, chart, version or build option is another template too, and its own
    // repository counts.
    let edited = |field: &str, value: Value| {
        let mut template = template("web", "stable", "charts");
        template[field] = value;
        template
    };
    for spec in [
        template("web", "stable", "other"),
        template("api", "stable", "charts"),
        edited("version", json!("2.x")),
        edited("valuesFiles", json!(["prod.yaml"])),
        edited("ignoreMissingValuesFiles", json!(true)),
        edited("reconcileStrategy", json!("Revision")),
        edited("verify", json!({ "provider": "cosign" })),
    ] {
        let controller = moved(spec.clone()).release().await;
        assert_eq!(value(&controller, DeliveryRevisionRole::Available), None);
        assert_eq!(controller.sources.len(), 1, "{spec}");
        assert_eq!(controller.state, DeliveryState::Blocked, "{spec}");
        assert_eq!(controller.blockers[0].inspect.name, "stable");
    }

    // The chart of the current template keeps its artifact and its missing repository. Options at
    // their default are the same template.
    let mut defaults = edited("valuesFiles", json!([]));
    defaults["reconcileStrategy"] = json!("ChartVersion");
    let current = moved(defaults).release().await;
    assert_eq!(
        value(&current, DeliveryRevisionRole::Available),
        Some("1.1.0")
    );
    assert_eq!(current.state, DeliveryState::Blocked);
}

#[tokio::test]
async fn a_suspended_source_with_another_pin_is_not_delivered() {
    for (artifact, commit, expected) in [
        (B, None, DeliveryState::Delivered),
        (B, Some("bbbb"), DeliveryState::Delivered),
        ("sha1:bbbb", Some("bbbb"), DeliveryState::Delivered),
        ("main/bbbb", Some("bbbb"), DeliveryState::Delivered),
        (B, Some("cccc"), DeliveryState::Unverified),
    ] {
        let controller = Cluster::apps(
            json!({}),
            status(artifact, "True", "ReconciliationSucceeded", ""),
        )
        .with(
            "GitRepository",
            "flux-system/repo",
            json!({
                "url": "https://git.example.com/repo", "suspend": true,
                "ref": { "branch": "main", "commit": commit },
            }),
            source_status(artifact, "True", "Succeeded", ""),
        )
        .trace()
        .await;
        assert_eq!(controller.state, expected, "{artifact} {commit:?}");
    }
}

#[tokio::test]
async fn a_release_that_the_last_attempt_did_not_make_is_of_no_known_source() {
    let status = |released: &str, attempted: i64| {
        json!({
            "observedGeneration": 2, "helmChart": "charts/shop-web",
            "lastAttemptedGeneration": attempted, "lastAttemptedRevision": "1.1.0",
            "conditions": [
                condition("Ready", released, "UpgradeFailed", ""),
                condition("Released", released, "UpgradeFailed", ""),
            ],
            "history": [
                { "version": 2, "status": if released == "True" { "deployed" } else { "failed" }, "chartVersion": "1.1.0" },
                { "version": 1, "status": if released == "True" { "superseded" } else { "deployed" }, "chartVersion": "1.1.0" },
            ],
        })
    };
    // The index of the source that the attempted and the applied revision are from.
    for (status, attempted, applied) in [
        (status("True", 2), Some(0), Some(0)),
        // The same version can come from a repository that the spec named before.
        (status("False", 2), Some(0), None),
        (status("True", 1), None, None),
    ] {
        let controller = chart_release(status).release().await;
        for (role, expected) in [
            (DeliveryRevisionRole::Attempted, attempted),
            (DeliveryRevisionRole::Applied, applied),
        ] {
            let revision = revision(&controller, role).unwrap();
            assert_eq!(revision.value, "1.1.0");
            assert_eq!(revision.source_index, expected, "{role:?}");
        }
    }
}
