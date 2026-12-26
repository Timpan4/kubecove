use kube::api::ApiResource;

/// A built-in Kubernetes kind read through typed clients.
pub struct BuiltinKind {
    pub kind: &'static str,
    pub group: &'static str,
    pub version: &'static str,
    pub plural: &'static str,
    pub namespaced: bool,
    /// Listed by `list_resources` and served by details and YAML reads.
    pub table: bool,
    /// Accepted by selected-resource YAML apply (ADR 0006).
    pub apply: bool,
}

const fn entry(
    kind: &'static str,
    group: &'static str,
    version: &'static str,
    plural: &'static str,
    namespaced: bool,
    table: bool,
    apply: bool,
) -> BuiltinKind {
    BuiltinKind {
        kind,
        group,
        version,
        plural,
        namespaced,
        table,
        apply,
    }
}

pub const BUILTIN_KINDS: [BuiltinKind; 22] = [
    entry("Pod", "", "v1", "pods", true, true, true),
    entry("Service", "", "v1", "services", true, true, true),
    entry("ConfigMap", "", "v1", "configmaps", true, true, true),
    entry("Secret", "", "v1", "secrets", true, true, true),
    entry(
        "PersistentVolumeClaim",
        "",
        "v1",
        "persistentvolumeclaims",
        true,
        true,
        true,
    ),
    entry("Namespace", "", "v1", "namespaces", false, false, false),
    entry("Node", "", "v1", "nodes", false, true, true),
    entry(
        "PersistentVolume",
        "",
        "v1",
        "persistentvolumes",
        false,
        true,
        true,
    ),
    entry("Deployment", "apps", "v1", "deployments", true, true, true),
    entry("ReplicaSet", "apps", "v1", "replicasets", true, true, false),
    entry(
        "StatefulSet",
        "apps",
        "v1",
        "statefulsets",
        true,
        true,
        true,
    ),
    entry("DaemonSet", "apps", "v1", "daemonsets", true, true, true),
    entry(
        "Ingress",
        "networking.k8s.io",
        "v1",
        "ingresses",
        true,
        true,
        true,
    ),
    entry(
        "NetworkPolicy",
        "networking.k8s.io",
        "v1",
        "networkpolicies",
        true,
        true,
        false,
    ),
    entry(
        "EndpointSlice",
        "discovery.k8s.io",
        "v1",
        "endpointslices",
        true,
        false,
        false,
    ),
    entry("Job", "batch", "v1", "jobs", true, true, true),
    entry(
        "HorizontalPodAutoscaler",
        "autoscaling",
        "v2",
        "horizontalpodautoscalers",
        true,
        true,
        false,
    ),
    entry(
        "PodDisruptionBudget",
        "policy",
        "v1",
        "poddisruptionbudgets",
        true,
        true,
        false,
    ),
    entry(
        "ResourceQuota",
        "",
        "v1",
        "resourcequotas",
        true,
        true,
        false,
    ),
    entry("CronJob", "batch", "v1", "cronjobs", true, true, true),
    entry(
        "StorageClass",
        "storage.k8s.io",
        "v1",
        "storageclasses",
        false,
        true,
        true,
    ),
    entry(
        "CustomResourceDefinition",
        "apiextensions.k8s.io",
        "v1",
        "customresourcedefinitions",
        false,
        true,
        false,
    ),
];

pub fn builtin_kind(kind: &str) -> Option<&'static BuiltinKind> {
    BUILTIN_KINDS.iter().find(|entry| entry.kind == kind)
}

/// Kinds that a manifest Plan may create (ADR 0045). A kind of another API group with the same name
/// is not one of them.
pub fn manifest_can_create(group: &str, kind: &str) -> bool {
    matches!(
        (group, kind),
        (
            "",
            "Pod" | "Service" | "ConfigMap" | "PersistentVolumeClaim" | "Namespace"
        ) | ("apps", "Deployment" | "StatefulSet" | "DaemonSet")
            | ("batch", "Job" | "CronJob")
            | ("networking.k8s.io", "Ingress")
    )
}

/// Kinds that a manifest Plan may change (ADR 0045): those of the YAML apply, without Secret.
pub fn manifest_can_apply(group: &str, kind: &str) -> bool {
    kind != "Secret" && builtin_kind(kind).is_some_and(|entry| entry.group == group && entry.apply)
}

impl BuiltinKind {
    pub fn api_version(&self) -> String {
        if self.group.is_empty() {
            self.version.to_string()
        } else {
            format!("{}/{}", self.group, self.version)
        }
    }

    pub fn api_resource(&self) -> ApiResource {
        ApiResource {
            group: self.group.to_string(),
            version: self.version.to_string(),
            api_version: self.api_version(),
            kind: self.kind.to_string(),
            plural: self.plural.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use k8s_openapi::{NamespaceResourceScope, Resource};
    use std::any::TypeId;

    fn assert_matches<K: Resource>()
    where
        K::Scope: 'static,
    {
        let entry = builtin_kind(K::KIND).unwrap_or_else(|| panic!("{} missing", K::KIND));
        assert_eq!(entry.api_version(), K::API_VERSION, "{}", K::KIND);
        assert_eq!(entry.group, K::GROUP, "{}", K::KIND);
        assert_eq!(entry.plural, K::URL_PATH_SEGMENT, "{}", K::KIND);
        assert_eq!(
            entry.namespaced,
            TypeId::of::<K::Scope>() == TypeId::of::<NamespaceResourceScope>(),
            "{}",
            K::KIND
        );
    }

    #[test]
    fn every_entry_matches_the_kubernetes_api_definition() {
        use k8s_openapi::api::{apps::v1 as apps, batch::v1 as batch, core::v1 as core};
        use k8s_openapi::api::{discovery::v1 as discovery, networking::v1 as networking};
        use k8s_openapi::apiextensions_apiserver::pkg::apis::apiextensions::v1 as apiextensions;

        assert_matches::<core::Pod>();
        assert_matches::<core::Service>();
        assert_matches::<core::ConfigMap>();
        assert_matches::<core::Secret>();
        assert_matches::<core::PersistentVolumeClaim>();
        assert_matches::<core::Namespace>();
        assert_matches::<core::Node>();
        assert_matches::<core::PersistentVolume>();
        assert_matches::<apps::Deployment>();
        assert_matches::<apps::ReplicaSet>();
        assert_matches::<apps::StatefulSet>();
        assert_matches::<apps::DaemonSet>();
        assert_matches::<networking::Ingress>();
        assert_matches::<networking::NetworkPolicy>();
        let policy = builtin_kind("NetworkPolicy").unwrap();
        assert!(policy.table && !policy.apply);
        assert_matches::<discovery::EndpointSlice>();
        assert_matches::<batch::Job>();
        assert_matches::<batch::CronJob>();
        assert_matches::<k8s_openapi::api::autoscaling::v2::HorizontalPodAutoscaler>();
        assert_matches::<k8s_openapi::api::policy::v1::PodDisruptionBudget>();
        assert_matches::<core::ResourceQuota>();
        assert_matches::<k8s_openapi::api::storage::v1::StorageClass>();
        assert_matches::<apiextensions::CustomResourceDefinition>();
        // One assertion per entry above; a new entry needs its API definition here.
        assert_eq!(BUILTIN_KINDS.len(), 22);
    }
}
