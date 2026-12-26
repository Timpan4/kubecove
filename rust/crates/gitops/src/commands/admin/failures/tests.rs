use super::read;
use crate::commands::admin::fixture::{
    self, Responses, all_kinds, application, controllers, flux, healthy, restrict, serve,
};
use crate::models::{
    GitOpsAffectedConsumer, GitOpsAffectedState, GitOpsCauseKind, GitOpsFailureGroup,
    GitOpsSharedFailures,
};
use serde_json::{Value, json};

const FLEET: &str = "https://git.example.test/platform/fleet.git";
const DENIED: &str = "Failed to load target state: failed to generate manifest for source 1 of 1: \
    rpc error: code = Unknown desc = failed to list refs: authentication required";

async fn failures(responses: Responses) -> GitOpsSharedFailures {
    read(
        &fixture::client(&all_kinds(), responses),
        "fixture".into(),
        vec!["argocd".into()],
    )
    .await
    .expect("shared failures")
}

fn names(group: &GitOpsFailureGroup) -> Vec<&str> {
    group
        .affected
        .iter()
        .map(|consumer| consumer.object.name.as_str())
        .collect()
}

fn alone(found: &GitOpsSharedFailures) -> Vec<(&str, &str)> {
    found
        .independent
        .iter()
        .map(|failure| (failure.object.name.as_str(), failure.message.as_str()))
        .collect()
}

fn degraded(mut app: Value) -> Value {
    app["status"]["health"]["status"] = json!("Degraded");
    app
}

// Failure mode: one broken repository shows as many failures, or hides a failure of its own.
#[tokio::test]
async fn one_denied_repository_is_one_group_and_other_failures_stay_apart() {
    let mut all = healthy();
    serve(
        &mut all,
        "Application",
        vec![
            application("catalog", FLEET, Some(DENIED)),
            // Another spelling of the same repository, and unhealthy for its own reason.
            degraded(application(
                "ledger",
                "git@git.example.test:platform/fleet.git",
                Some(DENIED),
            )),
            application(
                "manifests",
                FLEET,
                Some(
                    "rpc error: code = Unknown desc = Manifest generation error (cached): \
                     `kustomize build` failed to fetch https://git.example.test/other",
                ),
            ),
            degraded(application(
                "metrics",
                "https://git.example.test/other",
                None,
            )),
            application("healthy", FLEET, None),
        ],
    );
    let found = failures(all).await;
    let [group] = found.groups.as_slice() else {
        panic!("one group, found {:?}", found.groups);
    };
    assert_eq!(group.cause.kind, GitOpsCauseKind::Repository);
    assert_eq!(names(group), ["catalog", "ledger"]);
    assert_eq!(group.hidden, None);
    let alone = alone(&found);
    assert_eq!(alone.len(), 3, "{alone:?}");
    assert_eq!(alone[0], ("ledger", "Health is Degraded."));
    assert_eq!(alone[1].0, "manifests");
    assert_eq!(alone[2], ("metrics", "Health is Degraded."));
    assert!(found.complete, "{:?}", found.read_gaps);
}

// Failure mode: a recovered Application stays in the group, or the group goes while one still fails.
#[tokio::test]
async fn each_application_leaves_the_group_on_its_own() {
    let mut all = healthy();
    serve(
        &mut all,
        "Application",
        vec![
            application("catalog", FLEET, Some(DENIED)),
            application("ledger", FLEET, None),
        ],
    );
    let found = failures(all).await;
    assert_eq!(names(&found.groups[0]), ["catalog"]);

    let mut all = healthy();
    serve(
        &mut all,
        "Application",
        vec![application("catalog", FLEET, None)],
    );
    let found = failures(all).await;
    assert!(found.groups.is_empty() && found.independent.is_empty());
}

// Failure mode: a failure with several repositories is pinned on the wrong one.
#[tokio::test]
async fn an_unnamed_repository_is_not_guessed() {
    let mut app = application("catalog", FLEET, Some(DENIED));
    app["spec"]["sources"] = json!([
        { "repoURL": FLEET, "path": "a" },
        { "repoURL": "https://git.example.test/values", "path": "b" },
    ]);
    let mut named = app.clone();
    named["metadata"]["name"] = json!("named");
    named["status"]["conditions"][0]["message"] =
        json!("failed to list refs of https://git.example.test/values: authentication required");
    let mut all = healthy();
    serve(&mut all, "Application", vec![app, named]);
    let found = failures(all).await;
    assert_eq!(found.groups.len(), 1);
    assert_eq!(
        found.groups[0].cause.label,
        "https://git.example.test/values"
    );
    assert_eq!(names(&found.groups[0]), ["named"]);
    assert_eq!(alone(&found)[0].0, "catalog");
}

