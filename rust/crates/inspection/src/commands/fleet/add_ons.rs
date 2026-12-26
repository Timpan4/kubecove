//! Well-known add-ons, recognized by the image their workload runs. A copy under another
//! repository name is not recognized, so a missing add-on is only "not found".

use crate::models::FleetVersionSource;

/// Ends of an image repository, with the add-on's ID and name.
const ADD_ONS: &[(&str, &str, &str)] = &[
    ("argoproj/argocd", "argo-cd", "Argo CD"),
    (
        "aws-load-balancer-controller",
        "aws-load-balancer-controller",
        "AWS Load Balancer Controller",
    ),
    ("calico/node", "calico", "Calico"),
    ("cert-manager-controller", "cert-manager", "cert-manager"),
    ("cilium/cilium", "cilium", "Cilium"),
    (
        "cluster-autoscaler",
        "cluster-autoscaler",
        "Cluster Autoscaler",
    ),
    ("coredns", "coredns", "CoreDNS"),
    ("mirrored-coredns-coredns", "coredns", "CoreDNS"),
    ("external-dns", "external-dns", "ExternalDNS"),
    ("external-secrets", "external-secrets", "External Secrets"),
    ("flannel", "flannel", "Flannel"),
    (
        "fluxcd/helm-controller",
        "flux-helm-controller",
        "Flux helm-controller",
    ),
    (
        "fluxcd/kustomize-controller",
        "flux-kustomize-controller",
        "Flux kustomize-controller",
    ),
    (
        "fluxcd/source-controller",
        "flux-source-controller",
        "Flux source-controller",
    ),
    ("openpolicyagent/gatekeeper", "gatekeeper", "Gatekeeper"),
    ("ingress-nginx/controller", "ingress-nginx", "ingress-nginx"),
    ("istio/pilot", "istio", "Istio"),
    ("karpenter/controller", "karpenter", "Karpenter"),
    ("kedacore/keda", "keda", "KEDA"),
    ("kube-proxy", "kube-proxy", "kube-proxy"),
    ("kyverno/kyverno", "kyverno", "Kyverno"),
    (
        "local-path-provisioner",
        "local-path-provisioner",
        "Local Path Provisioner",
    ),
    ("longhorn-manager", "longhorn", "Longhorn"),
    ("metallb/controller", "metallb", "MetalLB"),
    ("metrics-server", "metrics-server", "metrics-server"),
    (
        "mirrored-metrics-server",
        "metrics-server",
        "metrics-server",
    ),
    (
        "prometheus-operator",
        "prometheus-operator",
        "Prometheus Operator",
    ),
    (
        "sealed-secrets-controller",
        "sealed-secrets",
        "Sealed Secrets",
    ),
    ("traefik", "traefik", "Traefik"),
    ("mirrored-library-traefik", "traefik", "Traefik"),
    ("velero/velero", "velero", "Velero"),
];

pub(super) struct Recognized {
    pub id: &'static str,
    pub name: &'static str,
    pub version: Option<String>,
    pub source: FleetVersionSource,
}

/// The repository, tag and whether a digest pins it.
fn parts(image: &str) -> (&str, Option<&str>, bool) {
    let (reference, digest) = match image.split_once('@') {
        Some((reference, _)) => (reference, true),
        None => (image, false),
    };
    // A colon before the last slash separates a registry port, not a tag.
    let file = reference.rfind('/').map_or(0, |slash| slash + 1);
    match reference[file..].split_once(':') {
        Some((name, tag)) => (
            &reference[..file + name.len()],
            Some(tag).filter(|tag| !tag.is_empty()),
            digest,
        ),
        None => (reference, None, digest),
    }
}

/// `1.12.1` and `v1.12.1` name one release, so both read the same.
fn release(tag: &str) -> String {
    if tag.starts_with(|c: char| c.is_ascii_digit()) && tag.contains('.') {
        format!("v{tag}")
    } else {
        tag.to_owned()
    }
}

/// The add-on that one of `images` belongs to. `label` is `app.kubernetes.io/version`.
pub(super) fn recognize<'a>(
    images: impl IntoIterator<Item = &'a str>,
    label: Option<&str>,
) -> Option<Recognized> {
    images.into_iter().find_map(|image| {
        let (repository, tag, digest) = parts(image);
        let (_, id, name) = ADD_ONS.iter().find(|(end, ..)| {
            repository
                .strip_suffix(end)
                .is_some_and(|rest| rest.is_empty() || rest.ends_with('/'))
        })?;
        let label = label.filter(|label| !label.is_empty());
        let (version, source) = match (tag, label) {
            (Some(tag), _) => (Some(release(tag)), FleetVersionSource::ImageTag),
            (None, Some(label)) => (Some(release(label)), FleetVersionSource::VersionLabel),
            (None, None) if digest => (None, FleetVersionSource::DigestOnly),
            (None, None) => (None, FleetVersionSource::Unavailable),
        };
        Some(Recognized {
            id,
            name,
            version,
            source,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use FleetVersionSource::{DigestOnly, ImageTag, VersionLabel};

    // Failure modes: a registry port read as a tag, a digest shown as a version, and an image
    // whose name only ends like an add-on counted as one.
    #[test]
    fn an_add_on_is_its_repository_and_its_tag() {
        let found = |image: &str, label| {
            recognize([image], label).map(|found| (found.id, found.version, found.source))
        };
        assert_eq!(
            found("registry.test:5000/coredns/coredns:1.12.1", None),
            Some(("coredns", Some("v1.12.1".into()), ImageTag))
        );
        assert_eq!(
            found("traefik@sha256:00", None),
            Some(("traefik", None, DigestOnly))
        );
        assert_eq!(
            found("registry.test:5000/traefik@sha256:00", Some("v3.5.0")),
            Some(("traefik", Some("v3.5.0".into()), VersionLabel))
        );
        assert_eq!(found("example.test/my-traefik:v1", None), None);
    }
}
