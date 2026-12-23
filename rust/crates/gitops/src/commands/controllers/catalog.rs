//! The controllers and API kinds each provider is known to have.

use crate::models::GitOpsProvider;
use kubecove_kube::commands::flux_catalog::FLUX_KINDS;
use std::collections::BTreeMap;

pub(super) const PART_OF: &str = "app.kubernetes.io/part-of";
pub(super) const COMPONENT: &str = "app.kubernetes.io/component";
pub(super) const NAME: &str = "app.kubernetes.io/name";
pub(super) const INSTANCE: &str = "app.kubernetes.io/instance";
pub(super) const VERSION: &str = "app.kubernetes.io/version";

pub(super) const PROVIDERS: [GitOpsProvider; 2] = [GitOpsProvider::Argo, GitOpsProvider::Flux];

const ARGO_GROUP: &str = "argoproj.io";
const ARGO_KINDS: [(&str, &str); 3] = [
    ("Application", "applications"),
    ("ApplicationSet", "applicationsets"),
    ("AppProject", "appprojects"),
];

/// Argo CD components in display order. Only the first two are always
/// expected: Argo CD Core has no server or Dex, Redis can be external, and
/// the rest can be turned off.
const ARGO_COMPONENTS: [&str; 7] = [
    "application-controller",
    "repo-server",
    "server",
    "applicationset-controller",
    "redis",
    "notifications-controller",
    "dex-server",
];
const ARGO_EXPECTED: [&str; 2] = ["application-controller", "repo-server"];

/// Flux controllers in display order, with the kinds each reconciles.
const FLUX_COMPONENTS: [(&str, &[&str]); 6] = [
    (
        "source-controller",
        &[
            "GitRepository",
            "OCIRepository",
            "HelmRepository",
            "HelmChart",
            "Bucket",
        ],
    ),
    ("kustomize-controller", &["Kustomization"]),
    ("helm-controller", &["HelmRelease"]),
    (
        "notification-controller",
        &["Provider", "Alert", "Receiver"],
    ),
    (
        "image-reflector-controller",
        &["ImageRepository", "ImagePolicy"],
    ),
    ("image-automation-controller", &["ImageUpdateAutomation"]),
];

pub(super) struct KnownKind {
    pub group: &'static str,
    pub kind: &'static str,
    pub plural: &'static str,
}

pub(super) fn known_kinds(provider: GitOpsProvider) -> Vec<KnownKind> {
    match provider {
        GitOpsProvider::Argo => ARGO_KINDS
            .iter()
            .map(|&(kind, plural)| KnownKind {
                group: ARGO_GROUP,
                kind,
                plural,
            })
            .collect(),
        GitOpsProvider::Flux => FLUX_KINDS
            .iter()
            .map(|&(group, _, kind, plural, ..)| KnownKind {
                group,
                kind,
                plural,
            })
            .collect(),
    }
}

pub(super) fn label(provider: GitOpsProvider) -> &'static str {
    match provider {
        GitOpsProvider::Argo => "Argo CD",
        GitOpsProvider::Flux => "Flux",
    }
}

/// The namespace each provider's own manifests use. It is only a place to
/// look when a cluster-wide list is denied; labels identify what is there.
pub(super) fn usual_namespace(provider: GitOpsProvider) -> &'static str {
    match provider {
        GitOpsProvider::Argo => "argocd",
        GitOpsProvider::Flux => "flux-system",
    }
}

pub(super) fn components(provider: GitOpsProvider) -> Vec<&'static str> {
    match provider {
        GitOpsProvider::Argo => ARGO_COMPONENTS.to_vec(),
        GitOpsProvider::Flux => FLUX_COMPONENTS.iter().map(|(name, _)| *name).collect(),
    }
}

/// Whether a missing `component` keeps the provider from working: Argo CD's
/// core pair, Flux's source-controller, or a Flux controller whose CRDs are served.
pub(super) fn expected(provider: GitOpsProvider, component: &str, served: &[&str]) -> bool {
    match provider {
        GitOpsProvider::Argo => ARGO_EXPECTED.contains(&component),
        GitOpsProvider::Flux => FLUX_COMPONENTS.iter().any(|(name, kinds)| {
            *name == component
                && (*name == "source-controller" || kinds.iter().any(|kind| served.contains(kind)))
        }),
    }
}

/// The label selectors that find both providers. One selector cannot match
/// either of two keys, so Argo CD workloads that miss the usual `part-of` value, such
/// as an operator's `ApplicationSet` controller, need the second list.
pub(super) fn selectors() -> [String; 2] {
    let names: Vec<String> = ARGO_COMPONENTS
        .iter()
        .map(|component| format!("argocd-{component}"))
        .collect();
    [
        format!("{PART_OF} in (argocd,flux)"),
        format!(
            "{NAME} in ({}),{PART_OF} notin (argocd,flux)",
            names.join(",")
        ),
    ]
}

/// The provider and component a workload's labels name, or `None` for a
/// workload that belongs to neither. Flux needs `part-of`: names such as
/// `helm-controller` are also used by other projects.
pub(super) fn identify(
    labels: &BTreeMap<String, String>,
) -> Option<(GitOpsProvider, &'static str)> {
    let value = |key: &str| labels.get(key).map(String::as_str);
    let known = |provider, name: Option<&str>| {
        components(provider)
            .into_iter()
            .find(|component| Some(*component) == name)
            .map(|component| (provider, component))
    };
    let argo_name = value(NAME).and_then(|name| name.strip_prefix("argocd-"));
    match value(PART_OF) {
        Some("flux") => known(GitOpsProvider::Flux, value(COMPONENT))
            .or_else(|| known(GitOpsProvider::Flux, value(NAME))),
        Some("argocd") => known(GitOpsProvider::Argo, value(COMPONENT))
            .or_else(|| known(GitOpsProvider::Argo, argo_name)),
        _ => known(GitOpsProvider::Argo, argo_name),
    }
}
