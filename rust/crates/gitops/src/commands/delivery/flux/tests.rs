//! Failure modes covered: an attempt or a green Ready shown as delivery, a blocker without its
//! root, a gap read as "not blocked" or "not managed", and a credential or remote object leaking.
mod generator;

mod inventory;
mod outdated;
mod suspended;
mod waiting;

use super::*;
use crate::models::DeliveryRevision;
use kubecove_kube::commands::discovery_fixture::{FixtureKind, client_with_lists};
use serde_json::json;
use std::collections::BTreeMap;

const A: &str = "main@sha1:aaaa";
const B: &str = "main@sha1:bbbb";

const fn kind(
    group: &'static str,
    version: &'static str,
    kind: &'static str,
    plural: &'static str,
) -> FixtureKind {
    FixtureKind {
        group,
        version,
        kind,
        plural,
        namespaced: true,
    }
}

const SOURCE: &str = "source.toolkit.fluxcd.io";
const KINDS: &[FixtureKind] = &[
    kind(SOURCE, "v1", "GitRepository", "gitrepositories"),
    kind(SOURCE, "v1", "OCIRepository", "ocirepositories"),
    kind(SOURCE, "v1", "HelmRepository", "helmrepositories"),
    kind(SOURCE, "v1", "HelmChart", "helmcharts"),
    kind(
        "kustomize.toolkit.fluxcd.io",
        "v1",
        "Kustomization",
        "kustomizations",
    ),
    kind(SOURCE, "v1", "ExternalArtifact", "externalartifacts"),
    kind(
        "source.extensions.fluxcd.io",
        "v1beta1",
        "ArtifactGenerator",
        "artifactgenerators",
    ),
    // An older served version than the catalog's, so a hardcoded one would not be found.
    kind(
        "helm.toolkit.fluxcd.io",
        "v2beta2",
        "HelmRelease",
        "helmreleases",
    ),
];

#[derive(Default)]
struct Cluster(BTreeMap<String, Value>);

impl Cluster {
    fn path(kind: &str, id: &str) -> String {
        let (namespace, name) = id.split_once('/').expect("namespace/name");
        let kind = KINDS
            .iter()
            .find(|known| known.kind == kind)
            .expect("fixture kind");
        format!(
            "/apis/{}/{}/namespaces/{namespace}/{}/{name}",
            kind.group, kind.version, kind.plural
        )
    }

    fn with(mut self, kind: &str, id: &str, spec: Value, status: Value) -> Self {
        let path = Self::path(kind, id);
        let (namespace, name) = id.split_once('/').expect("namespace/name");
        let object = json!({
            "apiVersion": path.split('/').skip(2).take(2).collect::<Vec<_>>().join("/"),
            "kind": kind,
            "metadata": {
                "name": name, "namespace": namespace, "generation": 2, "uid": format!("uid-{name}"),
            },
            "spec": spec,
            "status": status,
        });
        self.0.insert(path, object);
        self
    }

    fn denied(mut self, kind: &str, id: &str) -> Self {
        self.0.insert(
            Self::path(kind, id),
            json!({
                "kind": "Status", "apiVersion": "v1", "metadata": {}, "status": "Failure",
                "message": "forbidden", "reason": "Forbidden", "code": 403,
            }),
        );
        self
    }

    /// A `GitRepository` that offers artifact B, and a Kustomization `apps` on it.
    fn apps(spec: Value, status: Value) -> Self {
        let mut full = json!({ "sourceRef": git(), "path": "./apps" });
        merge(&mut full, spec);
        Self::default()
            .with(
                "GitRepository",
                "flux-system/repo",
                json!({ "url": "https://me:token@git.example.com/repo?key=1", "ref": { "branch": "main" } }),
                source_status(B, "True", "Succeeded", "stored artifact"),
            )
            .with("Kustomization", "flux-system/apps", full, status)
    }

