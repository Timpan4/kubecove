//! Failure modes covered: a copy shown as newer than what it copies, a link followed through a
//! detour, a report on an earlier spec shown as current, and a token in a short address.
use super::*;

#[tokio::test]
async fn a_generated_copy_of_an_older_revision_does_not_have_the_newer_one() {
    let external = json!({ "kind": "ExternalArtifact", "name": "part" });
    let prod = Cluster::default()
        .git(
            "flux-system/platform",
            "https://git.example/acme/platform",
            "main",
            OLD,
        )
        .with(
            "ArtifactGenerator",
            "flux-system/split",
            json!({ "sources": [repo()] }),
            json!({}),
        )
        .with(
            "ExternalArtifact",
            "flux-system/part",
            json!({ "sourceRef": { "kind": "ArtifactGenerator", "name": "split" } }),
            json!({ "artifact": { "revision": format!("main@sha1:{OLD}") } }),
        )
        .kustomization("flux-system/uses-part", external, OLD);
    let others = vec![("prod", Some(prod))];
    let found = lookup(
        platform(NEW),
        others,
        "GitRepository",
        "flux-system/platform",
    )
    .await;
    let state = |name| consumer(&found, "prod", name).revision_state;
    assert_eq!(state("platform"), Revision::Lacks);
    assert_eq!(state("split"), Revision::Unknown);
    assert_eq!(state("part"), Revision::Lacks);
    assert_eq!(state("uses-part"), Revision::Lacks);
}

fn including(
    url: &str,
    names: &[&str],
    generations: (i64, i64),
    included: &[&str],
) -> (Value, Value) {
    let include: Vec<_> = names
        .iter()
        .map(|name| json!({ "repository": { "name": name } }))
        .collect();
    let artifacts: Vec<_> = included
        .iter()
        .map(|commit| json!({ "revision": format!("main@sha1:{commit}") }))
        .collect();
    (
        json!({ "url": url, "ref": { "branch": "main" }, "include": include, "generation": generations.0 }),
        json!({
            "artifact": { "revision": format!("main@sha1:{NEW}") },
            "includedArtifacts": artifacts, "observedGeneration": generations.1,
        }),
    )
}

impl Cluster {
    /// A `GitRepository` at `generations.0`, reconciled at `generations.1`.
    fn include(
        self,
        id: &str,
        url: &str,
        names: &[&str],
        generations: (i64, i64),
        included: &[&str],
    ) -> Self {
        let (spec, status) = including(url, names, generations, included);
        self.with("GitRepository", id, spec, status).generations()
    }

    /// Moves the `generation` a test wrote in a spec to the metadata.
    pub(super) fn generations(mut self) -> Self {
        for value in self.0.values_mut() {
            let objects = match value.get_mut("items") {
                Some(items) => items.as_array_mut().unwrap().iter_mut().collect(),
                None => vec![value],
            };
            for object in objects {
                if let Some(generation) = object.pointer("/spec/generation").cloned() {
                    object["metadata"]["generation"] = generation;
                }
            }
        }
        self
    }
}

#[tokio::test]
async fn an_included_repository_is_linked_directly_and_by_what_it_reports_now() {
    let dev = platform(NEW)
        .include(
            "flux-system/b",
            "https://git.example/b",
            &["platform"],
            (1, 1),
            &[OLD],
        )
        .include(
            "flux-system/c",
            "https://git.example/c",
            &["b", "platform"],
            (1, 1),
            &[NEW, NEW],
        )
        // It included another repository until its spec changed.
        .include(
            "flux-system/changed",
            "https://git.example/d",
            &["platform"],
            (2, 1),
            &[OLD],
        );
    let found = lookup(dev.clone(), vec![], "GitRepository", "flux-system/platform").await;
    let at = |name| {
        let one = consumer(&found, "dev", name);
        (one.depth, one.revision_state)
    };
    assert_eq!(at("b"), (1, Revision::Lacks));
    assert_eq!(at("c"), (1, Revision::Has));
    assert_eq!(at("changed"), (1, Revision::Unknown));

    // Its address is unknown now, but the names still refer to it.
    let mut gone = dev;
    let path = Cluster::path("GitRepository", Some("flux-system"));
    gone.0.remove(&format!("{path}/platform"));
    let found = lookup(gone, vec![], "GitRepository", "flux-system/platform").await;
    assert_eq!(consumer(&found, "dev", "b").depth, 1);
}