// Failure mode: a token in an address or a message reaches the client.
#[tokio::test]
async fn no_credential_of_an_address_is_shown() {
    let mut all = healthy();
    serve(
        &mut all,
        "Application",
        vec![application(
            "catalog",
            "https://bot:hunter2@git.example.test/platform/fleet.git?token=hunter2",
            Some(
                "failed to list refs of https://bot:hunter2@git.example.test/platform/fleet.git: \
                 repository not found",
            ),
        )],
    );
    let found = failures(all).await;
    assert_eq!(found.groups.len(), 1);
    assert!(!serde_json::to_string(&found).unwrap().contains("hunter2"));
}

#[tokio::test]
async fn a_removed_destination_groups_its_applications() {
    let mut app = application(
        "edge",
        FLEET,
        Some("error getting cluster by name \"edge\": there are no clusters with this name: edge"),
    );
    app["spec"]["destination"] = json!({ "name": "edge", "namespace": "edge" });
    let mut all = healthy();
    serve(
        &mut all,
        "Application",
        vec![app, application("catalog", FLEET, None)],
    );
    let found = failures(all).await;
    assert_eq!(found.groups.len(), 1);
    assert_eq!(found.groups[0].cause.kind, GitOpsCauseKind::Destination);
    assert_eq!(found.groups[0].cause.label, "edge");
    assert_eq!(names(&found.groups[0]), ["edge"]);
}

// Failure mode: objects without a report look healthy while their controller is down, or a failure
// that is not the controller's disappears into the group.
#[tokio::test]
async fn a_stopped_controller_holds_its_objects_back() {
    let mut all = healthy();
    controllers(&mut all, Some("repo-server"));
    serve(
        &mut all,
        "Application",
        vec![
            application(
                "catalog",
                FLEET,
                Some("rpc error: code = Unavailable desc = connection error: connection refused"),
            ),
            degraded(application("ledger", FLEET, None)),
        ],
    );
    let found = failures(all).await;
    let [group] = found.groups.as_slice() else {
        panic!("one group, found {:?}", found.groups);
    };
    assert_eq!(group.id, "argo:controller:argocd/repo-server");
    assert!(group.cause.object.is_some());
    let states: Vec<_> = group
        .affected
        .iter()
        .map(|consumer| (consumer.object.name.as_str(), consumer.state))
        .collect();
    assert_eq!(
        states,
        [
            ("catalog", GitOpsAffectedState::Failing),
            ("ledger", GitOpsAffectedState::Waiting),
        ]
    );
    assert_eq!(alone(&found), [("ledger", "Health is Degraded.")]);
}

fn git_source() -> Value {
    json!({ "sourceRef": { "kind": "GitRepository", "name": "platform" } })
}

fn consumer<'a>(group: &'a GitOpsFailureGroup, name: &str) -> &'a GitOpsAffectedConsumer {
    group
        .affected
        .iter()
        .find(|consumer| consumer.object.name == name)
        .unwrap_or_else(|| panic!("{name} is affected"))
}

// Failure mode: a dependent of a dependent is listed as a failure of its own, or an object that
// fails for another reason is blamed on the source.
#[tokio::test]
async fn a_failed_flux_source_reaches_through_dependencies() {
    let depends = |on: &str| {
        let mut spec = git_source();
        spec["dependsOn"] = json!([{ "name": on }]);
        spec
    };
    let waits = Some(("DependencyNotReady", "dependency is not ready"));
    let no_artifact = Some(("ArtifactFailed", "Source artifact not found"));
    let mut suspended = flux("paused", git_source(), no_artifact);
    suspended["spec"]["suspend"] = json!(true);
    let mut all = healthy();
    serve(
        &mut all,
        "GitRepository",
        vec![flux(
            "platform",
            json!({}),
            Some(("GitOperationFailed", "connection refused")),
        )],
    );
    serve(
        &mut all,
        "Kustomization",
        vec![
            // Sorted before what it depends on, so one pass is not enough.
            flux("a-last", depends("b-middle"), waits),
            flux("b-middle", depends("infra"), waits),
            flux("infra", git_source(), no_artifact),
            flux("ready", git_source(), None),
            flux(
                "broken",
                git_source(),
                Some(("BuildFailed", "no such file")),
            ),
            suspended,
        ],
    );
    let found = failures(all).await;
    let [group] = found.groups.as_slice() else {
        panic!("one group, found {:?}", found.groups);
    };
    assert_eq!(group.id, "flux:source:GitRepository/flux-system/platform");
    assert!(group.message.contains("connection refused"));
    assert_eq!(consumer(group, "infra").via, None);
    let via = |name| consumer(group, name).via.as_ref().unwrap().name.as_str();
    assert_eq!(via("b-middle"), "infra");
    assert_eq!(via("a-last"), "b-middle");
    assert_eq!(consumer(group, "ready").state, GitOpsAffectedState::Waiting);
    assert_eq!(
        consumer(group, "broken").state,
        GitOpsAffectedState::Waiting
    );
    assert_eq!(group.affected.len(), 5);
    assert_eq!(alone(&found), [("broken", "BuildFailed: no such file")]);
}

