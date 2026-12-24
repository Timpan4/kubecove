//! The objects a delivery trace names, as `delivery-objects.ts` lists them: which open object has a
//! trace, and which referenced objects can be opened.

use kubecove_lib::models::{
    DeliveryObjectRef, DeliveryTargetRole, DeliveryTraceTarget, ResourceFields, ResourceSummary,
};

pub(in crate::inspector) fn workload_version(kind: &str) -> Option<&'static str> {
    match kind {
        "Pod" => Some("v1"),
        "ReplicaSet" | "Deployment" | "StatefulSet" | "DaemonSet" => Some("apps/v1"),
        _ => None,
    }
}

/// The version of a built-in kind a failed sync can point to.
fn builtin_version(kind: &str) -> Option<&'static str> {
    match kind {
        "Service" | "ConfigMap" | "Secret" | "PersistentVolumeClaim" => Some("v1"),
        "Job" | "CronJob" => Some("batch/v1"),
        "Ingress" => Some("networking.k8s.io/v1"),
        _ => workload_version(kind),
    }
}

/// The plural of a GitOps kind a trace can point to. All are namespaced.
fn gitops_plural(group: &str, kind: &str) -> Option<&'static str> {
    Some(match (group, kind) {
        ("argoproj.io", "Application") => "applications",
        ("argoproj.io", "ApplicationSet") => "applicationsets",
        ("argoproj.io", "AppProject") => "appprojects",
        ("kustomize.toolkit.fluxcd.io", "Kustomization") => "kustomizations",
        ("helm.toolkit.fluxcd.io", "HelmRelease") => "helmreleases",
        ("source.toolkit.fluxcd.io", "GitRepository") => "gitrepositories",
        ("source.toolkit.fluxcd.io", "OCIRepository") => "ocirepositories",
        ("source.toolkit.fluxcd.io", "HelmRepository") => "helmrepositories",
        ("source.toolkit.fluxcd.io", "HelmChart") => "helmcharts",
        ("source.toolkit.fluxcd.io", "Bucket") => "buckets",
        ("source.toolkit.fluxcd.io", "ExternalArtifact") => "externalartifacts",
        ("source.extensions.fluxcd.io", "ArtifactGenerator") => "artifactgenerators",
        _ => return None,
    })
}

fn is_controller(api_version: &str, kind: &str) -> bool {
    matches!(
        (api_version.split('/').next().unwrap_or_default(), kind),
        ("argoproj.io", "Application")
            | ("kustomize.toolkit.fluxcd.io", "Kustomization")
            | ("helm.toolkit.fluxcd.io", "HelmRelease")
    )
}

/// What to trace for an open resource, or `None` when it has no Delivery section.
pub(in crate::inspector) fn target(
    resource: &ResourceSummary,
    uid: Option<String>,
) -> Option<DeliveryTraceTarget> {
    let namespace = resource.namespace.clone()?;
    let api_version = resource.api_version.as_deref();
    let (role, api_version) = if resource.dynamic == Some(true) {
        let version = api_version.filter(|version| is_controller(version, &resource.kind))?;
        (DeliveryTargetRole::Controller, version)
    } else {
        let version = workload_version(&resource.kind)?;
        if api_version.is_some_and(|listed| listed != version) {
            return None;
        }
        (DeliveryTargetRole::Workload, version)
    };
    Some(DeliveryTraceTarget {
        role,
        api_version: Some(api_version.to_owned()),
        kind: resource.kind.clone(),
        namespace: Some(namespace),
        name: resource.name.clone(),
        uid,
    })
}