#[tokio::test]
async fn an_equal_address_is_a_direct_match_also_when_another_match_includes_it() {
    let url = "https://git.example/acme/platform";
    let prod = Cluster::default()
        .include("flux-system/a", url, &[], (1, 1), &[])
        .include("flux-system/b", url, &["a"], (1, 1), &[OLD])
        .kustomization(
            "flux-system/web",
            json!({ "kind": "GitRepository", "name": "b" }),
            NEW,
        );
    let others = vec![("prod", Some(prod))];
    let found = lookup(
        platform(NEW),
        others,
        "GitRepository",
        "flux-system/platform",
    )
    .await;
    let b = consumer(&found, "prod", "b");
    assert_eq!((b.depth, b.revision_state), (1, Revision::Has));
    assert_eq!(consumer(&found, "prod", "web").depth, 2);
}

#[tokio::test]
async fn a_token_in_a_short_address_is_never_shown() {
    let source = json!({ "repoURL": "git@git.example:acme/platform?token=s3cret", "path": "shop" });
    let password = "me:s3cret@git.example:acme/platform";
    let dev = Cluster::default()
        .application("argocd/shop", source.clone(), NEW)
        .application("argocd/other", source.clone(), NEW)
        .application("argocd/login", json!({ "repoURL": password }), NEW)
        .with(
            "ApplicationSet",
            "argocd/sets",
            json!({
                "generators": [{ "git": { "repoURL": "git@git.example:acme/{{x}}?token=s3cret" } }],
                "template": { "spec": { "sourceHydrator": { "drySource": source, "syncSource": {} } } },
            }),
            json!({}),
        );
    // `lookup` checks every answer for the token.
    let found = lookup(dev.clone(), vec![], "Application", "argocd/shop").await;
    assert_eq!(found.origins[0].label, "git@git.example:acme/platform");
    let found = lookup(dev.clone(), vec![], "Application", "argocd/login").await;
    assert_eq!(found.origins[0].label, "git.example:acme/platform");
    let found = lookup(dev, vec![], "ApplicationSet", "argocd/sets").await;
    assert!(found.origins.len() > 1);
}

const PLATFORM: &str = "https://git.example/acme/platform";
const RETIRED: &str = "https://git.example/acme/retired";

#[tokio::test]
async fn an_application_reports_nothing_about_a_source_it_did_not_have_yet() {
    let at = |repo: &str| json!({ "repoURL": repo, "path": "shop", "targetRevision": "main" });
    let app = |cluster: Cluster, name: &str, compared: Value, deployed: Value| {
        cluster.with(
            "Application",
            &format!("argocd/{name}"),
            json!({ "source": at(PLATFORM) }),
            json!({ "sync": compared, "history": [deployed] }),
        )
    };
    let compared = |status: &str, repo: &str, commit: &str| json!({ "status": status, "revision": commit, "comparedTo": { "source": at(repo) } });
    let deployed = |repo: &str| json!({ "id": 1, "revision": OLD, "source": at(repo) });
    let mut dev = platform(NEW);
    for (name, compared, deployed) in [
        (
            "same",
            compared("OutOfSync", PLATFORM, NEW),
            deployed(PLATFORM),
        ),
        // It switched to this repository and has not synced since.
        (
            "deployed",
            compared("OutOfSync", PLATFORM, NEW),
            deployed(RETIRED),
        ),
        // Argo CD has not compared the new source yet.
        (
            "compared",
            compared("Synced", RETIRED, NEW),
            deployed(RETIRED),
        ),
        // It had two sources until now.
        (
            "several",
            json!({ "status": "Synced", "revisions": [NEW, OLD] }),
            json!({ "id": 1, "revisions": [NEW, OLD] }),
        ),
    ] {
        dev = app(dev, name, compared, deployed);
    }
    let found = lookup(dev, vec![], "GitRepository", "flux-system/platform").await;
    assert_eq!(
        consumer(&found, "dev", "same").revision_state,
        Revision::Lacks
    );
    for name in ["deployed", "compared", "several"] {
        let one = consumer(&found, "dev", name);
        assert_eq!(
            (one.revision_state, &one.applied),
            (Revision::Unknown, &None),
            "{name}"
        );
    }
}