    async fn query(
        self,
        kind: &str,
        id: &str,
        managed: Option<&DeliveryObjectRef>,
    ) -> ControllerRead {
        let (namespace, name) = id.split_once('/').expect("namespace/name");
        read(&ControllerQuery {
            client: &client_with_lists(KINDS, self.0),
            cluster: "prod",
            kind,
            name,
            namespace: Some(namespace),
            uid: None,
            managed,
        })
        .await
        .expect("read")
        .unwrap_or_else(|gap| panic!("{}", gap.message))
    }

    async fn trace(self) -> DeliveryController {
        self.query("Kustomization", "flux-system/apps", None)
            .await
            .controller
    }

    async fn release(self) -> DeliveryController {
        self.query("HelmRelease", "shop/web", None).await.controller
    }
}

fn merge(target: &mut Value, extra: Value) {
    let (Some(target), Value::Object(extra)) = (target.as_object_mut(), extra) else {
        panic!("objects");
    };
    target.extend(extra);
}

fn git() -> Value {
    json!({ "kind": "GitRepository", "name": "repo" })
}

fn condition(kind: &str, status: &str, reason: &str, message: &str) -> Value {
    json!({
        "type": kind, "status": status, "reason": reason, "message": message,
        "observedGeneration": 2, "lastTransitionTime": "2026-01-02T03:04:05Z",
    })
}

fn source_status(revision: &str, ready: &str, reason: &str, message: &str) -> Value {
    json!({
        "observedGeneration": 2,
        "artifact": { "revision": revision, "lastUpdateTime": "2026-01-01T00:00:00Z" },
        "conditions": [condition("Ready", ready, reason, message)],
    })
}

/// A Kustomization that applied `applied`. Flux leaves observedGeneration behind on a failure.
fn status(applied: &str, ready: &str, reason: &str, message: &str) -> Value {
    json!({
        "observedGeneration": if ready == "True" { 2 } else { 1 },
        "lastAppliedRevision": applied, "lastAttemptedRevision": applied,
        "conditions": [condition("Ready", ready, reason, message)],
        "inventory": { "entries": [{ "id": "prod_api_apps_Deployment", "v": "v1" }] },
    })
}

fn waiting(dependency: &str) -> Value {
    status(
        A,
        "False",
        "DependencyNotReady",
        &format!("dependency 'flux-system/{dependency}' is not ready"),
    )
}

fn depends_on(names: &[&str]) -> Value {
    json!({
        "sourceRef": git(),
        "dependsOn": names.iter().map(|name| json!({ "name": name })).collect::<Vec<_>>(),
    })
}

fn value(controller: &DeliveryController, role: DeliveryRevisionRole) -> Option<&str> {
    revision(controller, role).map(|revision| revision.value.as_str())
}

fn revision(
    controller: &DeliveryController,
    role: DeliveryRevisionRole,
) -> Option<&DeliveryRevision> {
    controller
        .revisions
        .iter()
        .find(|revision| revision.role == role)
}

fn fields(blocker: &DeliveryBlocker) -> Vec<String> {
    blocker
        .evidence
        .iter()
        .map(|evidence| format!("{} {}", evidence.object.name, evidence.field))
        .collect()
}

fn deployment() -> DeliveryObjectRef {
    DeliveryObjectRef {
        cluster: "prod".into(),
        api_version: Some("apps/v1".into()),
        kind: "Deployment".into(),
        namespace: Some("prod".into()),
        name: "api".into(),
        uid: Some("uid-api".into()),
    }
}

