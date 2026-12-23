//! Failure modes covered: a consumer missed across a namespace or context, a guess shown as a
//! declared link, a gap read as "no consumers", another branch or an older chart shown as up to
//! date, an endless chain, and a credential in the result.
use super::*;
use crate::models::{
    DeliveryBasis, DeliveryProvider, SourceConsumer, SourceRevisionState as Revision,
};
use kubecove_kube::commands::discovery_fixture::{FixtureKind, client_with_lists};
use serde_json::{Value, json};
use std::collections::BTreeMap;

mod links;
mod releases;

const OLD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const NEW: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

const KINDS: &[(&str, &str, &str, &str)] = &[
    (SOURCES, "v1", "GitRepository", "gitrepositories"),
    (SOURCES, "v1", "OCIRepository", "ocirepositories"),
    (SOURCES, "v1", "HelmRepository", "helmrepositories"),
    (SOURCES, "v1", "HelmChart", "helmcharts"),
    (SOURCES, "v1", "Bucket", "buckets"),
    (SOURCES, "v1", "ExternalArtifact", "externalartifacts"),
    (
        "kustomize.toolkit.fluxcd.io",
        "v1",
        "Kustomization",
        "kustomizations",
    ),
    (
        "helm.toolkit.fluxcd.io",
        "v2",
        "HelmRelease",
        "helmreleases",
    ),
    (
        "source.extensions.fluxcd.io",
        "v1beta1",
        "ArtifactGenerator",
        "artifactgenerators",
    ),
    (ARGO, "v1alpha1", "Application", "applications"),
    (ARGO, "v1alpha1", "ApplicationSet", "applicationsets"),
];

/// Serves its objects by name, in lists across all namespaces and in the list of each namespace.
#[derive(Clone)]
struct Cluster(BTreeMap<String, Value>);

impl Default for Cluster {
    fn default() -> Self {
        let empty = |kind: &(&str, &str, &str, &str)| {
            (
                Self::path(kind.2, None),
                json!({ "metadata": {}, "items": [] }),
            )
        };
        Self(KINDS.iter().map(empty).collect())
    }
}

impl Cluster {
    fn path(kind: &str, namespace: Option<&str>) -> String {
        let (group, version, _, plural) = KINDS.iter().find(|known| known.2 == kind).unwrap();
        let namespace = namespace.map_or_else(String::new, |name| format!("namespaces/{name}/"));
        format!("/apis/{group}/{version}/{namespace}{plural}")
    }

    fn with(self, kind: &str, id: &str, spec: Value, status: Value) -> Self {
        self.owned(kind, id, spec, status, None)
    }

    fn owned(
        mut self,
        kind: &str,
        id: &str,
        spec: Value,
        status: Value,
        set: Option<&str>,
    ) -> Self {
        let (namespace, name) = id.split_once('/').unwrap();
        let (group, version, ..) = KINDS.iter().find(|known| known.2 == kind).unwrap();
        let mut object = json!({
            "apiVersion": format!("{group}/{version}"), "kind": kind,
            "metadata": { "name": name, "namespace": namespace, "uid": format!("uid-{name}") },
            "spec": spec, "status": status,
        });
        if let Some(set) = set {
            object["metadata"]["ownerReferences"] = json!([{
                "apiVersion": "argoproj.io/v1alpha1", "kind": "ApplicationSet", "controller": true,
                "name": set, "uid": format!("uid-{set}"),
            }]);
        }
        let namespaced = Self::path(kind, Some(namespace));
        self.0
            .insert(format!("{namespaced}/{name}"), object.clone());
        for path in [Self::path(kind, None), namespaced] {
            let list = self
                .0
                .entry(path)
                .or_insert_with(|| json!({ "metadata": {}, "items": [] }));
            list["items"].as_array_mut().unwrap().push(object.clone());
        }
        self
    }

    /// Denies the list of `kind`, across all namespaces or in one.
    fn denied(mut self, kind: &str, namespace: Option<&str>) -> Self {
        self.0.insert(
            Self::path(kind, namespace),
            json!({
                "kind": "Status", "apiVersion": "v1", "metadata": {}, "status": "Failure",
                "message": "forbidden", "reason": "Forbidden", "code": 403,
            }),
        );
        self
    }

    fn git(self, id: &str, url: &str, branch: &str, commit: &str) -> Self {
        self.with(
            "GitRepository",
            id,
            json!({ "url": url, "ref": { "branch": branch } }),
            json!({ "artifact": { "revision": format!("{branch}@sha1:{commit}") } }),
        )
    }

