//! Built-in API versions that Kubernetes deprecated or removes.
//!
//! From the generated `prerelease-lifecycle` files of `k8s.io/api`, `apiextensions` and
//! `kube-aggregator`, and the deprecated API migration guide. Kinds that are never stored, such as
//! reviews, are left out. Alpha versions are listed only where Kubernetes declares their end.

/// The last Kubernetes minor that the table was checked against. Later minors in it are planned.
pub(super) const LAST_MINOR: u16 = 38;

pub(super) struct Change {
    pub group: &'static str,
    pub version: &'static str,
    pub kind: &'static str,
    pub deprecated: u16,
    pub removed: Option<u16>,
    pub replacement: Option<(&'static str, &'static str)>,
    /// People and charts write the kind. Controllers write the others, so no manifest of them
    /// can name an old version once the API server stops serving it.
    pub authored: bool,
}

impl Change {
    pub fn api_version(&self) -> String {
        format!("{}/{}", self.group, self.version)
    }
}

type Replacement = Option<(&'static str, &'static str)>;
/// Group, version, deprecated, removed, replacement and kinds.
type Row = (
    &'static str,
    &'static str,
    u16,
    Option<u16>,
    Replacement,
    &'static [&'static str],
);

const ADMISSION: &str = "admissionregistration.k8s.io";
const APPS: &str = "apps";
const CERTIFICATES: &str = "certificates.k8s.io";
const COORDINATION: &str = "coordination.k8s.io";
const EXTENSIONS: &str = "extensions";
const FLOW: &str = "flowcontrol.apiserver.k8s.io";
const NETWORKING: &str = "networking.k8s.io";
const RBAC: &str = "rbac.authorization.k8s.io";
const RESOURCE: &str = "resource.k8s.io";
const SCHEDULING: &str = "scheduling.k8s.io";
const STORAGE: &str = "storage.k8s.io";

const VALIDATING_POLICY: &[&str] = &[
    "ValidatingAdmissionPolicy",
    "ValidatingAdmissionPolicyBinding",
];
const MUTATING_POLICY: &[&str] = &["MutatingAdmissionPolicy", "MutatingAdmissionPolicyBinding"];
const FLOW_KINDS: &[&str] = &["FlowSchema", "PriorityLevelConfiguration"];
const RESOURCE_KINDS: &[&str] = &[
    "DeviceClass",
    "ResourceClaim",
    "ResourceClaimTemplate",
    "ResourceSlice",
];

/// Kinds that controllers and kubelets write.
const GENERATED: &[&str] = &[
    "CSINode",
    "CSIStorageCapacity",
    "CertificateSigningRequest",
    "ControllerRevision",
    "EndpointSlice",
    "Event",
    "IPAddress",
    "Lease",
    "LeaseCandidate",
    "PodCertificateRequest",
    "ReplicaSet",
    "ResourceSlice",
    "StorageVersionMigration",
    "VolumeAttachment",
];

