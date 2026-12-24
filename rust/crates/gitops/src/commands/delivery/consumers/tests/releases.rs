//! Failure modes covered: a release that an earlier source made shown as a match with the current
//! one, a release listed under a repository its spec no longer names, and a suspended consumer
//! that hides what it last applied.
use super::*;

const CHARTS: &str = "flux-system/charts";
const RETIRED: &str = "flux-system/retired";

fn template(repository: &str, namespace: &str) -> Value {
    json!({ "chart": { "spec": { "chart": "web", "sourceRef": {
        "kind": "HelmRepository", "name": repository, "namespace": namespace,
    } } }, "generation": 2 })
}

fn condition(kind: &str, status: &str, reason: &str, generation: i64) -> Value {
    json!({ "type": kind, "status": status, "reason": reason, "observedGeneration": generation })
}

/// A release at generation 2 as helm-controller leaves it after an upgrade to 1.2.0.
fn upgraded() -> Value {
    json!({
        "observedGeneration": 2, "lastAttemptedGeneration": 2, "helmChart": "flux-system/team-a-web",
        "lastAttemptedRevision": "1.2.0", "lastAttemptedConfigDigest": "sha256:new",
        "conditions": [
            condition("Ready", "True", "UpgradeSucceeded", 2),
            condition("Released", "True", "UpgradeSucceeded", 2),
        ],
        "history": [
            { "version": 2, "status": "deployed", "chartVersion": "1.2.0", "configDigest": "sha256:new" },
            { "version": 1, "status": "superseded", "chartVersion": "1.1.0", "configDigest": "sha256:old" },
        ],
    })
}

/// The same after every retry failed: Flux marks the generation observed and stops.
fn exhausted(deployed: &str) -> Value {
    let mut status = upgraded();
    status["failures"] = json!(1);
    status["upgradeFailures"] = json!(1);
    status["conditions"] = json!([
        condition("Ready", "False", "UpgradeFailed", 2),
        condition("Released", "False", "UpgradeFailed", 2),
        condition("Stalled", "True", "RetriesExceeded", 2),
    ]);
    status["history"] = json!([
        { "version": 2, "status": "failed", "chartVersion": "1.2.0", "configDigest": "sha256:new" },
        { "version": 1, "status": "deployed", "chartVersion": deployed, "configDigest": "sha256:old" },
    ]);
    status
}

/// Both repositories, and the chart `team-a-web` that Flux built from `source`.
fn charts(source: &str) -> Cluster {
    let digest = format!("sha256:{}", "b".repeat(64));
    let repository = |cluster: Cluster, id: &str| {
        cluster.with(
            "HelmRepository",
            id,
            json!({ "url": format!("https://{id}.example") }),
            json!({ "artifact": { "revision": digest } }),
        )
    };
    repository(repository(Cluster::default(), CHARTS), RETIRED).with(
        "HelmChart",
        "flux-system/team-a-web",
        json!({ "chart": "web", "sourceRef": { "kind": "HelmRepository", "name": source } }),
        json!({ "observedSourceArtifactRevision": digest, "artifact": { "revision": "1.2.0" } }),
    )
}

async fn release(status: Value) -> SourceConsumer {
    let dev = charts("charts")
        .with(
            "HelmRelease",
            "team-a/web",
            template("charts", "flux-system"),
            status,
        )
        .generations();
    let found = lookup(dev, vec![], "HelmRepository", CHARTS).await;
    consumer(&found, "dev", "web").clone()
}

#[tokio::test]
async fn a_release_from_before_a_failed_upgrade_is_never_a_match_by_version() {
    let current = release(upgraded()).await;
    assert_eq!(
        (current.revision_state, current.revision_note),
        (Revision::Has, None)
    );

    // Another repository can have made this 1.2.0. The status does not say which one did.
    let same = release(exhausted("1.2.0")).await;
    assert_eq!(same.revision_state, Revision::Unknown);
    assert!(same.revision_note.unwrap().contains("earlier source"));
    assert_eq!(
        same.applied.unwrap().evidence.field,
        "status.history[1].chartVersion"
    );

    // Whichever source made 1.1.0, it is not the 1.2.0 that failed.
    let older = release(exhausted("1.1.0")).await;
    assert_eq!(older.revision_state, Revision::Lacks);
    assert!(older.revision_note.unwrap().contains("earlier source"));

    // A rollback deploys the old chart again as the newest release.
    let mut rolled_back = exhausted("1.2.0");
    rolled_back["conditions"] = json!([
        condition("Ready", "False", "RollbackSucceeded", 2),
        condition("Released", "False", "UpgradeFailed", 2),
        condition("Remediated", "True", "RollbackSucceeded", 2),
    ]);
    rolled_back["history"][1]["status"] = json!("superseded");
    rolled_back["history"].as_array_mut().unwrap().insert(
        0,
        json!({ "version": 3, "status": "deployed", "chartVersion": "1.2.0", "configDigest": "sha256:old" }),
    );
    assert_eq!(release(rolled_back).await.revision_state, Revision::Unknown);

    // An upgrade that succeeded on a retry keeps its failure count.
    let mut retried = upgraded();
    retried["upgradeFailures"] = json!(1);
    assert_eq!(release(retried).await.revision_state, Revision::Has);
}