    fn kustomization(self, id: &str, source: Value, commit: &str) -> Self {
        self.with(
            "Kustomization",
            id,
            json!({ "sourceRef": source, "path": "./apps" }),
            json!({ "lastAppliedRevision": format!("main@sha1:{commit}") }),
        )
    }

    fn application(self, id: &str, source: Value, commit: &str) -> Self {
        self.with(
            "Application",
            id,
            json!({ "source": source }),
            synced(commit),
        )
    }

    fn client(self) -> ListClient {
        let kinds: Vec<_> = KINDS
            .iter()
            .map(|(group, version, kind, plural)| FixtureKind {
                group,
                version,
                kind,
                plural,
                namespaced: true,
            })
            .collect();
        client_with_lists(&kinds, self.0).into()
    }
}

fn synced(commit: &str) -> Value {
    json!({ "sync": { "status": "Synced", "revision": commit } })
}

fn repo() -> Value {
    json!({ "kind": "GitRepository", "name": "platform", "namespace": "flux-system" })
}

fn platform(commit: &str) -> Cluster {
    Cluster::default().git(
        "flux-system/platform",
        "https://me:s3cret@git.example/acme/platform.git",
        "main",
        commit,
    )
}

/// Looks up `kind` `id` in the context `dev`. The other clusters are permitted contexts. A context
/// without a cluster cannot be reached.
async fn lookup(
    dev: Cluster,
    others: Vec<(&str, Option<Cluster>)>,
    kind: &str,
    id: &str,
) -> SourceConsumers {
    let (namespace, name) = id.split_once('/').unwrap();
    let scope = SourceConsumersScope {
        contexts: std::iter::once("dev")
            .chain(others.iter().map(|(name, _)| *name))
            .map(str::to_string)
            .collect(),
        namespaces: vec!["team-a".into()],
    };
    let mut clients: BTreeMap<String, Option<ListClient>> = others
        .into_iter()
        .map(|(name, cluster)| (name.to_string(), cluster.map(Cluster::client)))
        .collect();
    clients.insert("dev".into(), Some(dev.client()));
    let target = SourceConsumersTarget {
        kind: kind.into(),
        namespace: namespace.into(),
        name: name.into(),
        uid: Some(format!("uid-{name}")),
    };
    validate("dev", &target, &scope).unwrap();
    let connect = |cluster: String| {
        let client = clients[&cluster].clone();
        async move { client.ok_or_else(|| AppError::new("refused", AppErrorKind::Network)) }
    };
    let found = find(connect, "dev", &target, &scope).await.unwrap();
    let text = serde_json::to_string(&found).unwrap();
    assert!(!text.contains("s3cret"), "{text}");
    found
}

fn consumer<'a>(found: &'a SourceConsumers, cluster: &str, name: &str) -> &'a SourceConsumer {
    found
        .consumers
        .iter()
        .find(|consumer| consumer.object.cluster == cluster && consumer.object.name == name)
        .unwrap_or_else(|| panic!("no {cluster}/{name} in {:#?}", found.consumers))
}

fn names(found: &SourceConsumers) -> Vec<&str> {
    found
        .consumers
        .iter()
        .map(|consumer| consumer.object.name.as_str())
        .collect()
}

#[tokio::test]
async fn declared_references_are_found_in_every_namespace() {
    let dev = platform(NEW)
        .kustomization(
            "flux-system/infra",
            json!({ "kind": "GitRepository", "name": "platform" }),
            NEW,
        )
        .kustomization("team-a/shop", repo(), OLD)
        // The same name in its own namespace is another repository.
        .kustomization(
            "team-b/other",
            json!({ "kind": "GitRepository", "name": "platform" }),
            NEW,
        )
        .kustomization(
            "team-b/bucket",
            json!({ "kind": "Bucket", "name": "platform", "namespace": "flux-system" }),
            NEW,
        );
    let found = lookup(dev, vec![], "GitRepository", "flux-system/platform").await;
    assert_eq!(names(&found), ["infra", "shop"]);
    let infra = consumer(&found, "dev", "infra");
    assert_eq!(infra.basis, DeliveryBasis::Declared);
    assert_eq!(infra.links[0].field, "spec.sourceRef");
    assert_eq!(infra.object.uid.as_deref(), Some("uid-infra"));
    assert_eq!(infra.revision_state, Revision::Has);
    let shop = consumer(&found, "dev", "shop");
    assert_eq!(shop.revision_state, Revision::Lacks);
    assert_eq!(
        shop.applied.as_ref().unwrap().value,
        format!("main@sha1:{OLD}")
    );
    assert!(found.complete, "{:?}", found.coverage);
    assert_eq!(
        found.origins[0].label,
        "https://git.example/acme/platform.git"
    );
}