#[tokio::test]
async fn an_applied_artifact_is_delivered_and_credentials_stay_private() {
    let read = Cluster::apps(json!({}), status(B, "True", "ReconciliationSucceeded", ""))
        .query("Kustomization", "flux-system/apps", Some(&deployment()))
        .await;
    let controller = read.controller;
    assert_eq!(controller.state, DeliveryState::Delivered);
    assert_eq!(read.confirmation, DeliveryClaimConfirmation::Confirmed);
    assert_eq!(controller.managed_workloads[0].name, "api");
    assert_eq!(controller.object.uid.as_deref(), Some("uid-apps"));
    assert_eq!(controller.sources[0].label, "https://git.example.com/repo");
    assert_eq!(
        controller.sources[0]
            .object
            .as_ref()
            .and_then(|object| object.uid.as_deref()),
        Some("uid-repo")
    );
    assert_eq!(controller.blockers, []);
    assert!(controller.gaps.is_empty(), "{:?}", controller.gaps);
    assert_eq!(
        object::without_credentials(
            "Get \"https://u:p@h/x?X-Sig=1\": denied, see ssh://git@h:22/r"
        ),
        "Get \"https://h/x\": denied, see ssh://h:22/r"
    );
}

#[tokio::test]
async fn a_dependency_that_is_not_ready_blocks_the_fetched_artifact() {
    let controller = Cluster::apps(depends_on(&["infra"]), waiting("infra"))
        .with(
            "Kustomization",
            "flux-system/infra",
            json!({ "sourceRef": git() }),
            status(A, "False", "HealthCheckFailed", "timeout"),
        )
        .trace()
        .await;
    assert_eq!(controller.state, DeliveryState::Blocked);
    assert_eq!(value(&controller, DeliveryRevisionRole::Applied), Some(A));
    assert_eq!(value(&controller, DeliveryRevisionRole::Available), Some(B));
    assert_eq!(
        value(&controller, DeliveryRevisionRole::Configured),
        Some("main")
    );
    let [blocker] = controller.blockers.as_slice() else {
        panic!("{:?}", controller.blockers);
    };
    assert_eq!(blocker.kind, DeliveryBlockerKind::Dependency);
    assert!(!blocker.intentional);
    assert_eq!(blocker.inspect.uid.as_deref(), Some("uid-infra"));
    assert_eq!(
        fields(blocker),
        [
            "apps spec.dependsOn[0]",
            "apps status.conditions[Ready]",
            "infra status.conditions[Ready]",
            "infra status.observedGeneration",
        ]
    );
}

#[tokio::test]
async fn a_dependency_chain_leads_to_its_suspended_root() {
    let mut suspended = json!({ "sourceRef": git() });
    merge(&mut suspended, json!({ "suspend": true }));
    let controller = Cluster::apps(depends_on(&["db"]), waiting("db"))
        .with(
            "Kustomization",
            "flux-system/db",
            depends_on(&["crds"]),
            waiting("crds"),
        )
        .with(
            "Kustomization",
            "flux-system/crds",
            suspended,
            status(A, "False", "BuildFailed", "bad yaml"),
        )
        .trace()
        .await;
    let blocker = &controller.blockers[0];
    assert_eq!(controller.state, DeliveryState::Blocked);
    assert_eq!(blocker.inspect.name, "crds");
    assert!(blocker.intentional);
    assert_eq!(
        blocker.message,
        "Dependency Kustomization flux-system/db waits for Kustomization flux-system/crds, which is suspended and is not ready: BuildFailed: bad yaml"
    );
    assert!(fields(blocker).contains(&"crds spec.suspend".to_string()));
}

#[tokio::test]
async fn a_dependency_cycle_ends_and_is_named() {
    let controller = Cluster::apps(depends_on(&["db"]), waiting("db"))
        .with(
            "Kustomization",
            "flux-system/db",
            depends_on(&["apps"]),
            waiting("apps"),
        )
        .trace()
        .await;
    let blocker = &controller.blockers[0];
    assert!(blocker.message.contains("cycle"), "{}", blocker.message);
    assert_eq!(blocker.inspect.name, "db");
}

#[tokio::test]
async fn a_ready_dependency_on_an_older_revision_of_the_same_source_still_blocks() {
    let controller = Cluster::apps(
        depends_on(&["infra"]),
        status(
            A,
            "False",
            "DependencyNotReady",
            "dependency 'flux-system/infra' revision is not up to date",
        ),
    )
    .with(
        "Kustomization",
        "flux-system/infra",
        json!({ "sourceRef": git() }),
        status(A, "True", "ReconciliationSucceeded", ""),
    )
    .trace()
    .await;
    assert_eq!(controller.state, DeliveryState::Blocked);
    assert!(
        fields(&controller.blockers[0]).contains(&"infra status.lastAppliedRevision".to_string())
    );
}