#[tokio::test]
async fn a_flux_report_on_an_earlier_spec_is_not_of_the_source_it_names_now() {
    let kustomization = |suspend: bool, observed: i64, ready: i64| {
        (
            json!({ "sourceRef": repo(), "suspend": suspend, "generation": 3 }),
            json!({
                "lastAppliedRevision": format!("main@sha1:{OLD}"), "observedGeneration": observed,
                "conditions": [{ "type": "Ready", "status": "True", "observedGeneration": ready }],
            }),
        )
    };
    let mut dev = platform(NEW);
    for (name, (spec, status)) in [
        ("current", kustomization(false, 3, 3)),
        ("behind", kustomization(false, 2, 2)),
        // Flux marks a suspended object observed without reconciling it.
        ("suspended", kustomization(true, 3, 2)),
    ] {
        dev = dev.with(
            "Kustomization",
            &format!("flux-system/{name}"),
            spec,
            status,
        );
    }
    dev = dev
        .with(
            "HelmRelease",
            "flux-system/release",
            json!({ "chartRef": repo(), "generation": 2 }),
            json!({ "observedGeneration": 1, "history": [{ "version": 1, "status": "deployed", "chartVersion": "1.0.0" }] }),
        )
        .with(
            "HelmChart",
            "flux-system/chart",
            json!({ "sourceRef": repo(), "generation": 2 }),
            json!({ "observedGeneration": 1, "observedSourceArtifactRevision": format!("main@sha1:{OLD}") }),
        )
        // Its artifact is still from the address it had before.
        .include("flux-system/moved", PLATFORM, &[], (2, 1), &[])
        .generations();
    let found = lookup(dev, vec![], "GitRepository", "flux-system/platform").await;
    assert_eq!(
        consumer(&found, "dev", "current").revision_state,
        Revision::Lacks
    );
    // What a suspended one shows is in `releases`.
    assert_eq!(
        consumer(&found, "dev", "suspended").revision_state,
        Revision::Unknown
    );
    for name in ["behind", "release", "chart", "moved"] {
        let one = consumer(&found, "dev", name);
        assert_eq!(
            (one.revision_state, &one.applied),
            (Revision::Unknown, &None),
            "{name}"
        );
    }
}

#[tokio::test]
async fn a_version_of_one_chart_says_nothing_about_another() {
    let chart = |name: &str| json!({ "repoURL": "registry.example", "chart": name, "targetRevision": "1.0.0" });
    let dev = Cluster::default()
        .application("argocd/web", chart("team/web"), "1.0.0")
        .application("argocd/worker", chart("team/worker"), "1.0.0")
        .with(
            "Application",
            "argocd/both",
            json!({ "sources": [chart("team/worker"), chart("team/web")] }),
            json!({ "sync": { "status": "Synced", "revisions": ["1.0.0", "1.0.0"] } }),
        );
    // The same chart in another context, from a registry without a path.
    let prod = Cluster::default().application("argocd/web", chart("team/web"), "1.0.0");
    let others = vec![("prod", Some(prod))];
    let found = lookup(dev, others, "Application", "argocd/web").await;
    assert_eq!(
        consumer(&found, "prod", "web").revision_state,
        Revision::Has
    );
    assert_eq!(
        consumer(&found, "dev", "both").revision_state,
        Revision::Has
    );
    let worker = consumer(&found, "dev", "worker");
    assert_eq!(worker.revision_state, Revision::Unknown);
    assert_eq!(
        worker.differs.as_deref(),
        Some("Uses chart team/worker, not team/web.")
    );
}