#[tokio::test]
async fn a_chart_chain_is_followed_once_and_only_has_what_its_chart_has() {
    let release = |chart: Option<&str>, version: &str| {
        let mut status = json!({ "history": [
            { "version": 2, "status": "deployed", "chartVersion": version },
        ]});
        if let Some(chart) = chart {
            status["helmChart"] = json!(chart);
        }
        status
    };
    let template = || {
        json!({ "chart": { "spec": { "chart": "web", "sourceRef": {
        "kind": "HelmRepository", "name": "charts", "namespace": "flux-system" } } } })
    };
    let chart = |observed: &str| {
        json!({
            "observedSourceArtifactRevision": format!("sha256:{}", observed.repeat(64)),
            "artifact": { "revision": "1.2.0" },
        })
    };
    let source =
        json!({ "chart": "web", "sourceRef": { "kind": "HelmRepository", "name": "charts" } });
    let dev = Cluster::default()
        .with(
            "HelmRepository",
            "flux-system/charts",
            json!({ "url": "https://charts.example" }),
            json!({ "artifact": { "revision": format!("sha256:{}", "b".repeat(64)) } }),
        )
        .with("HelmChart", "flux-system/a-web", source.clone(), chart("b"))
        .with("HelmChart", "flux-system/b-web", source, chart("a"))
        .with(
            "HelmRelease",
            "team-a/current",
            template(),
            release(Some("flux-system/a-web"), "1.2.0"),
        )
        .with(
            "HelmRelease",
            "team-a/older",
            template(),
            release(Some("flux-system/a-web"), "1.1.0"),
        )
        .with(
            "HelmRelease",
            "team-b/behind",
            template(),
            release(Some("flux-system/b-web"), "1.2.0"),
        )
        // Flux has not generated its chart yet.
        .with("HelmRelease", "team-b/fresh", template(), json!({}));
    let found = lookup(dev, vec![], "HelmRepository", "flux-system/charts").await;
    assert_eq!(
        names(&found),
        ["a-web", "current", "older", "b-web", "behind", "fresh"]
    );
    let current = consumer(&found, "dev", "current");
    assert_eq!((current.depth, current.via.name.as_str()), (2, "a-web"));
    assert_eq!(current.links[0].field, "status.helmChart");
    assert_eq!(current.links[1].field, "spec.chart.spec.sourceRef");
    assert_eq!(current.revision_state, Revision::Has);
    assert_eq!(
        consumer(&found, "dev", "older").revision_state,
        Revision::Lacks
    );
    let behind = consumer(&found, "dev", "behind");
    assert_eq!(behind.revision_state, Revision::Lacks);
    assert!(behind.revision_note.as_ref().unwrap().contains("b-web"));
    let fresh = consumer(&found, "dev", "fresh");
    assert_eq!((fresh.depth, fresh.basis), (1, DeliveryBasis::Declared));
    assert_eq!(fresh.revision_state, Revision::Unknown);
}

