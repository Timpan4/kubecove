//! A cluster with Argo CD and Flux for the tests of this module.
use kube::Client;
use kubecove_kube::commands::discovery_fixture::{self, FixtureKind};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(super) type Responses = BTreeMap<String, (u16, Value)>;

const REVIEWS: &str = "/apis/authorization.k8s.io/v1/selfsubjectaccessreviews";
const DEPLOYMENTS: &str = "/apis/apps/v1/deployments";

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

const ARGO: &str = "argoproj.io";
const SOURCE: &str = "source.toolkit.fluxcd.io";
pub(super) const ARGO_KINDS: [FixtureKind; 3] = [
    kind(ARGO, "v1alpha1", "Application", "applications"),
    kind(ARGO, "v1alpha1", "ApplicationSet", "applicationsets"),
    kind(ARGO, "v1alpha1", "AppProject", "appprojects"),
];
pub(super) const FLUX_KINDS: [FixtureKind; 5] = [
    kind(SOURCE, "v1", "GitRepository", "gitrepositories"),
    kind(SOURCE, "v1", "HelmRepository", "helmrepositories"),
    kind(SOURCE, "v1", "HelmChart", "helmcharts"),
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

pub(super) fn all_kinds() -> Vec<FixtureKind> {
    ARGO_KINDS.into_iter().chain(FLUX_KINDS).collect()
}

fn path(kind: &FixtureKind, namespace: Option<&str>) -> String {
    let scope = namespace.map_or_else(String::new, |namespace| format!("namespaces/{namespace}/"));
    format!(
        "/apis/{}/{}/{scope}{}",
        kind.group, kind.version, kind.plural
    )
}

fn list(items: Vec<Value>) -> (u16, Value) {
    (200, json!({ "metadata": {}, "items": items }))
}

pub(super) fn failed(code: u16, reason: &str) -> (u16, Value) {
    (
        code,
        json!({
            "kind": "Status", "apiVersion": "v1", "metadata": {}, "status": "Failure",
            "message": reason, "reason": reason, "code": code,
        }),
    )
}

/// Every controller runs, every list is empty and every permission is granted.
pub(super) fn healthy() -> Responses {
    let mut all: Responses = all_kinds()
        .iter()
        .map(|kind| (path(kind, None), list(vec![])))
        .collect();
    all.insert("/apis/apps/v1/statefulsets".into(), list(vec![]));
    for namespace in ["argocd", "flux-system"] {
        all.insert(format!("/api/v1/namespaces/{namespace}/pods"), list(vec![]));
        all.insert(
            format!("/apis/apps/v1/namespaces/{namespace}/replicasets"),
            list(vec![]),
        );
    }
    allow(&mut all, true);
    controllers(&mut all, None);
    all
}

pub(super) fn allow(all: &mut Responses, allowed: bool) {
    all.insert(
        REVIEWS.into(),
        (
            201,
            json!({ "metadata": {}, "spec": {}, "status": { "allowed": allowed } }),
        ),
    );
}

/// Every controller, with `down` as the one component that has no ready Pod.
pub(super) fn controllers(all: &mut Responses, down: Option<&str>) {
    let workload = |part_of: &str, namespace: &str, component: &str| {
        let ready = i32::from(down != Some(component));
        json!({
            "metadata": {
                "name": component, "namespace": namespace, "generation": 1,
                "uid": format!("uid-{component}"),
                "labels": {
                    "app.kubernetes.io/part-of": part_of,
                    "app.kubernetes.io/component": component,
                },
            },
            "spec": {
                "replicas": 1,
                "selector": { "matchLabels": { "app": component } },
                "template": { "spec": { "containers": [
                    { "name": "main", "image": "example.test/controller:v3.4.1" },
                ] } },
            },
            "status": {
                "observedGeneration": 1, "replicas": 1, "updatedReplicas": 1, "readyReplicas": ready,
            },
        })
    };
    let argo = [
        "application-controller",
        "repo-server",
        "applicationset-controller",
    ];
    let flux = [
        "source-controller",
        "kustomize-controller",
        "helm-controller",
    ];
    let items = argo
        .iter()
        .map(|component| workload("argocd", "argocd", component))
        .chain(
            flux.iter()
                .map(|component| workload("flux", "flux-system", component)),
        )
        .collect();
    all.insert(DEPLOYMENTS.into(), list(items));
}

fn known(name: &str) -> FixtureKind {
    all_kinds()
        .into_iter()
        .find(|kind| kind.kind == name)
        .expect("a kind of the fixture")
}

pub(super) fn serve(all: &mut Responses, kind: &str, items: Vec<Value>) {
    all.insert(path(&known(kind), None), list(items));
}

/// The list across all namespaces is denied, and only `namespace` can be read.
pub(super) fn restrict(all: &mut Responses, kind: &str, namespace: &str, items: Vec<Value>) {
    all.insert(path(&known(kind), None), failed(403, "Forbidden"));
    all.insert(path(&known(kind), Some(namespace)), list(items));
}

pub(super) fn client(kinds: &[FixtureKind], all: Responses) -> Client {
    discovery_fixture::client_with_responses(kinds, all)
}

/// `body` holds the spec and status.
pub(super) fn object(namespace: &str, name: &str, mut body: Value) -> Value {
    body["metadata"] = json!({
        "name": name, "namespace": namespace, "uid": format!("uid-{name}"), "generation": 1,
    });
    body
}

/// An Application of `repository` in the cluster Argo CD runs in. An error becomes its condition.
pub(super) fn application(name: &str, repository: &str, error: Option<&str>) -> Value {
    let conditions: Vec<_> = error
        .into_iter()
        .map(|message| {
            json!({
                "type": "ComparisonError", "message": message,
                "lastTransitionTime": "2026-12-24T08:00:00Z",
            })
        })
        .collect();
    object(
        "argocd",
        name,
        json!({
            "spec": {
                "project": "tenants",
                "source": { "repoURL": repository, "path": name },
                "destination": { "server": "https://kubernetes.default.svc", "namespace": name },
            },
            "status": {
                "conditions": conditions,
                "sync": { "status": if error.is_some() { "Unknown" } else { "Synced" } },
                "health": { "status": "Healthy" },
            },
        }),
    )
}

/// A Flux object whose Ready condition is `False` with `failure` as reason and message.
pub(super) fn flux(name: &str, spec: Value, failure: Option<(&str, &str)>) -> Value {
    let (status, (reason, message)) = match failure {
        Some(failure) => ("False", failure),
        None => ("True", ("Succeeded", "Done.")),
    };
    object(
        "flux-system",
        name,
        json!({
            "spec": spec,
            "status": { "observedGeneration": 1, "conditions": [{
                "type": "Ready", "status": status, "reason": reason, "message": message,
                "observedGeneration": 1, "lastTransitionTime": "2026-12-24T08:00:00Z",
            }] },
        }),
    )
}