#[tokio::test]
async fn a_missing_dependency_and_a_long_chain_are_reported() {
    let missing = Cluster::apps(depends_on(&["infra"]), waiting("infra"))
        .trace()
        .await;
    assert_eq!(missing.state, DeliveryState::Blocked);
    assert_eq!(
        missing.blockers[0].message,
        "Dependency Kustomization flux-system/infra does not exist"
    );

    let mut cluster = Cluster::apps(depends_on(&["d0"]), waiting("d0"));
    for index in 0..10 {
        let next = format!("d{}", index + 1);
        cluster = cluster.with(
            "Kustomization",
            &format!("flux-system/d{index}"),
            depends_on(&[&next]),
            waiting(&next),
        );
    }
    let long = cluster.trace().await;
    assert_eq!(long.blockers[0].inspect.name, "d5");
    assert_eq!(long.gaps[0].reason, DeliveryGapReason::Truncated);
}

#[tokio::test]
async fn an_unreadable_dependency_is_a_gap_and_blocks_only_by_flux_report() {
    let spec = json!({ "dependsOn": [{ "name": "infra", "namespace": "secure" }] });
    let reported = Cluster::apps(
        spec.clone(),
        status(
            A,
            "False",
            "DependencyNotReady",
            "dependency 'secure/infra' is not ready",
        ),
    )
    .denied("Kustomization", "secure/infra")
    .trace()
    .await;
    assert_eq!(reported.state, DeliveryState::Blocked);
    assert_eq!(reported.gaps[0].reason, DeliveryGapReason::Denied);
    assert_eq!(reported.blockers[0].inspect.uid, None);

    // B arrived after Flux last looked, so nothing says whether the dependency holds it.
    let silent = Cluster::apps(spec, status(A, "True", "ReconciliationSucceeded", ""))
        .denied("Kustomization", "secure/infra")
        .trace()
        .await;
    assert_eq!(silent.state, DeliveryState::Unverified);
    assert_eq!(silent.gaps[0].reason, DeliveryGapReason::Denied);
    assert_eq!(silent.blockers, []);
}

#[tokio::test]
async fn a_ready_expression_is_never_evaluated_here() {
    let spec = json!({ "dependsOn": [{ "name": "infra", "readyExpr": "dep.status.x == 1" }] });
    let infra = || {
        (
            json!({ "sourceRef": git() }),
            status(A, "False", "BuildFailed", ""),
        )
    };
    let silent = Cluster::apps(
        spec.clone(),
        status(A, "True", "ReconciliationSucceeded", ""),
    )
    .with("Kustomization", "flux-system/infra", infra().0, infra().1)
    .trace()
    .await;
    assert_eq!(silent.blockers, []);
    assert_eq!(silent.state, DeliveryState::Unverified);
    assert_eq!(silent.gaps[0].reason, DeliveryGapReason::NotReported);

    let reported = Cluster::apps(spec, waiting("infra"))
        .with("Kustomization", "flux-system/infra", infra().0, infra().1)
        .trace()
        .await;
    assert_eq!(reported.state, DeliveryState::Blocked);
    assert!(
        fields(&reported.blockers[0]).contains(&"apps spec.dependsOn[0].readyExpr".to_string())
    );
}