#[tokio::test]
async fn a_generated_artifact_is_followed_and_a_loop_ends() {
    let generator = |source: Value| json!({ "sources": [source] });
    let artifact =
        |name: &str| json!({ "sourceRef": { "kind": "ArtifactGenerator", "name": name } });
    let revision = |value: String| json!({ "artifact": { "revision": value } });
    let external = |name: &str| json!({ "kind": "ExternalArtifact", "name": name });
    let mut dev = platform(NEW)
        .with(
            "ArtifactGenerator",
            "flux-system/split",
            generator(repo()),
            json!({}),
        )
        .with(
            "ExternalArtifact",
            "flux-system/part-0",
            artifact("split"),
            revision(format!("main@sha1:{NEW}")),
        )
        .kustomization("flux-system/uses-part", external("part-0"), NEW);
    // Each generator reads the artifact of the one before it, and the last feeds the first.
    for step in 1..4 {
        dev = dev
            .with(
                "ArtifactGenerator",
                &format!("flux-system/gen-{step}"),
                generator(external(&format!("part-{}", step - 1))),
                json!({}),
            )
            .with(
                "ExternalArtifact",
                &format!("flux-system/part-{step}"),
                artifact(&format!("gen-{step}")),
                revision(format!("sha256:{}", "c".repeat(64))),
            );
    }
    let found = lookup(dev, vec![], "GitRepository", "flux-system/platform").await;
    let used = consumer(&found, "dev", "uses-part");
    assert_eq!((used.depth, used.revision_state), (3, Revision::Has));
    assert_eq!(
        consumer(&found, "dev", "split").links[0].field,
        "spec.sources[0]"
    );
    assert_eq!(
        consumer(&found, "dev", "part-1").revision_state,
        Revision::Unknown
    );
    assert_eq!(
        found.consumers.iter().map(|one| one.depth).max(),
        Some(found.depth_limit)
    );
    assert!(!found.complete);
    assert!(
        found.gaps[0].message.contains("5 steps"),
        "{:?}",
        found.gaps
    );
}

#[tokio::test]
async fn the_same_repository_is_inferred_across_providers_and_contexts() {
    let prod = Cluster::default()
        .git("flux-system/mirror", "ssh://git@GIT.example/acme/platform", "main", NEW)
        .kustomization("team-c/web", json!({ "kind": "GitRepository", "name": "mirror", "namespace": "flux-system" }), NEW)
        .application(
            "argocd/shop",
            json!({ "repoURL": "git@git.example:acme/platform.git", "path": "shop", "targetRevision": "main" }),
            NEW,
        )
        .application(
            "argocd/release",
            json!({ "repoURL": "https://git.example/acme/platform", "path": "shop", "targetRevision": "v1" }),
            OLD,
        )
        .application(
            "argocd/fork",
            json!({ "repoURL": "https://git.example/fork/platform", "path": "shop" }),
            NEW,
        );
    let found = lookup(
        platform(NEW),
        vec![("prod", Some(prod))],
        "GitRepository",
        "flux-system/platform",
    )
    .await;
    assert_eq!(names(&found), ["release", "shop", "mirror", "web"]);
    assert!(
        found
            .consumers
            .iter()
            .all(|one| one.basis == DeliveryBasis::Inferred)
    );
    let shop = consumer(&found, "prod", "shop");
    assert_eq!(shop.provider, DeliveryProvider::Argo);
    assert_eq!(
        shop.repository.as_deref(),
        Some("git.example/acme/platform")
    );
    assert_eq!(shop.links[0].field, "spec.source.repoURL");
    // Argo CD writes only the commit.
    assert_eq!(
        (shop.revision_state, shop.differs.as_deref()),
        (Revision::Has, None)
    );
    let release = consumer(&found, "prod", "release");
    assert_eq!(release.revision_state, Revision::Lacks);
    assert_eq!(release.differs.as_deref(), Some("Follows v1, not main."));
    let web = consumer(&found, "prod", "web");
    assert_eq!((web.depth, web.via.name.as_str()), (2, "mirror"));
    assert_eq!(web.links[0].basis, DeliveryBasis::Declared);
    assert!(found.complete);
}

#[tokio::test]
async fn an_unread_context_never_reads_as_no_consumers() {
    let denied = KINDS.iter().fold(Cluster::default(), |cluster, kind| {
        cluster
            .denied(kind.2, None)
            .denied(kind.2, Some("team-a"))
            .denied(kind.2, Some("flux-system"))
    });
    let found = lookup(
        platform(NEW),
        vec![("prod", Some(denied)), ("edge", None)],
        "GitRepository",
        "flux-system/platform",
    )
    .await;
    assert_eq!((found.total, found.complete), (0, false));
    assert!(
        !found.summary.to_lowercase().contains("no consumer"),
        "{}",
        found.summary
    );
    let states: Vec<_> = found
        .coverage
        .iter()
        .map(|one| (one.cluster.as_str(), one.state))
        .collect();
    assert_eq!(
        states,
        [
            ("dev", SourceCoverageState::Complete),
            ("prod", SourceCoverageState::Incomplete),
            ("edge", SourceCoverageState::Incomplete),
        ]
    );
    let gap = &found.coverage[1].gaps;
    assert_eq!((gap.len(), gap[0].reason), (1, DeliveryGapReason::Denied));
    assert!(
        gap[0]
            .message
            .contains("Also denied in flux-system, team-a"),
        "{}",
        gap[0].message
    );
    assert!(
        gap[0].message.contains("Application, "),
        "{}",
        gap[0].message
    );
    assert_eq!(
        found.coverage[2].gaps[0].reason,
        DeliveryGapReason::Unavailable
    );

    let found = lookup(
        platform(NEW),
        vec![],
        "GitRepository",
        "flux-system/platform",
    )
    .await;
    assert_eq!(
        (found.complete, found.summary.as_str()),
        (true, "No consumers in the 1 context read.")
    );
}