/// The detail to open for a reference, or `None` when KubeCove has no page for its kind.
pub(in crate::inspector) fn object_resource(object: &DeliveryObjectRef) -> Option<ResourceSummary> {
    object.namespace.as_ref()?;
    let version = object.api_version.as_deref();
    // Only workloads are named without a version. Another built-in kind can be one of another group.
    let listed = version.or_else(|| workload_version(&object.kind));
    let (api_version, gitops) = match builtin_version(&object.kind) {
        Some(expected) if listed == Some(expected) => (expected, None),
        _ => {
            let api_version = version?;
            let (group, version) = api_version.split_once('/')?;
            let plural = gitops_plural(group, &object.kind)?;
            (api_version, Some((group, version, plural)))
        }
    };
    Some(ResourceSummary::from(ResourceFields {
        kind: object.kind.clone(),
        cluster: object.cluster.clone(),
        name: object.name.clone(),
        namespace: object.namespace.clone(),
        age: String::new(),
        api_version: Some(api_version.to_owned()),
        group: gitops.map(|(group, ..)| group.to_owned()),
        version: gitops.map(|(_, version, _)| version.to_owned()),
        plural: gitops.map(|(.., plural)| plural.to_owned()),
        namespaced: gitops.map(|_| true),
        dynamic: gitops.map(|_| true),
        health: Default::default(),
        health_assessment: Default::default(),
        created_at: None,
        status: None,
        ready: None,
        restarts: None,
        owner_ref: None,
        uid: object.uid.clone(),
        controller_owner: None,
        argo_app: None,
        helm_release: None,
        git_ops_ownership_partial: false,
        git_ops_owner: None,
        printer: None,
    }))
}

/// Whether a kind is Argo CD's or Flux's own, which lives beside its controller and not at the
/// destination.
pub(super) fn is_gitops(object: &DeliveryObjectRef) -> bool {
    let version = object.api_version.as_deref().unwrap_or_default();
    let group = version.split('/').next().unwrap_or_default();
    gitops_plural(group, &object.kind).is_some()
}

pub(super) fn same_object(a: &DeliveryObjectRef, b: &DeliveryObjectRef) -> bool {
    let group = |object: &DeliveryObjectRef, other: &DeliveryObjectRef| {
        let version = object.api_version.as_ref().or(other.api_version.as_ref());
        version.and_then(|version| version.split('/').next().map(str::to_owned))
    };
    a.cluster == b.cluster
        && a.kind == b.kind
        && a.namespace == b.namespace
        && a.name == b.name
        && group(a, b) == group(b, a)
}

pub(super) fn label(kind: &str, namespace: Option<&str>, name: &str) -> String {
    match namespace {
        Some(namespace) => format!("{kind} {namespace}/{name}"),
        None => format!("{kind} {name}"),
    }
}

pub(super) fn object_label(object: &DeliveryObjectRef) -> String {
    label(&object.kind, object.namespace.as_deref(), &object.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(api_version: Option<&str>, kind: &str) -> DeliveryObjectRef {
        DeliveryObjectRef {
            cluster: "production".into(),
            api_version: api_version.map(str::to_owned),
            kind: kind.into(),
            namespace: Some("shop".into()),
            name: "web".into(),
            uid: Some("uid-1".into()),
        }
    }

    #[test]
    fn a_reference_opens_only_the_kind_of_its_own_api_group() {
        let job = object_resource(&object(Some("batch/v1"), "Job")).unwrap();
        assert_eq!(
            (job.dynamic, job.api_version.as_deref()),
            (None, Some("batch/v1"))
        );
        let release = object_resource(&object(
            Some("helm.toolkit.fluxcd.io/v2beta2"),
            "HelmRelease",
        ))
        .unwrap();
        assert_eq!(release.cluster, "production");
        assert_eq!(
            release.api_version.as_deref(),
            Some("helm.toolkit.fluxcd.io/v2beta2")
        );
        assert_eq!(release.plural.as_deref(), Some("helmreleases"));
        assert_eq!(release.uid.as_deref(), Some("uid-1"));
        // The same kind names in another group are other objects.
        for (api_version, kind) in [
            ("helm.example.test/v1", "HelmRelease"),
            ("app.k8s.io/v1beta1", "Application"),
            ("serving.example.test/v1", "Deployment"),
        ] {
            assert!(object_resource(&object(Some(api_version), kind)).is_none());
        }
        assert!(object_resource(&object(None, "Job")).is_none());
        assert!(object_resource(&object(None, "Deployment")).is_some());
    }

    #[test]
    fn a_custom_application_has_no_delivery_section() {
        let resource = |api_version: &str| {
            let mut resource =
                object_resource(&object(Some("argoproj.io/v1alpha1"), "Application")).unwrap();
            resource.api_version = Some(api_version.into());
            resource
        };
        assert!(target(&resource("argoproj.io/v1alpha1"), None).is_some());
        assert!(target(&resource("app.k8s.io/v1beta1"), None).is_none());
    }
}