#[tokio::test]
async fn a_failed_fetch_keeps_the_last_artifact_and_is_not_delivered() {
    let failing = |applied, ready, reason| {
        Cluster::apps(json!({}), status(applied, ready, reason, "")).with(
            "GitRepository",
            "flux-system/repo",
            json!({ "url": "https://git.example.com/repo" }),
            source_status(B, "False", "GitOperationFailed", "authentication required"),
        )
    };
    let behind = failing(A, "Unknown", "Progressing").trace().await;
    assert_eq!(value(&behind, DeliveryRevisionRole::Available), Some(B));
    assert_eq!(behind.state, DeliveryState::Blocked);
    let blocker = &behind.blockers[0];
    assert_eq!(blocker.kind, DeliveryBlockerKind::Source);
    assert_eq!(
        fields(blocker),
        [
            "repo status.conditions[Ready]",
            "repo status.artifact.revision"
        ]
    );

    // B is applied, but whether it is still the newest revision cannot be known.
    let applied = failing(B, "True", "ReconciliationSucceeded").trace().await;
    assert_eq!(applied.state, DeliveryState::Unverified);
    assert_eq!(applied.blockers.len(), 1);
}

#[tokio::test]
async fn an_unreadable_source_leaves_the_available_revision_unknown() {
    let controller = Cluster::apps(json!({}), status(A, "True", "ReconciliationSucceeded", ""))
        .denied("GitRepository", "flux-system/repo")
        .trace()
        .await;
    assert_eq!(controller.state, DeliveryState::Unverified);
    assert_eq!(value(&controller, DeliveryRevisionRole::Available), None);
    assert_eq!(controller.gaps[0].reason, DeliveryGapReason::Denied);
}

#[tokio::test]
async fn a_refused_cross_namespace_source_is_a_gap_and_offers_nothing() {
    let mut spec = json!({});
    merge(
        &mut spec,
        json!({ "sourceRef": { "kind": "GitRepository", "name": "repo", "namespace": "other" } }),
    );
    let controller = Cluster::apps(
        spec,
        status(
            A,
            "False",
            "AccessDenied",
            "can't access 'GitRepository/other/repo', cross-namespace references have been blocked",
        ),
    )
    .with(
        "GitRepository",
        "other/repo",
        json!({ "url": "https://git.example.com/other" }),
        source_status(B, "True", "Succeeded", ""),
    )
    .trace()
    .await;
    assert_eq!(controller.state, DeliveryState::Blocked);
    assert_eq!(value(&controller, DeliveryRevisionRole::Available), None);
    assert_eq!(controller.gaps[0].reason, DeliveryGapReason::Denied);
    assert_eq!(
        controller.blockers[0].inspect.namespace.as_deref(),
        Some("other")
    );
}

#[tokio::test]
async fn a_suspended_kustomization_holds_only_a_known_change() {
    let suspended = |applied| {
        Cluster::apps(
            json!({ "suspend": true }),
            status(applied, "True", "ReconciliationSucceeded", ""),
        )
        .trace()
    };
    let held = suspended(A).await;
    assert_eq!(held.state, DeliveryState::Held);
    assert!(held.blockers[0].intentional);
    let idle = suspended(B).await;
    assert_eq!(idle.state, DeliveryState::Delivered);
    assert_eq!(idle.blockers[0].kind, DeliveryBlockerKind::Suspended);

    // Flux marks a suspended generation observed without reconciling it.
    let mut edited = status(B, "True", "ReconciliationSucceeded", "");
    edited["conditions"][0]["observedGeneration"] = json!(1);
    let edited = Cluster::apps(json!({ "suspend": true }), edited)
        .trace()
        .await;
    assert_eq!(edited.state, DeliveryState::Unverified);
}

#[tokio::test]
async fn a_spec_flux_has_not_reconciled_is_not_delivered() {
    let mut stale = status(B, "True", "ReconciliationSucceeded", "");
    stale["observedGeneration"] = json!(1);
    stale["conditions"][0]["observedGeneration"] = json!(1);
    let controller = Cluster::apps(json!({}), stale).trace().await;
    assert_eq!(controller.state, DeliveryState::Progressing);

    // A failure of the older spec says nothing about the current one.
    let mut failed = status(B, "False", "BuildFailed", "");
    failed["conditions"][0]["observedGeneration"] = json!(1);
    let controller = Cluster::apps(json!({}), failed).trace().await;
    assert_eq!(controller.state, DeliveryState::Progressing);
    assert_eq!(controller.blockers, []);
}

