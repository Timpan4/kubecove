//! Failure modes covered: an unusable service account or missing input that reads as fine, an
//! exact patch without a render, a consumer that is left out or joins after the review, a step
//! that starts before its source, and a deletion that takes more or less with it than it says.
use super::super::live::Reader;
use super::super::{Prepared, RetireWrite, prepare};
use crate::models::{
    DefinitionBasis, DefinitionIntent, DefinitionIssueSeverity, DefinitionPartialKind,
    DefinitionPreview, DefinitionRelation, DefinitionRequest, DefinitionRetirementMode as Mode,
    DefinitionRouteKind, PlanInputFile, PlanObjectRef, PlanSelectedObject,
};
use kubecove_kube::commands::discovery_fixture::{FixtureKind, client_with_lists};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const OLD: &str = "main@sha1:1111";
const SECRET: &str = "aHVudGVyMg==";

const KINDS: &[FixtureKind] = &[
    kind("", "v1", "ConfigMap", "configmaps"),
    kind(
        "source.toolkit.fluxcd.io",
        "v1",
        "GitRepository",
        "gitrepositories",
    ),
    kind(
        "source.toolkit.fluxcd.io",
        "v1",
        "HelmRepository",
        "helmrepositories",
    ),
    kind("source.toolkit.fluxcd.io", "v1", "HelmChart", "helmcharts"),
    kind(
        "kustomize.toolkit.fluxcd.io",
        "v1",
        "Kustomization",
        "kustomizations",
    ),
    kind(
        "helm.toolkit.fluxcd.io",
        "v2",
        "HelmRelease",
        "helmreleases",
    ),
];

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

/// API path of a kind, for the whole cluster or for the namespace `apps`.
fn list_path(name: &str, namespaced: bool) -> String {
    let inside = if namespaced { "/namespaces/apps" } else { "" };
    match name {
        "Secret" => return format!("/api/v1{inside}/secrets"),
        "ServiceAccount" => return format!("/api/v1{inside}/serviceaccounts"),
        _ => {}
    }
    let known = KINDS.iter().find(|known| known.kind == name).unwrap();
    let root = if known.group.is_empty() {
        "/api/v1".to_owned()
    } else {
        format!("/apis/{}/{}", known.group, known.version)
    };
    format!("{root}{inside}/{}", known.plural)
}

fn path_of(object: &Value) -> String {
    let list = list_path(object["kind"].as_str().unwrap(), true);
    format!("{list}/{}", object["metadata"]["name"].as_str().unwrap())
}

fn denied() -> Value {
    json!({ "kind": "Status", "apiVersion": "v1", "status": "Failure", "code": 403, "reason": "Forbidden", "message": "denied" })
}

fn list(items: &[&Value]) -> Value {
    json!({ "kind": "List", "apiVersion": "v1", "metadata": { "resourceVersion": "9" }, "items": items })
}

/// The answers of a cluster with these objects, by path. Every object is in `apps`.
fn answers(objects: &[Value]) -> BTreeMap<String, Value> {
    let mut answers = BTreeMap::new();
    for known in KINDS {
        let items: Vec<&Value> = objects
            .iter()
            .filter(|object| object["kind"] == known.kind)
            .collect();
        for namespaced in [false, true] {
            answers.insert(list_path(known.kind, namespaced), list(&items));
        }
    }
    let controllers = [
        ("kustomize-controller", "v1.7.0"),
        ("helm-controller", "v1.4.0"),
    ]
    .map(|(name, version)| {
        json!({
            "apiVersion": "apps/v1", "kind": "Deployment",
            "metadata": { "name": name, "namespace": "flux-system", "labels": {
                "app.kubernetes.io/part-of": "flux", "app.kubernetes.io/component": name,
            } },
            "spec": {
                "selector": {},
                "template": { "spec": { "containers": [
                    { "name": "manager", "image": format!("ghcr.io/fluxcd/{name}:{version}") },
                ] } },
            },
        })
    });
    answers.insert(
        "/apis/apps/v1/deployments".into(),
        list(&controllers.iter().collect::<Vec<_>>()),
    );
    for object in objects {
        answers.insert(path_of(object), object.clone());
    }
    answers
}

