//! The Flux objects of every tenant, read once for all sections.
use super::super::lists;
use crate::commands::delivery::flux::object::FluxObject;
use crate::models::{AppError, DeliveryObjectRef, GitOpsReadGap, GitOpsReadOutcome};
use kube::Client;

pub(super) const KUSTOMIZE: &str = "kustomize.toolkit.fluxcd.io";
pub(super) const HELM: &str = "helm.toolkit.fluxcd.io";
pub(super) const SOURCE: &str = "source.toolkit.fluxcd.io";
pub(super) const GENERATOR: &str = "source.extensions.fluxcd.io";
const IMAGE: &str = "image.toolkit.fluxcd.io";
const NOTIFICATION: &str = "notification.toolkit.fluxcd.io";
pub(super) const OPERATOR: &str = "fluxcd.controlplane.io";

pub(super) const READ_KINDS: &[(&str, &str)] = &[
    (KUSTOMIZE, "Kustomization"),
    (HELM, "HelmRelease"),
    (SOURCE, "GitRepository"),
    (SOURCE, "OCIRepository"),
    (SOURCE, "HelmRepository"),
    (SOURCE, "HelmChart"),
    (SOURCE, "Bucket"),
    (SOURCE, "ExternalArtifact"),
    (GENERATOR, "ArtifactGenerator"),
    (IMAGE, "ImagePolicy"),
    (IMAGE, "ImageUpdateAutomation"),
    (NOTIFICATION, "Alert"),
    (NOTIFICATION, "Receiver"),
    (OPERATOR, "FluxInstance"),
    (OPERATOR, "ResourceSet"),
    (OPERATOR, "ResourceSetInputProvider"),
];

/// Namespaces read when a list across all of them is denied. Not above the limit in `lists`, so
/// each of these was asked for.
const MAX_NAMESPACES: usize = 20;

struct Kind {
    kind: String,
    api_version: String,
    objects: Vec<FluxObject<'static>>,
    gaps: Vec<GitOpsReadGap>,
}

pub(super) struct Objects {
    cluster: String,
    /// The namespaces read for a kind whose list across all of them was denied.
    namespaces: Vec<String>,
    kinds: Vec<Kind>,
    /// API groups that did not answer. Their kinds are not known to be absent.
    undiscovered: Vec<GitOpsReadGap>,
}

impl Objects {
    pub(super) async fn read(
        client: &Client,
        cluster: &str,
        kinds: &[(&str, &str)],
        namespaces: &[String],
    ) -> Result<Self, AppError> {
        let namespaces: Vec<String> = namespaces.iter().take(MAX_NAMESPACES).cloned().collect();
        let (listed, undiscovered) = lists::list(client, kinds, &namespaces).await?;
        let kinds = listed
            .into_iter()
            .map(|mut listed| {
                let objects = std::mem::take(&mut listed.objects)
                    .into_iter()
                    .map(|object| FluxObject::new(&listed.reference(cluster, &object), object))
                    .collect();
                Kind {
                    kind: listed.kind,
                    api_version: listed.api_version,
                    objects,
                    gaps: listed.gaps,
                }
            })
            .collect();
        Ok(Self {
            cluster: cluster.to_owned(),
            namespaces,
            kinds,
            undiscovered,
        })
    }

    fn kind(&self, kind: &str) -> Option<&Kind> {
        self.kinds.iter().find(|known| known.kind == kind)
    }

    /// Whether the cluster serves `kind`.
    pub(super) fn serves(&self, kind: &str) -> bool {
        self.kind(kind).is_some()
    }

    pub(super) fn of(&self, kind: &str) -> &[FluxObject<'static>] {
        self.kind(kind).map_or(&[], |known| &known.objects)
    }

    pub(super) fn all(&self) -> impl Iterator<Item = &FluxObject<'static>> {
        self.kinds.iter().flat_map(|kind| &kind.objects)
    }

    pub(super) fn find(
        &self,
        kind: &str,
        namespace: &str,
        name: &str,
    ) -> Option<&FluxObject<'static>> {
        self.of(kind).iter().find(|object| {
            object.reference.name == name
                && object.reference.namespace.as_deref() == Some(namespace)
        })
    }

    /// Names an object, with its UID when it was read.
    pub(super) fn reference(&self, kind: &str, namespace: &str, name: &str) -> DeliveryObjectRef {
        if let Some(object) = self.find(kind, namespace, name) {
            return object.reference.clone();
        }
        DeliveryObjectRef {
            cluster: self.cluster.clone(),
            api_version: self.kind(kind).map(|known| known.api_version.clone()),
            kind: kind.to_owned(),
            namespace: Some(namespace.to_owned()),
            name: name.to_owned(),
            uid: None,
        }
    }

    /// Whether every object of `kind` in the cluster was read. A kind that is not served has none.
    pub(super) fn complete(&self, group: &str, kind: &str) -> bool {
        match self.kind(kind) {
            Some(known) => known.gaps.is_empty(),
            None => !self.hides(group),
        }
    }

    /// Whether every object of `kind` in `namespace` was read.
    pub(super) fn covers(&self, group: &str, kind: &str, namespace: &str) -> bool {
        let Some(known) = self.kind(kind) else {
            return !self.hides(group);
        };
        known.gaps.is_empty()
            || self.namespaces.iter().any(|read| read == namespace)
                && known.gaps.iter().all(|gap| match &gap.namespace {
                    // Only a denial makes `lists` read the namespaces one by one.
                    None => gap.outcome == GitOpsReadOutcome::Denied,
                    Some(unread) => unread != namespace,
                })
    }

    /// Whether discovery of `group`, or of a version of it, failed.
    fn hides(&self, group: &str) -> bool {
        self.undiscovered.iter().any(|gap| {
            gap.permission
                .strip_prefix("discover ")
                .and_then(|name| name.split('/').next())
                == Some(group)
        })
    }

    pub(super) fn gaps(&self) -> Vec<GitOpsReadGap> {
        self.kinds
            .iter()
            .flat_map(|kind| &kind.gaps)
            .chain(&self.undiscovered)
            .cloned()
            .collect()
    }
}