#[tokio::test]
async fn a_failed_health_check_is_a_failed_attempt() {
    let mut failed = status(
        A,
        "False",
        "HealthCheckFailed",
        "Deployment/prod/api not ready",
    );
    failed["lastAttemptedRevision"] = json!(B);
    let controller = Cluster::apps(json!({}), failed).trace().await;
    assert_eq!(controller.state, DeliveryState::Failed);
    assert_eq!(value(&controller, DeliveryRevisionRole::Applied), Some(A));
    assert_eq!(value(&controller, DeliveryRevisionRole::Attempted), Some(B));
    assert_eq!(controller.blockers[0].kind, DeliveryBlockerKind::Reconcile);
}

#[tokio::test]
async fn a_remote_target_shows_no_secret_and_no_local_objects() {
    let read = Cluster::apps(
        json!({ "kubeConfig": { "secretRef": { "name": "edge-kubeconfig" } } }),
        status(B, "True", "ReconciliationSucceeded", ""),
    )
    .query("Kustomization", "flux-system/apps", Some(&deployment()))
    .await;
    assert_eq!(
        read.controller.destination.state,
        DeliveryDestinationState::Unverified
    );
    assert_eq!(read.controller.managed_workloads, []);
    // The same-named local Deployment is not what this Kustomization applied.
    assert_eq!(read.confirmation, DeliveryClaimConfirmation::Unknown);
    let shown = serde_json::to_string(&read.controller).expect("JSON");
    assert!(!shown.contains("edge-kubeconfig"));
}

#[tokio::test]
async fn a_claim_without_a_namespace_is_not_looked_up() {
    let result = read(&ControllerQuery {
        client: &client_with_lists(KINDS, BTreeMap::new()),
        cluster: "prod",
        kind: "Kustomization",
        name: "apps",
        namespace: None,
        uid: None,
        managed: None,
    })
    .await
    .expect("read");
    assert_eq!(
        result.err().map(|gap| gap.reason),
        Some(DeliveryGapReason::NotReported)
    );
}

fn chart_release(status: Value) -> Cluster {
    Cluster::default()
        .with(
            "HelmRepository",
            "charts/stable",
            json!({ "url": "https://charts.example.com" }),
            source_status("sha256:1", "True", "Succeeded", ""),
        )
        .with(
            "HelmChart",
            "charts/shop-web",
            json!({ "chart": "web", "version": "1.x", "sourceRef": { "kind": "HelmRepository", "name": "stable" } }),
            source_status("1.1.0", "True", "ChartPullSucceeded", ""),
        )
        .with(
            "HelmRelease",
            "shop/web",
            json!({ "chart": { "spec": {
                "chart": "web", "version": "1.x",
                "sourceRef": { "kind": "HelmRepository", "name": "stable", "namespace": "charts" },
            } } }),
            status,
        )
}