#[rustfmt::skip]
const ROWS: &[Row] = &[
    (EXTENSIONS, "v1beta1", 8, Some(16), Some((APPS, "v1")), &["DaemonSet", "Deployment", "ReplicaSet"]),
    (EXTENSIONS, "v1beta1", 9, Some(16), Some((NETWORKING, "v1")), &["NetworkPolicy"]),
    (EXTENSIONS, "v1beta1", 14, Some(22), Some((NETWORKING, "v1")), &["Ingress"]),
    (APPS, "v1beta1", 8, Some(16), Some((APPS, "v1")), &["ControllerRevision", "Deployment", "StatefulSet"]),
    (APPS, "v1beta2", 9, Some(16), Some((APPS, "v1")), &["ControllerRevision", "DaemonSet", "Deployment", "ReplicaSet", "StatefulSet"]),
    (ADMISSION, "v1beta1", 16, Some(22), Some((ADMISSION, "v1")), &["MutatingWebhookConfiguration", "ValidatingWebhookConfiguration"]),
    (ADMISSION, "v1alpha1", 29, Some(32), Some((ADMISSION, "v1")), VALIDATING_POLICY),
    (ADMISSION, "v1beta1", 31, Some(34), Some((ADMISSION, "v1")), VALIDATING_POLICY),
    (ADMISSION, "v1alpha1", 35, None, Some((ADMISSION, "v1")), MUTATING_POLICY),
    (ADMISSION, "v1beta1", 37, Some(40), Some((ADMISSION, "v1")), MUTATING_POLICY),
    ("apiextensions.k8s.io", "v1beta1", 16, Some(22), Some(("apiextensions.k8s.io", "v1")), &["CustomResourceDefinition"]),
    ("apiregistration.k8s.io", "v1beta1", 19, Some(22), Some(("apiregistration.k8s.io", "v1")), &["APIService"]),
    ("autoscaling", "v2beta1", 22, Some(25), Some(("autoscaling", "v2")), &["HorizontalPodAutoscaler"]),
    ("autoscaling", "v2beta2", 23, Some(26), Some(("autoscaling", "v2")), &["HorizontalPodAutoscaler"]),
    ("batch", "v1beta1", 21, Some(25), Some(("batch", "v1")), &["CronJob"]),
    (CERTIFICATES, "v1beta1", 19, Some(22), Some((CERTIFICATES, "v1")), &["CertificateSigningRequest"]),
    (CERTIFICATES, "v1alpha1", 34, Some(37), Some((CERTIFICATES, "v1")), &["ClusterTrustBundle"]),
    (CERTIFICATES, "v1beta1", 37, Some(40), Some((CERTIFICATES, "v1")), &["ClusterTrustBundle", "PodCertificateRequest"]),
    (COORDINATION, "v1beta1", 19, Some(22), Some((COORDINATION, "v1")), &["Lease"]),
    (COORDINATION, "v1alpha2", 35, None, None, &["LeaseCandidate"]),
    (COORDINATION, "v1beta1", 36, Some(39), None, &["LeaseCandidate"]),
    ("discovery.k8s.io", "v1beta1", 21, Some(25), Some(("discovery.k8s.io", "v1")), &["EndpointSlice"]),
    ("events.k8s.io", "v1beta1", 22, Some(25), Some(("events.k8s.io", "v1")), &["Event"]),
    (FLOW, "v1beta1", 23, Some(26), Some((FLOW, "v1")), FLOW_KINDS),
    (FLOW, "v1beta2", 26, Some(29), Some((FLOW, "v1")), FLOW_KINDS),
    (FLOW, "v1beta3", 29, Some(32), Some((FLOW, "v1")), FLOW_KINDS),
    (NETWORKING, "v1beta1", 19, Some(22), Some((NETWORKING, "v1")), &["Ingress", "IngressClass"]),
    (NETWORKING, "v1beta1", 34, Some(37), Some((NETWORKING, "v1")), &["IPAddress", "ServiceCIDR"]),
    ("node.k8s.io", "v1beta1", 22, Some(25), Some(("node.k8s.io", "v1")), &["RuntimeClass"]),
    ("policy", "v1beta1", 21, Some(25), Some(("policy", "v1")), &["PodDisruptionBudget"]),
    ("policy", "v1beta1", 21, Some(25), None, &["PodSecurityPolicy"]),
    (RBAC, "v1beta1", 17, Some(22), Some((RBAC, "v1")), &["ClusterRole", "ClusterRoleBinding", "Role", "RoleBinding"]),
    (RESOURCE, "v1beta1", 35, Some(38), Some((RESOURCE, "v1")), RESOURCE_KINDS),
    (RESOURCE, "v1beta2", 36, Some(39), Some((RESOURCE, "v1")), RESOURCE_KINDS),
    (RESOURCE, "v1alpha3", 36, None, Some((RESOURCE, "v1")), &["DeviceTaintRule"]),
    (RESOURCE, "v1beta2", 39, Some(42), Some((RESOURCE, "v1")), &["DeviceTaintRule"]),
    (SCHEDULING, "v1beta1", 14, Some(22), Some((SCHEDULING, "v1")), &["PriorityClass"]),
    (STORAGE, "v1alpha1", 21, Some(24), Some((STORAGE, "v1")), &["CSIStorageCapacity", "VolumeAttachment"]),
    (STORAGE, "v1beta1", 17, Some(22), Some((STORAGE, "v1")), &["CSINode"]),
    (STORAGE, "v1beta1", 19, Some(22), Some((STORAGE, "v1")), &["CSIDriver", "StorageClass", "VolumeAttachment"]),
    (STORAGE, "v1beta1", 24, Some(27), Some((STORAGE, "v1")), &["CSIStorageCapacity"]),
    (STORAGE, "v1alpha1", 32, Some(35), Some((STORAGE, "v1")), &["VolumeAttributesClass"]),
    (STORAGE, "v1beta1", 34, Some(37), Some((STORAGE, "v1")), &["VolumeAttributesClass"]),
    ("storagemigration.k8s.io", "v1beta1", 37, Some(40), Some(("storagemigration.k8s.io", "v1")), &["StorageVersionMigration"]),
];

/// Everything that is deprecated or removed at `target`.
pub(super) fn changes(target: u16) -> impl Iterator<Item = Change> {
    ROWS.iter()
        .filter(move |(_, _, deprecated, ..)| *deprecated <= target)
        .flat_map(
            |&(group, version, deprecated, removed, replacement, kinds)| {
                kinds.iter().map(move |kind| Change {
                    group,
                    version,
                    kind,
                    deprecated,
                    removed,
                    replacement,
                    authored: !GENERATED.contains(kind),
                })
            },
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    // Failure mode: an edit repeats a kind, or gives it an end before its deprecation or a
    // replacement that is removed as well.
    #[test]
    fn the_table_names_each_version_of_a_kind_once() {
        let all: Vec<Change> = changes(u16::MAX).collect();
        let names: BTreeSet<_> = all
            .iter()
            .map(|change| (change.group, change.version, change.kind))
            .collect();
        assert_eq!(names.len(), all.len());
        for change in &all {
            let name = format!("{} {}", change.api_version(), change.kind);
            assert!(
                change
                    .removed
                    .is_none_or(|removed| removed > change.deprecated),
                "{name}"
            );
            assert!(
                change.replacement.is_none_or(|(group, version)| {
                    !names.contains(&(group, version, change.kind))
                }),
                "{name}"
            );
        }
    }
}