async fn prepared(answers: BTreeMap<String, Value>, intent: DefinitionIntent) -> Prepared {
    let reader = Reader {
        client: client_with_lists(KINDS, answers),
    };
    let request = DefinitionRequest {
        cluster_context: "dev".into(),
        intent,
        argo_connection_id: None,
        workspace_id: None,
        kubeconfig_env_var: None,
    };
    Box::pin(prepare(&reader, None, &request)).await.unwrap()
}

/// Previews `drafts` as changes of what `answers` holds.
async fn change(answers: BTreeMap<String, Value>, drafts: &[Value]) -> DefinitionPreview {
    let files = drafts
        .iter()
        .enumerate()
        .map(|(index, draft)| PlanInputFile {
            path: format!("{index}.yaml"),
            content: draft.to_string(),
        })
        .collect();
    prepared(answers, DefinitionIntent::Change { files })
        .await
        .preview
}

async fn retire(objects: &[Value], mode: Mode) -> Prepared {
    let live = &objects[0];
    let target = PlanSelectedObject {
        object: PlanObjectRef {
            api_version: live["apiVersion"].as_str().unwrap().into(),
            kind: live["kind"].as_str().unwrap().into(),
            namespace: Some("apps".into()),
            name: live["metadata"]["name"].as_str().unwrap().into(),
        },
        uid: live["metadata"]["uid"].as_str().unwrap().into(),
    };
    prepared(answers(objects), DefinitionIntent::Retire { target, mode }).await
}

fn object(kind: &str, name: &str, spec: &Value) -> Value {
    let api_version = KINDS
        .iter()
        .find(|known| known.kind == kind && !known.group.is_empty())
        .map_or_else(
            || "v1".to_owned(),
            |known| format!("{}/{}", known.group, known.version),
        );
    json!({
        "apiVersion": api_version, "kind": kind,
        "metadata": {
            "name": name, "namespace": "apps", "uid": format!("{kind}-{name}"),
            "resourceVersion": "5", "generation": 1,
        },
        "spec": spec,
    })
}

/// Ready with its current definition.
fn ready(mut object: Value, status: &Value) -> Value {
    object["status"] = status.clone();
    object["status"]["observedGeneration"] = json!(1);
    object["status"]["conditions"] = json!([{ "type": "Ready", "status": "True" }]);
    object
}

fn repository(url: &str) -> Value {
    let spec = json!({ "interval": "1m", "url": url, "ref": { "branch": "main" } });
    ready(
        object("GitRepository", "shop", &spec),
        &json!({ "artifact": { "revision": OLD, "digest": "sha256:aaaa" } }),
    )
}

fn kustomization(name: &str, more: &Value) -> Value {
    let mut spec = json!({
        "interval": "10m", "prune": true, "path": "./deploy",
        "sourceRef": { "kind": "GitRepository", "name": "shop" },
    });
    for (key, value) in more.as_object().unwrap() {
        spec[key] = value.clone();
    }
    let mut live = ready(
        object("Kustomization", name, &spec),
        &json!({ "lastAppliedRevision": OLD }),
    );
    live["metadata"]["finalizers"] = json!(["finalizers.fluxcd.io"]);
    live
}

fn release(version: &str, more: &Value) -> Value {
    let mut spec = json!({
        "interval": "10m",
        "chart": { "spec": {
            "chart": "web", "version": version,
            "sourceRef": { "kind": "HelmRepository", "name": "charts" },
        } },
    });
    for (key, value) in more.as_object().unwrap() {
        spec[key] = value.clone();
    }
    let mut live = ready(
        object("HelmRelease", "web", &spec),
        &json!({ "helmChart": "apps/apps-web" }),
    );
    live["metadata"]["finalizers"] = json!(["finalizers.fluxcd.io"]);
    live
}