#[tokio::test]
async fn a_rolled_back_upgrade_keeps_the_older_chart_applied() {
    let controller = chart_release(json!({
        "observedGeneration": 2, "helmChart": "charts/shop-web", "lastAttemptedRevision": "1.1.0",
        "conditions": [
            condition("Ready", "False", "RollbackSucceeded", "rolled back to web.v1"),
            condition("Released", "False", "UpgradeFailed", "deadline exceeded"),
            condition("Remediated", "True", "RollbackSucceeded", "rolled back to web.v1"),
            condition("Stalled", "True", "RetriesExceeded", "Failed to upgrade after 1 attempt(s)"),
        ],
        "history": [
            { "version": 3, "status": "deployed", "chartName": "web", "chartVersion": "1.0.0" },
            { "version": 2, "status": "superseded", "chartName": "web", "chartVersion": "1.1.0" },
            { "version": 1, "status": "superseded", "chartName": "web", "chartVersion": "1.0.0" },
        ],
    }))
    .release()
    .await;
    assert_eq!(controller.state, DeliveryState::Failed);
    let roles = [
        (DeliveryRevisionRole::Configured, "1.x"),
        (DeliveryRevisionRole::Available, "1.1.0"),
        (DeliveryRevisionRole::Attempted, "1.1.0"),
        (DeliveryRevisionRole::Applied, "1.0.0"),
    ];
    for (role, expected) in roles {
        assert_eq!(value(&controller, role), Some(expected), "{role:?}");
    }
    assert_eq!(
        controller.object.api_version.as_deref(),
        Some("helm.toolkit.fluxcd.io/v2beta2")
    );
    let labels: Vec<_> = controller
        .sources
        .iter()
        .map(|source| source.label.as_str())
        .collect();
    assert_eq!(labels, ["web", "https://charts.example.com"]);
    let blocker = &controller.blockers[0];
    assert!(blocker.message.contains("UpgradeFailed: deadline exceeded"));
    assert_eq!(
        fields(blocker),
        [
            "web status.conditions[Released]",
            "web status.conditions[Ready]",
            "web status.conditions[Remediated]",
            "web status.conditions[Stalled]",
        ]
    );
}

#[tokio::test]
async fn an_unreadable_chart_repository_leaves_delivery_unverified() {
    let controller = chart_release(json!({
        "observedGeneration": 2, "helmChart": "charts/shop-web", "lastAttemptedRevision": "1.1.0",
        "conditions": [condition("Ready", "True", "UpgradeSucceeded", "")],
        "history": [{ "version": 1, "status": "deployed", "chartVersion": "1.1.0" }],
        "inventory": { "entries": [] },
    }))
    .denied("HelmRepository", "charts/stable")
    .release()
    .await;
    assert_eq!(controller.state, DeliveryState::Unverified);
    assert_eq!(controller.gaps[0].reason, DeliveryGapReason::Denied);
}

#[tokio::test]
async fn a_failed_first_install_has_no_applied_revision() {
    let controller = chart_release(json!({
        "observedGeneration": 1, "helmChart": "charts/shop-web", "lastAttemptedRevision": "1.1.0",
        "conditions": [condition("Ready", "False", "InstallFailed", "no matches for kind")],
        "history": [{ "version": 1, "status": "failed", "chartVersion": "1.1.0" }],
    }))
    .release()
    .await;
    assert_eq!(controller.state, DeliveryState::Failed);
    assert_eq!(value(&controller, DeliveryRevisionRole::Applied), None);
}

#[tokio::test]
async fn an_oci_chart_is_matched_by_digest() {
    let digest = format!("sha256:0123456789ab{}", "0".repeat(52));
    let release = |deployed: &str| {
        Cluster::default()
            .with(
                "OCIRepository",
                "shop/web",
                json!({ "url": "oci://ghcr.io/acme/web", "ref": { "tag": "1.0.0" } }),
                source_status(&format!("1.0.0@{digest}"), "True", "Succeeded", ""),
            )
            .with(
                "HelmRelease",
                "shop/web",
                json!({ "chartRef": { "kind": "OCIRepository", "name": "web" } }),
                json!({
                    "observedGeneration": 2,
                    "conditions": [condition("Ready", "True", "UpgradeSucceeded", "")],
                    "inventory": { "entries": [{ "id": "shop_web_apps_Deployment", "v": "v1" }] },
                    "history": [{
                        "version": 1, "status": "deployed", "ociDigest": deployed,
                        "chartVersion": format!("1.0.0+{}", &deployed[7..19]),
                    }],
                }),
            )
            .release()
    };
    let same = release(&digest).await;
    assert_eq!(same.state, DeliveryState::Delivered);
    // The same tag was pushed again with other content.
    let other = format!("sha256:{}", "f".repeat(64));
    let moved = release(&other).await;
    assert_ne!(moved.state, DeliveryState::Delivered);
    assert_eq!(
        value(&moved, DeliveryRevisionRole::Applied),
        Some(format!("1.0.0@{other}").as_str())
    );
}
