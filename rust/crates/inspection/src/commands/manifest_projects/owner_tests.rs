use super::super::structure::structure;
use super::*;
use crate::commands::operations::tests::{json_response, mock_cluster};
use crate::models::{PlanInputFile, PlanSelectedObject};
use serde_json::{Value, json};

const IMAGE: &str = "spec.template.spec.containers[name=web].image";

fn request(files: &[(&str, &str)]) -> ManifestOwnerRequest {
    ManifestOwnerRequest {
        cluster_context: "kind-kind".into(),
        object: PlanSelectedObject {
            object: PlanObjectRef {
                api_version: "apps/v1".into(),
                kind: "Deployment".into(),
                namespace: Some("shop".into()),
                name: "web".into(),
            },
            uid: "uid-1".into(),
        },
        field: Some(IMAGE.into()),
        files: files
            .iter()
            .map(|(path, content)| PlanInputFile {
                path: (*path).into(),
                content: (*content).into(),
            })
            .collect(),
        kubeconfig_env_var: None,
    }
}

fn metadata(extra: Value) -> ObjectMeta {
    let mut metadata = json!({"name": "web", "namespace": "shop", "uid": "uid-1"});
    metadata
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    serde_json::from_value(metadata).unwrap()
}

fn owner(files: &[(&str, &str)], extra: Value) -> ManifestOwnership {
    let request = request(files);
    let files = ProjectFiles::new(request.files.clone()).unwrap();
    let stop = AtomicBool::new(false);
    let evidence = project_evidence(&files, &structure(&files), &request, &stop).unwrap();
    decide(request, &metadata(extra), &evidence)
}

#[test]
fn a_lookup_ends_when_its_request_is_gone() {
    let request = request(&[("a.yaml", MANIFEST)]);
    let files = ProjectFiles::new(request.files.clone()).unwrap();
    let stop = AtomicBool::new(true);
    let result = project_evidence(&files, &structure(&files), &request, &stop);
    assert_eq!(result.err().unwrap().kind, AppErrorKind::Cancelled);
}

/// Each overlay fits in one budget, and two of them do not.
#[test]
fn all_overlays_of_a_lookup_share_one_budget() {
    let base = format!(
        "apiVersion: v1\nkind: ConfigMap\nmetadata: {{name: big}}\nx: &x [{}]\ny: [{}]\n",
        "x,".repeat(550),
        "*x,".repeat(1000)
    );
    let overlay = "resources: [../base]\n";
    let result = owner(
        &[
            ("a/kustomization.yaml", overlay),
            ("b/kustomization.yaml", overlay),
            ("c/kustomization.yaml", overlay),
            ("base/kustomization.yaml", "resources: [big.yaml]\n"),
            ("base/big.yaml", base.as_str()),
        ],
        json!({}),
    );
    assert_eq!(
        result.gaps[2..],
        [
            "Overlay b rendered with errors, so objects may be missing.",
            "The overlays need more data than KubeCove renders at once. Overlays not checked: 1.",
        ]
    );
}

#[test]
fn an_overlay_with_errors_is_named() {
    let result = owner(
        &[(
            "shop/kustomization.yaml",
            "resources: [web.yaml, missing.yaml]\n",
        )],
        json!({}),
    );
    assert_eq!(result.decision, ManifestOwnerDecision::Unknown);
    assert_eq!(
        result.gaps[2..],
        ["Overlay shop rendered with errors, so objects may be missing."]
    );
}

#[test]
fn a_file_without_a_namespace_says_so_and_an_exact_match_comes_first() {
    let without = MANIFEST.replace("  namespace: shop\n", "");
    let result = owner(&[("a.yaml", without.as_str())], json!({}));
    assert_eq!(
        result.candidates[0].evidence[0].detail,
        "a.yaml renders an object with this kind and name but no namespace."
    );
    assert_eq!(
        result.gaps,
        [
            "a.yaml names no namespace for this object, so it may be meant for another one.",
            "The object records no writer for this field.",
        ]
    );

    let both = owner(
        &[("a.yaml", without.as_str()), ("b.yaml", MANIFEST)],
        json!({}),
    );
    assert_eq!(
        both.candidates[0].evidence[0].detail,
        "b.yaml renders this object."
    );
    assert_eq!(both.gaps, ["The object records no writer for this field."]);
}

fn helm_annotations() -> Value {
    json!({"meta.helm.sh/release-name": "web", "meta.helm.sh/release-namespace": "shop"})
}