// Failure mode: every chart of a broken Helm repository is its own cause.
#[tokio::test]
async fn charts_fail_with_their_repository() {
    let from = json!({ "sourceRef": { "kind": "HelmRepository", "name": "charts" } });
    let release = |name: &str| {
        let mut release = flux(
            name,
            json!({ "chart": { "spec": from } }),
            Some(("SourceNotReady", "HelmChart is not ready")),
        );
        release["status"]["helmChart"] = json!(format!("flux-system/flux-system-{name}"));
        release
    };
    let chart = |name: &str| {
        flux(
            &format!("flux-system-{name}"),
            from.clone(),
            Some(("FetchFailed", "no repository index")),
        )
    };
    let mut all = healthy();
    serve(
        &mut all,
        "HelmRepository",
        vec![flux(
            "charts",
            json!({}),
            Some(("FetchFailed", "connection refused")),
        )],
    );
    serve(&mut all, "HelmChart", vec![chart("one"), chart("two")]);
    serve(
        &mut all,
        "HelmRelease",
        vec![release("one"), release("two")],
    );
    let found = failures(all).await;
    assert_eq!(found.groups.len(), 1, "{:?}", found.groups);
    assert_eq!(
        found.groups[0].cause.label,
        "HelmRepository flux-system/charts"
    );
    assert_eq!(names(&found.groups[0]), ["one", "two"]);
    assert_eq!(
        found.independent,
        [] as [kubecove_models::GitOpsIndependentFailure; 0]
    );
}

// Failure mode: a denied list looks complete, or an object the user may not read is named.
#[tokio::test]
async fn a_restricted_user_sees_a_gap_and_no_unreadable_name() {
    let mut all = healthy();
    restrict(
        &mut all,
        "Application",
        "argocd",
        vec![application("catalog", FLEET, Some(DENIED))],
    );
    restrict(&mut all, "GitRepository", "argocd", vec![]);
    serve(
        &mut all,
        "Kustomization",
        vec![flux(
            "infra",
            git_source(),
            Some(("ArtifactFailed", "Source artifact not found")),
        )],
    );
    let found = failures(all).await;
    assert!(!found.complete);
    let argo = found
        .groups
        .iter()
        .find(|group| group.id.starts_with("argo"))
        .unwrap();
    assert_eq!(names(argo), ["catalog"]);
    assert_eq!(
        argo.hidden.as_ref().unwrap().message,
        "More consumers may exist in namespaces you may not read."
    );
    // The consumer names its source, which the user may read there. It gets no link.
    let flux = found
        .groups
        .iter()
        .find(|group| group.id.starts_with("flux"))
        .unwrap();
    assert_eq!(flux.cause.object, None);
    assert!(
        flux.message.contains("could not be read"),
        "{}",
        flux.message
    );
    assert_eq!(flux.hidden, None);
}

// Failure mode: an API that does not answer reads as no failure.
#[tokio::test]
async fn an_unavailable_api_is_a_gap() {
    let mut all = healthy();
    all.insert(
        "/apis/argoproj.io/v1alpha1/applications".into(),
        fixture::failed(503, "ServiceUnavailable"),
    );
    let found = failures(all).await;
    assert_eq!(found.groups, [] as [kubecove_models::GitOpsFailureGroup; 0]);
    assert!(!found.complete);
    assert!(
        found
            .read_gaps
            .iter()
            .any(|gap| gap.permission == "list applications.argoproj.io")
    );
}