#[tokio::test]
async fn a_denied_cluster_list_falls_back_to_the_permitted_namespaces() {
    let dev = platform(NEW)
        .kustomization("team-a/shop", repo(), NEW)
        .kustomization("team-z/hidden", repo(), NEW)
        .denied("Kustomization", None)
        .denied("Kustomization", Some("flux-system"));
    let found = lookup(dev, vec![], "GitRepository", "flux-system/platform").await;
    assert_eq!(names(&found), ["shop"]);
    assert_eq!(
        found.coverage[0].gaps[0].message,
        "dev: Kustomization cannot be listed across all namespaces. Only read in team-a. Also denied in flux-system."
    );
    assert!(
        found.summary.ends_with("there may be more."),
        "{}",
        found.summary
    );
}

#[tokio::test]
async fn a_cut_list_and_a_long_result_say_so() {
    let mut dev = platform(NEW);
    for index in 0..chain::MAX_CONSUMERS {
        dev = dev.kustomization(&format!("team-a/app-{index:03}"), repo(), NEW);
    }
    // The server always has another page.
    dev.0.get_mut(&Cluster::path("HelmRelease", None)).unwrap()["metadata"]["continue"] =
        json!("more");
    // Its one consumer is beyond the limit.
    let prod = Cluster::default().application(
        "argocd/shop",
        json!({ "repoURL": "https://git.example/acme/platform" }),
        NEW,
    );
    let others = vec![("prod", Some(prod))];
    let found = lookup(dev, others, "GitRepository", "flux-system/platform").await;
    assert_eq!((found.total, found.consumers.len()), (201, 200));
    assert!(
        found.summary.starts_with("201 consumers in 2 contexts."),
        "{}",
        found.summary
    );
    assert_eq!(found.gaps[0].reason, DeliveryGapReason::Truncated);
    let gap = &found.coverage[0].gaps[0];
    assert_eq!(gap.reason, DeliveryGapReason::Truncated);
    assert!(
        gap.message
            .starts_with("dev: HelmRelease were cut after 2000"),
        "{}",
        gap.message
    );
    assert!(!found.complete);
}

#[tokio::test]
async fn an_application_finds_who_shares_each_of_its_sources() {
    let source =
        |repo: &str, path: &str| json!({ "repoURL": repo, "path": path, "targetRevision": "main" });
    let dev = Cluster::default()
        .with(
            "Application",
            "argocd/shop",
            json!({ "sources": [
                source("https://git.example/acme/values", "."),
                source("https://git.example/acme/platform", "shop"),
            ]}),
            json!({ "sync": { "status": "OutOfSync", "revisions": [OLD, NEW] } }),
        )
        .application(
            "argocd/nested",
            source("https://git.example/acme/platform.git", "shop/web"),
            NEW,
        )
        .application(
            "argocd/separate",
            source("https://git.example/acme/platform", "docs"),
            NEW,
        )
        .git(
            "flux-system/platform",
            "https://git.example/acme/platform",
            "main",
            OLD,
        )
        .kustomization("flux-system/apps", repo(), OLD);
    let found = lookup(dev, vec![], "Application", "argocd/shop").await;
    assert_eq!(names(&found), ["nested", "separate", "platform", "apps"]);
    assert_eq!(found.origins.len(), 2);
    let nested = consumer(&found, "dev", "nested");
    assert_eq!(
        (nested.revision_state, nested.differs.as_deref()),
        (Revision::Has, None)
    );
    assert_eq!(
        consumer(&found, "dev", "separate").differs.as_deref(),
        Some("Reads path docs, not shop.")
    );
    let apps = consumer(&found, "dev", "apps");
    assert_eq!(apps.revision_state, Revision::Lacks);
    assert_eq!(
        apps.differs.as_deref(),
        Some("Reads path ./apps, not shop.")
    );
}