const MANIFEST: &str = "apiVersion: apps/v1\nkind: Deployment\nmetadata:\n  name: web\n  namespace: shop\nspec:\n  template:\n    spec:\n      containers:\n        - name: web\n          image: web:1\n";
const CHART: [(&str, &str); 2] = [
    ("charts/web/Chart.yaml", "name: web\n"),
    ("charts/web/values.yaml", "image: web:1\n"),
];

// The same chart as a direct release, a Flux HelmRelease and an Argo CD source.
#[test]
fn one_chart_reaches_the_right_owner_in_each_case() {
    let direct = owner(
        &CHART,
        json!({"annotations": helm_annotations(), "labels": {"helm.sh/chart": "web-1.2.0"}}),
    );
    assert_eq!(direct.decision, ManifestOwnerDecision::Decided);
    assert_eq!(direct.candidates[0].kind, ManifestOwnerKind::HelmValue);
    assert_eq!(direct.candidates[0].release.as_deref(), Some("shop/web"));
    assert_eq!(
        direct.candidates[0].source,
        Some(origin("charts/web/values.yaml", 1))
    );

    let flux = owner(
        &CHART,
        json!({"annotations": helm_annotations(), "labels": {
            "helm.toolkit.fluxcd.io/name": "web",
            "helm.toolkit.fluxcd.io/namespace": "flux-system"
        }}),
    );
    assert_eq!(flux.decision, ManifestOwnerDecision::Decided);
    assert_eq!(flux.candidates[0].kind, ManifestOwnerKind::FluxSource);
    assert_eq!(flux.routes[0].kind, ManifestEditRouteKind::OwningSource);

    let argo = owner(
        &CHART,
        json!({"annotations": {
            "argocd.argoproj.io/tracking-id": "web:apps/Deployment:shop/web"
        }}),
    );
    assert_eq!(argo.decision, ManifestOwnerDecision::Decided);
    assert_eq!(argo.candidates[0].kind, ManifestOwnerKind::ArgoSource);
    assert_eq!(argo.candidates[0].release, None);
}

#[test]
fn competing_sources_are_all_shown_and_none_is_chosen() {
    let result = owner(
        &[("a.yaml", MANIFEST)],
        json!({"annotations": helm_annotations()}),
    );
    assert_eq!(result.decision, ManifestOwnerDecision::Ambiguous);
    assert_eq!(result.candidates.len(), 2);
    let source = result
        .routes
        .iter()
        .find(|route| route.kind == ManifestEditRouteKind::OwningSource)
        .unwrap();
    assert!(!source.available);
}

#[test]
fn a_standalone_manifest_names_the_line_of_the_field() {
    let result = owner(&[("a.yaml", MANIFEST)], json!({}));
    assert_eq!(result.decision, ManifestOwnerDecision::Decided);
    // Lists end the line search at their field.
    assert_eq!(result.candidates[0].source, Some(origin("a.yaml", 9)));
}

fn flux(name: &str, path: &str, repository: &str) -> String {
    format!(
        "apiVersion: kustomize.toolkit.fluxcd.io/v1\nkind: Kustomization\nmetadata: {{name: {name}, namespace: flux-system}}\nspec:\n  path: {path}\n  sourceRef: {{kind: GitRepository, name: {repository}}}\n"
    )
}

fn git(name: &str, url: &str) -> String {
    format!(
        "apiVersion: source.toolkit.fluxcd.io/v1\nkind: GitRepository\nmetadata: {{name: {name}, namespace: flux-system}}\nspec: {{url: \"{url}\"}}\n"
    )
}

/// An object that the Flux Kustomization `web` applied, and what else the project holds.
fn flux_owner(sources: &[String]) -> ManifestOwnership {
    let sources = sources.join("---\n");
    owner(
        &[
            ("deploy/kustomization.yaml", "resources: [web.yaml]\n"),
            ("deploy/web.yaml", MANIFEST),
            ("flux.yaml", &sources),
        ],
        json!({"labels": {
            "kustomize.toolkit.fluxcd.io/name": "web",
            "kustomize.toolkit.fluxcd.io/namespace": "flux-system"
        }}),
    )
}

fn names(result: &ManifestOwnership) -> Vec<&str> {
    result
        .candidates
        .iter()
        .map(|candidate| {
            candidate
                .controller
                .as_ref()
                .map_or("file", |controller| controller.name.as_str())
        })
        .collect()
}