/// A repository with charts and the chart that Flux generated for [`release`].
fn charts() -> [Value; 2] {
    let artifact = json!({ "artifact": { "revision": "1.2.3", "digest": "sha256:cccc" } });
    let repository = json!({ "interval": "1h", "url": "https://charts.example.com" });
    let chart = json!({
        "interval": "1h", "chart": "web",
        "sourceRef": { "kind": "HelmRepository", "name": "charts" },
    });
    [
        ready(object("HelmRepository", "charts", &repository), &artifact),
        ready(object("HelmChart", "apps-web", &chart), &artifact),
    ]
}

/// The draft of a live object with another value at `pointer`, which has to exist.
fn edited(live: &Value, pointer: &str, value: Value) -> Value {
    let mut draft = live.clone();
    draft.as_object_mut().unwrap().remove("status");
    *draft.pointer_mut(pointer).unwrap() = value;
    draft
}

fn errors(preview: &DefinitionPreview) -> String {
    preview
        .issues
        .iter()
        .filter(|issue| issue.severity == DefinitionIssueSeverity::Error)
        .map(|issue| issue.message.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Messages of one kind, joined.
fn partial(preview: &DefinitionPreview, kind: DefinitionPartialKind) -> String {
    preview
        .partial
        .iter()
        .filter(|partial| partial.kind == kind)
        .map(|partial| partial.message.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

fn input<'a>(preview: &'a DefinitionPreview, label: &str) -> &'a str {
    let found = preview.inputs.iter().find(|input| input.label == label);
    &found.unwrap_or_else(|| panic!("no input {label}")).value
}

/// Lines such as `Changed Kustomization web`, for every target but the definitions.
fn effects(preview: &DefinitionPreview) -> Vec<String> {
    preview
        .targets
        .iter()
        .filter(|target| target.relation != DefinitionRelation::Definition)
        .map(|target| {
            format!(
                "{:?} {} {}",
                target.effect, target.object.kind, target.object.name
            )
        })
        .collect()
}

fn assert_withheld(preview: &DefinitionPreview) {
    let rendered: Vec<_> = preview
        .differences
        .iter()
        .filter(|difference| difference.withheld_reason.is_some())
        .collect();
    assert_ne!(rendered, [] as [&kubecove_models::DefinitionDifference; 0]);
    for difference in rendered {
        assert_eq!(difference.basis, DefinitionBasis::LocalRender);
        assert!(difference.before_yaml.is_none() && difference.after_yaml.is_none());
    }
}

#[tokio::test]
async fn a_service_account_that_is_denied_or_missing_rules_out_a_direct_change() {
    let live = kustomization("web", &json!({ "serviceAccountName": "deployer" }));
    let draft = edited(&live, "/spec/path", json!("./next"));
    let objects = [live, repository("https://git.example.com/shop")];
    let account = object("ServiceAccount", "deployer", &json!({}));

    let mut cluster = answers(&objects);
    cluster.insert(path_of(&account), denied());
    let preview = change(cluster.clone(), std::slice::from_ref(&draft)).await;
    assert_eq!(errors(&preview), "");
    assert!(
        partial(&preview, DefinitionPartialKind::Unreadable)
            .contains("ServiceAccount apps/deployer: you have no permission to read it.")
    );
    assert_eq!(
        preview.direct_blocked_reason.as_deref(),
        Some(
            "ServiceAccount apps/deployer could not be checked, so this change can only be exported."
        )
    );
    assert_ne!(preview.files, [] as [kubecove_models::PlanInputFile; 0]);

    cluster.remove(&path_of(&account));
    let preview = change(cluster.clone(), std::slice::from_ref(&draft)).await;
    assert!(errors(&preview).contains("ServiceAccount apps/deployer does not exist"));
    assert!(preview.direct_blocked_reason.is_some());

    cluster.insert(path_of(&account), account);
    let preview = change(cluster, &[draft]).await;
    assert_eq!(errors(&preview), "");
    assert_eq!(preview.direct_blocked_reason, None);
}

#[tokio::test]
async fn a_missing_substitution_is_partial_and_withholds_the_patch() {
    let live = kustomization(
        "web",
        &json!({ "postBuild": {
            "substitute": { "REGION": "north" },
            "substituteFrom": [{ "kind": "ConfigMap", "name": "settings" }],
        } }),
    );
    let mut settings = object("ConfigMap", "settings", &json!(null));
    settings["data"] = json!({ "TIER": "gold" });
    let source = repository("https://git.example.com/shop");

    let draft = edited(&live, "/spec/path", json!("./next"));
    let preview = change(answers(&[live.clone(), source.clone()]), &[draft]).await;
    assert!(errors(&preview).contains("ConfigMap apps/settings does not exist"));
    let missing = partial(&preview, DefinitionPartialKind::MissingSubstitution);
    assert!(
        missing.contains("its substitutions are missing"),
        "{missing}"
    );
    assert_withheld(&preview);

    // Both variables lose their value: one inline, one from the ConfigMap.
    let draft = edited(&live, "/spec/postBuild", json!({ "substitute": {} }));
    let preview = change(answers(&[live, source, settings]), &[draft]).await;
    assert_eq!(errors(&preview), "");
    let missing = partial(&preview, DefinitionPartialKind::MissingSubstitution);
    assert!(missing.contains("no value for REGION, TIER"), "{missing}");
    assert_withheld(&preview);
}

#[tokio::test]
async fn undeclared_chart_inputs_are_named_without_their_values() {
    let live = release(
        "1.x",
        &json!({ "valuesFrom": [
            { "kind": "Secret", "name": "web-values" },
            { "kind": "ConfigMap", "name": "web-settings", "valuesKey": "prod.yaml" },
        ] }),
    );
    let mut secret = object("Secret", "web-values", &json!(null));
    secret["data"] = json!({ "values.yaml": SECRET });
    let mut settings = object("ConfigMap", "web-settings", &json!(null));
    settings["data"] = json!({ "values.yaml": "replicas: 7411" });
    let [repository, chart] = charts();
    let draft = edited(&live, "/spec/interval", json!("5m"));
    let objects = [live, repository, chart, secret, settings];
    let preview = change(answers(&objects), &[draft]).await;
    // Only the timing changes, so nothing is compared.
    assert_eq!(
        partial(&preview, DefinitionPartialKind::UndeclaredChartInput),
        ""
    );

    let draft = edited(&objects[0], "/spec/chart/spec/version", json!("2.x"));
    let preview = change(answers(&objects), &[draft]).await;
    let undeclared = partial(&preview, DefinitionPartialKind::UndeclaredChartInput);
    assert!(
        undeclared.contains("more than one chart version (2.x)"),
        "{undeclared}"
    );
    assert!(undeclared.contains("ConfigMap apps/web-settings has no key prod.yaml."));
    let hidden = partial(&preview, DefinitionPartialKind::InaccessibleValues);
    assert!(hidden.contains("The values in Secret apps/web-values are not read."));
    assert_eq!(
        input(&preview, "HelmRelease apps/web artifact"),
        "Not fetched yet"
    );
    assert_eq!(input(&preview, "Renderer helm-controller"), "v1.4.0");
    assert_withheld(&preview);
    let sent = serde_json::to_string(&preview).unwrap();
    assert!(!sent.contains(SECRET) && !sent.contains("7411"));
}

#[tokio::test]
async fn a_changed_consumer_set_is_another_target_set() {
    let source = repository("https://git.example.com/shop");
    let draft = edited(&source, "/spec/url", json!("https://git.example.com/store"));
    let dependent = kustomization(
        "jobs",
        &json!({
            "sourceRef": { "kind": "GitRepository", "name": "other" },
            "dependsOn": [{ "name": "web" }],
        }),
    );
    let mut objects = vec![source, kustomization("web", &json!({})), dependent];
    let reviewed = change(answers(&objects), std::slice::from_ref(&draft)).await;
    assert_eq!(
        effects(&reviewed),
        ["Changed Kustomization web", "Unchanged Kustomization jobs"]
    );
    assert!(reviewed.targets_complete);

    let again = change(answers(&objects), std::slice::from_ref(&draft)).await;
    assert_eq!(again.target_digest, reviewed.target_digest);

    objects[1]["spec"]["path"] = json!("./elsewhere");
    let moved = change(answers(&objects), std::slice::from_ref(&draft)).await;
    assert_ne!(moved.target_digest, reviewed.target_digest);

    objects[1]["spec"]["path"] = json!("./deploy");
    objects.push(kustomization("admin", &json!({})));
    let joined = change(answers(&objects), &[draft]).await;
    assert!(effects(&joined).contains(&"Changed Kustomization admin".to_owned()));
    assert_ne!(joined.target_digest, reviewed.target_digest);
}

#[tokio::test]
async fn a_new_artifact_changes_the_pinned_inputs() {
    let live = kustomization("web", &json!({}));
    let draft = edited(&live, "/spec/path", json!("./next"));
    let mut objects = [live, repository("https://git.example.com/shop")];
    let before = change(answers(&objects), std::slice::from_ref(&draft)).await;
    assert_eq!(
        input(&before, "Kustomization apps/web artifact"),
        "main@sha1:1111 (sha256:aaaa) from GitRepository apps/shop"
    );
    assert_eq!(input(&before, "Kustomization apps/web path"), "./next");
    assert_eq!(input(&before, "Renderer kustomize-controller"), "v1.7.0");

    objects[1]["status"]["artifact"] =
        json!({ "revision": "main@sha1:2222", "digest": "sha256:bbbb" });
    let after = change(answers(&objects), &[draft]).await;
    assert_ne!(after.target_digest, before.target_digest);
}

#[tokio::test]
async fn consumers_wait_for_the_artifact_of_a_changed_source() {
    let source = repository("https://git.example.com/shop");
    let draft = edited(&source, "/spec/url", json!("https://git.example.com/store"));
    let web = kustomization("web", &json!({}));
    let preview = change(answers(&[source, web.clone()]), &[draft]).await;
    assert_eq!(
        preview.steps[..2],
        [
            "Step 1: Reconcile GitRepository apps/shop, then wait until it reports an artifact for its current definition.",
            "Step 2: Wait until GitRepository apps/shop is ready with the selected artifact, then reconcile Kustomization apps/web.",
        ]
    );

    // A failed fetch keeps the old artifact, which must not count as the selected one.
    let mut failed = repository("https://git.example.com/shop");
    failed["status"]["conditions"][0]["status"] = json!("False");
    let draft = edited(&web, "/spec/path", json!("./next"));
    let preview = change(answers(&[web, failed]), &[draft]).await;
    assert!(preview.steps[0].contains("Wait until GitRepository apps/shop is ready"));
}

#[tokio::test]
async fn definitions_that_wait_for_each_other_are_refused() {
    let web = kustomization("web", &json!({ "dependsOn": [] }));
    let jobs = kustomization("jobs", &json!({ "dependsOn": [{ "name": "web" }] }));
    let draft = edited(&web, "/spec/dependsOn", json!([{ "name": "jobs" }]));
    let objects = [web, jobs, repository("https://git.example.com/shop")];
    let preview = change(answers(&objects), &[draft]).await;
    assert!(errors(&preview).contains("wait for each other"));
}

#[tokio::test]
async fn a_denied_list_never_reads_as_a_complete_target_set() {
    let source = repository("https://git.example.com/shop");
    let draft = edited(&source, "/spec/url", json!("https://git.example.com/store"));
    let mut cluster = answers(&[source, kustomization("web", &json!({}))]);
    cluster.insert(list_path("Kustomization", false), denied());
    let preview = change(cluster, &[draft]).await;
    assert_eq!(effects(&preview), ["Changed Kustomization web"]);
    assert!(!preview.targets_complete);
    assert!(preview.direct_blocked_reason.is_some());
}

#[tokio::test]
async fn a_definition_from_git_is_changed_at_its_parent() {
    let mut live = kustomization("web", &json!({}));
    live["metadata"]["labels"] = json!({
        "kustomize.toolkit.fluxcd.io/name": "platform",
        "kustomize.toolkit.fluxcd.io/namespace": "apps",
    });
    let draft = edited(&live, "/spec/path", json!("./next"));
    let objects = [
        live,
        kustomization("platform", &json!({})),
        repository("https://git.example.com/shop"),
    ];
    let preview = change(answers(&objects), &[draft]).await;
    let route = preview.route.unwrap();
    assert_eq!(route.kind, DefinitionRouteKind::SourceManaged);
    assert_eq!(route.parent.unwrap().name, "platform");
    assert_eq!(preview.direct_blocked_reason, Some(route.message));
}

#[tokio::test]
async fn a_definition_from_flux_operator_is_changed_at_its_owner() {
    for (prefix, kind) in [
        ("resourceset.fluxcd.controlplane.io", "ResourceSet"),
        ("fluxcd.controlplane.io", "FluxInstance"),
    ] {
        let mut live = kustomization("web", &json!({}));
        live["metadata"]["labels"][format!("{prefix}/name")] = json!("platform");
        live["metadata"]["labels"][format!("{prefix}/namespace")] = json!("flux-system");
        let draft = edited(&live, "/spec/path", json!("./next"));
        let objects = [live, repository("https://git.example.com/shop")];
        let preview = change(answers(&objects), &[draft]).await;
        let route = preview.route.unwrap();
        assert_eq!(route.kind, DefinitionRouteKind::Generated);
        let parent = route.parent.unwrap();
        assert_eq!(
            (parent.api_version.as_str(), parent.kind.as_str()),
            ("fluxcd.controlplane.io/v1", kind)
        );
        assert_eq!(parent.namespace.as_deref(), Some("flux-system"));
        assert_eq!(
            preview.direct_blocked_reason,
            Some(format!(
                "{kind} flux-system/platform generates this Kustomization and can reset a direct edit. Change the {kind}."
            ))
        );

        let retired = retire(&objects, Mode::Orphan).await.preview;
        assert!(retired.direct_blocked_reason.is_some());
        assert_eq!(
            retired.retirement.unwrap().regeneration,
            Some(format!(
                "{kind} flux-system/platform can create it again after it is deleted. Remove it there first."
            ))
        );
    }
}

/// Two delivered `ConfigMaps` of which one is protected, and one that is already gone.
fn delivered(owner: &mut Value) -> [Value; 2] {
    owner["status"]["inventory"] = json!({ "entries": [
        { "id": "apps_settings__ConfigMap", "v": "v1" },
        { "id": "apps_protected__ConfigMap", "v": "v1" },
        { "id": "apps_gone__ConfigMap", "v": "v1" },
    ] });
    ["settings", "protected"].map(|name| {
        let mut object = object("ConfigMap", name, &json!(null));
        object["metadata"]["labels"] = json!({
            "kustomize.toolkit.fluxcd.io/name": "web",
            "kustomize.toolkit.fluxcd.io/namespace": "apps",
        });
        if name == "protected" {
            object["metadata"]["annotations"] = json!({
                "kustomize.toolkit.fluxcd.io/prune": "disabled",
                "helm.sh/resource-policy": "keep",
            });
        }
        object
    })
}

fn names(objects: &[PlanObjectRef]) -> Vec<&str> {
    objects.iter().map(|object| object.name.as_str()).collect()
}

#[tokio::test]
async fn removal_retains_protected_objects() {
    for mut live in [
        kustomization("web", &json!({})),
        release("1.2.3", &json!({})),
    ] {
        let [settings, protected] = delivered(&mut live);
        let cascade = retire(&[live, settings, protected], Mode::Cascade).await;
        assert!(matches!(cascade.retire, Some(RetireWrite::Delete { .. })));
        let preview = cascade.preview;
        assert_eq!(preview.direct_blocked_reason, None);
        assert_eq!(
            effects(&preview),
            [
                "Removed ConfigMap settings",
                "Preserved ConfigMap protected"
            ]
        );
        let outcomes = preview.retirement.unwrap().outcomes;
        assert_eq!(names(&outcomes[0].removed), ["settings"]);
        assert_eq!(names(&outcomes[0].retained), ["protected"]);
        assert!(outcomes[0].complete);
        assert_eq!(
            outcomes[1].removed,
            [] as [kubecove_models::PlanObjectRef; 0]
        );
        assert_eq!(names(&outcomes[1].retained), ["settings", "protected"]);
    }
}

#[tokio::test]
async fn the_other_way_of_retiring_first_changes_the_policy() {
    for (more, mode, patch) in [
        (json!({}), Mode::Orphan, "Orphan"),
        (
            json!({ "deletionPolicy": "Orphan" }),
            Mode::Cascade,
            "Delete",
        ),
        (json!({ "prune": false }), Mode::Cascade, "Delete"),
    ] {
        let mut live = kustomization("web", &more);
        let [settings, protected] = delivered(&mut live);
        let prepared = retire(&[live, settings, protected], mode).await;
        let Some(RetireWrite::Patch { patch: written, .. }) = prepared.retire else {
            panic!("{more} would delete at once");
        };
        assert_eq!(written, json!({ "spec": { "deletionPolicy": patch } }));
        assert_eq!(
            effects(&prepared.preview),
            [
                "Unchanged ConfigMap settings",
                "Unchanged ConfigMap protected"
            ]
        );
    }
    let prepared = retire(&[release("1.2.3", &json!({}))], Mode::Orphan).await;
    let Some(RetireWrite::Patch { patch, .. }) = prepared.retire else {
        panic!("the Helm release would be uninstalled");
    };
    assert_eq!(patch, json!({ "spec": { "suspend": true } }));
}

#[tokio::test]
async fn a_deletion_that_flux_would_not_clean_up_is_no_cascade() {
    let suspended = kustomization("web", &json!({ "suspend": true }));
    let mut plain = kustomization("web", &json!({}));
    plain["metadata"]["finalizers"] = json!([]);
    let orphaned = kustomization("web", &json!({ "serviceAccountName": "gone" }));
    for (live, reason) in [
        (suspended, "Resume it first."),
        (plain, "has no Flux finalizer"),
        (orphaned, "ServiceAccount apps/gone does not exist."),
    ] {
        let preview = retire(&[live], Mode::Cascade).await.preview;
        let blocked = preview.direct_blocked_reason.unwrap();
        assert!(blocked.contains(reason), "{blocked}");
    }
    // Keeping the objects is what a suspended definition does already.
    let live = kustomization("web", &json!({ "suspend": true }));
    let kept = retire(&[live], Mode::Orphan).await;
    assert!(matches!(kept.retire, Some(RetireWrite::Delete { .. })));
    assert!(
        kept.preview
            .steps
            .iter()
            .any(|step| step.contains("Suspending alone does not transfer ownership"))
    );
}

#[tokio::test]
async fn a_source_stays_while_something_uses_it() {
    let source = repository("https://git.example.com/shop");
    let objects = [source, kustomization("web", &json!({}))];
    let preview = retire(&objects, Mode::Cascade).await.preview;
    assert_eq!(effects(&preview), ["Changed Kustomization web"]);
    assert_eq!(
        preview.direct_blocked_reason.as_deref(),
        Some(
            "GitRepository apps/shop is still used by Kustomization apps/web. Move or retire them first."
        )
    );
    let preview = retire(&objects[..1], Mode::Cascade).await.preview;
    assert_eq!(preview.direct_blocked_reason, None);
}