#[tokio::test]
async fn a_refused_source_did_not_make_the_deployed_release() {
    // Flux marks the generation observed, but it never attempted a release for it.
    let mut refused = upgraded();
    refused["lastAttemptedGeneration"] = json!(1);
    refused["conditions"] = json!([
        condition("Ready", "False", "AccessDenied", 2),
        condition("Released", "True", "UpgradeSucceeded", 1),
        condition("Stalled", "True", "AccessDenied", 2),
    ]);
    let refused = release(refused).await;
    assert_eq!(
        (refused.revision_state, refused.applied),
        (Revision::Unknown, None)
    );
}

#[tokio::test]
async fn a_digest_proves_the_chart_after_a_failed_upgrade() {
    let digest = format!("sha256:{}", "c".repeat(64));
    let mut failed = exhausted("1.2.0+cccccccccccc");
    failed["history"][1]["ociDigest"] = json!(digest);
    let dev = Cluster::default()
        .with(
            "OCIRepository",
            "team-a/web",
            json!({ "url": "oci://registry.example/web" }),
            json!({ "artifact": { "revision": format!("1.2.0@{digest}") } }),
        )
        .with(
            "HelmRelease",
            "team-a/release",
            json!({ "chartRef": { "kind": "OCIRepository", "name": "web" }, "generation": 2 }),
            failed,
        )
        .generations();
    let found = lookup(dev, vec![], "OCIRepository", "team-a/web").await;
    assert_eq!(
        consumer(&found, "dev", "release").revision_state,
        Revision::Has
    );
}

#[tokio::test]
async fn a_release_is_listed_under_the_repository_its_spec_names() {
    let mut behind = upgraded();
    behind["observedGeneration"] = json!(1);
    // The chart is still the one Flux built from the retired repository.
    let dev = charts("retired")
        .with(
            "HelmRelease",
            "team-a/web",
            template("charts", "flux-system"),
            behind.clone(),
        )
        // Its next chart goes to another namespace.
        .with(
            "HelmRelease",
            "team-a/moved",
            template("retired", "team-b"),
            behind.clone(),
        )
        .with(
            "HelmRelease",
            "team-a/typed",
            json!({ "chartRef": { "kind": "OCIRepository", "name": "web" }, "generation": 2 }),
            behind,
        )
        .generations();
    let found = lookup(dev.clone(), vec![], "HelmRepository", RETIRED).await;
    assert_eq!(names(&found), ["team-a-web"]);
    let found = lookup(dev, vec![], "HelmRepository", CHARTS).await;
    assert_eq!(names(&found), ["web"]);
    let web = consumer(&found, "dev", "web");
    assert_eq!(web.links[0].field, "spec.chart.spec.sourceRef");
    assert_eq!(
        (web.depth, web.revision_state, &web.applied),
        (1, Revision::Unknown, &None)
    );
}

#[tokio::test]
async fn a_suspended_consumer_shows_what_it_last_reported_without_a_verdict() {
    let ready = json!([condition("Ready", "True", "Succeeded", 1)]);
    let old = format!("main@sha1:{OLD}");
    let mut release = upgraded();
    release["conditions"] = ready.clone();
    release["lastAttemptedGeneration"] = json!(1);
    let dev = platform(NEW)
        .with(
            "Kustomization",
            "flux-system/apps",
            json!({ "sourceRef": repo(), "suspend": true, "generation": 2 }),
            json!({ "observedGeneration": 2, "conditions": ready, "lastAppliedRevision": old }),
        )
        // It never applied anything.
        .with(
            "Kustomization",
            "flux-system/empty",
            json!({ "sourceRef": repo(), "suspend": true, "generation": 2 }),
            json!({ "observedGeneration": 2, "conditions": ready }),
        )
        .with(
            "HelmRelease",
            "flux-system/release",
            json!({ "chartRef": repo(), "suspend": true, "generation": 2 }),
            release,
        )
        .with(
            "HelmChart",
            "flux-system/chart",
            json!({ "sourceRef": repo(), "suspend": true, "generation": 2 }),
            json!({ "observedGeneration": 2, "conditions": ready, "observedSourceArtifactRevision": old }),
        )
        // Its address matches, and its artifact can be from the address it had before.
        .with(
            "GitRepository",
            "flux-system/mirror",
            json!({ "url": "https://git.example/acme/platform", "suspend": true, "generation": 2 }),
            json!({ "observedGeneration": 2, "conditions": ready, "artifact": { "revision": old } }),
        )
        .generations();
    let found = lookup(dev, vec![], "GitRepository", "flux-system/platform").await;
    for (name, value) in [
        ("apps", old.as_str()),
        ("release", "1.2.0"),
        ("chart", &old),
        ("mirror", &old),
    ] {
        let one = consumer(&found, "dev", name);
        assert_eq!(one.revision_state, Revision::Unknown, "{name}");
        assert_eq!(one.applied.as_ref().unwrap().value, value, "{name}");
        let note = one.revision_note.as_ref().unwrap();
        assert!(note.starts_with("It is suspended"), "{name}: {note}");
    }
    let empty = consumer(&found, "dev", "empty");
    assert_eq!(empty.applied, None);
    assert_eq!(
        empty.revision_note.as_deref(),
        Some("It reports no revision of this source.")
    );
}