#[tokio::test]
async fn an_application_set_is_linked_to_what_it_generates() {
    let git = json!({ "repoURL": "https://git.example/acme/platform", "path": "{{path}}", "targetRevision": "main" });
    let templated = json!({ "repoURL": "{{repo}}", "path": "app" });
    let clusters = || {
        platform(NEW)
            .with(
                "ApplicationSet",
                "argocd/tenants",
                json!({
                    "generators": [{ "matrix": { "generators": [
                        { "clusters": {} },
                        { "git": { "repoURL": "https://git.example/acme/platform.git", "revision": "main" } },
                    ]}}],
                    "template": { "spec": { "source": templated } },
                }),
                json!({}),
            )
            .with("ApplicationSet", "argocd/lists", json!({ "template": { "spec": { "source": templated } } }), json!({}))
            .owned("Application", "argocd/tenant-a", json!({ "source": git }), synced(NEW), Some("lists"))
            .owned("Application", "argocd/tenant-b", json!({ "source": { "repoURL": "https://git.example/other" } }), synced(NEW), Some("lists"))
    };
    let found = lookup(clusters(), vec![], "GitRepository", "flux-system/platform").await;
    assert_eq!(names(&found), ["tenant-a", "tenants", "lists"]);
    let app = consumer(&found, "dev", "tenant-a");
    assert_eq!(
        app.generated_by.as_ref().unwrap().uid.as_deref(),
        Some("uid-lists")
    );
    assert_eq!(
        consumer(&found, "dev", "tenants").links[0].field,
        "spec.generators[0].matrix.generators[1].git.repoURL"
    );
    let lists = consumer(&found, "dev", "lists");
    assert_eq!(lists.basis, DeliveryBasis::LiveObservation);
    assert_eq!(lists.links[0].object.name, "tenant-a");
    assert_eq!(lists.revision_state, Revision::Unknown);

    // Opened itself, its template names no address, but it still owns both Applications.
    let found = lookup(
        clusters(),
        vec![("prod", None)],
        "ApplicationSet",
        "argocd/lists",
    )
    .await;
    assert_eq!(names(&found), ["tenant-a", "tenant-b"]);
    assert_eq!(
        found.coverage[1].gaps[0].reason,
        DeliveryGapReason::NotReported
    );

    // Reading the set by name is enough to know its UID.
    let unlisted = ["argocd", "team-a"].iter().fold(
        clusters().denied("ApplicationSet", None),
        |cluster, namespace| cluster.denied("ApplicationSet", Some(namespace)),
    );
    let found = lookup(unlisted, vec![], "ApplicationSet", "argocd/lists").await;
    assert_eq!(names(&found), ["tenant-a", "tenant-b"]);
}

#[tokio::test]
async fn a_source_that_was_replaced_or_is_gone_is_not_guessed_at() {
    let mut dev = platform(NEW).kustomization("flux-system/infra", repo(), NEW);
    let path = format!(
        "{}/platform",
        Cluster::path("GitRepository", Some("flux-system"))
    );
    dev.0.get_mut(&path).unwrap()["metadata"]["uid"] = json!("another");
    let found = lookup(dev.clone(), vec![], "GitRepository", "flux-system/platform").await;
    assert_eq!(
        (found.identity, found.total, found.complete),
        (DeliveryIdentity::Replaced, 0, false)
    );

    dev.0.remove(&path);
    let found = lookup(
        dev,
        vec![("prod", None)],
        "GitRepository",
        "flux-system/platform",
    )
    .await;
    assert_eq!(
        (found.identity, found.complete),
        (DeliveryIdentity::Missing, false)
    );
    // The reference to it is still a fact.
    assert_eq!(
        consumer(&found, "dev", "infra").revision_state,
        Revision::Unknown
    );
    assert!(
        found.coverage[1].gaps[0]
            .message
            .starts_with("prod was not searched")
    );
}

#[test]
fn only_known_sources_are_looked_up() {
    let target = |kind: &str| SourceConsumersTarget {
        kind: kind.into(),
        namespace: "flux-system".into(),
        name: "platform".into(),
        uid: None,
    };
    let scope = SourceConsumersScope::default();
    assert!(validate("dev", &target("Kustomization"), &scope).is_err());
    assert!(validate("", &target("Bucket"), &scope).is_err());
    let blank = SourceConsumersScope {
        contexts: vec![" ".into()],
        ..scope
    };
    assert!(validate("dev", &target("Bucket"), &blank).is_err());
}