#[test]
fn a_match_by_path_says_that_the_repository_was_not_compared() {
    let result = flux_owner(&[
        flux("web", "./deploy", "shop"),
        git("shop", "https://a.test/x/shop"),
    ]);
    assert_eq!(result.decision, ManifestOwnerDecision::Decided);
    let source = result.candidates[0].source.as_ref().unwrap();
    assert_eq!(source.path, "deploy/web.yaml");
    assert!(result.candidates[0].evidence.iter().any(|evidence| {
        evidence
            .detail
            .ends_with("The repository was not compared.")
    }));
}

#[test]
fn sources_with_the_same_path_compete_and_none_is_chosen() {
    let result = flux_owner(&[
        flux("web", "./deploy", "shop"),
        flux("copy", "deploy", "shop"),
        flux("other", "elsewhere", "shop"),
    ]);
    assert_eq!(result.decision, ManifestOwnerDecision::Ambiguous);
    assert_eq!(names(&result), ["web", "copy"]);
    assert!(result.candidates.iter().all(|only| only.source.is_some()));
    let source = result
        .routes
        .iter()
        .find(|route| route.kind == ManifestEditRouteKind::OwningSource)
        .unwrap();
    assert!(!source.available && source.target.is_none());
}

// Failure mode: the path exists here by coincidence, and the user edits the wrong repository.
#[test]
fn another_repository_makes_the_file_and_the_controller_compete() {
    let result = flux_owner(&[
        flux("web", "./deploy", "app"),
        flux("fleet", "./", "fleet"),
        git("app", "https://user:hunter2@a.test/x/app"),
        git("fleet", "https://a.test/x/fleet"),
    ]);
    assert_eq!(result.decision, ManifestOwnerDecision::Ambiguous);
    assert_eq!(names(&result), ["web", "file"]);
    assert_eq!(result.candidates[0].source, None);
    assert!(
        result
            .gaps
            .iter()
            .any(|gap| gap.contains("different repositories"))
    );
    assert!(!serde_json::to_string(&result).unwrap().contains("hunter2"));
}

#[test]
fn a_controller_defined_twice_keeps_its_claim_and_gets_no_file() {
    let result = flux_owner(&[flux("web", "deploy", "a"), flux("web", "deploy", "b")]);
    assert_eq!(names(&result), ["web"]);
    assert_eq!(result.candidates[0].source, None);
    assert!(result.gaps.iter().any(|gap| gap.contains("more than once")));
}

#[test]
fn an_object_without_evidence_has_no_owner() {
    let result = owner(&[], json!({}));
    assert_eq!(result.decision, ManifestOwnerDecision::Unknown);
    assert_ne!(result.gaps.len(), 0);
}

#[test]
fn another_writer_of_the_field_is_reported() {
    let fields = json!({"f:spec": {"f:template": {"f:spec": {"f:containers": {
        "k:{\"name\":\"web\"}": {"f:image": {}}
    }}}}});
    let result = owner(
        &[],
        json!({
            "annotations": {"argocd.argoproj.io/tracking-id": "web:apps/Deployment:shop/web"},
            "managedFields": [
                {"manager": "argocd-controller", "time": "2026-12-01T10:00:00Z", "fieldsV1": fields},
                {"manager": "kubectl-edit", "time": "2026-12-02T10:00:00Z", "fieldsV1": fields},
            ]
        }),
    );
    assert_eq!(result.decision, ManifestOwnerDecision::Decided);
    assert!(
        result
            .gaps
            .iter()
            .any(|gap| gap.starts_with("kubectl-edit"))
    );
}

#[tokio::test]
async fn a_replaced_object_is_refused_and_its_body_is_never_asked_for() {
    let (cluster, mut handle) = mock_cluster();
    let request = request(&[]);
    let answer = async {
        let (request, send) = handle.next_request().await.expect("request");
        let accept = request.headers()[http::header::ACCEPT].to_str().unwrap();
        assert!(accept.contains("PartialObjectMetadata"), "{accept}");
        send.send_response(json_response(
            200,
            json!({
                "apiVersion": "meta.k8s.io/v1", "kind": "PartialObjectMetadata",
                "metadata": {"name": "web", "namespace": "shop", "uid": "uid-2"}
            }),
        ));
    };
    let (result, ()) = tokio::join!(cluster.scope().run(Box::pin(read(&request))), answer);
    assert_eq!(result.unwrap_err().kind, AppErrorKind::InvalidResource);
}
