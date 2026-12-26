//! Kustomize's built-in transformer configuration.
//!
//! Taken from `api/internal/konfig/builtinpluginconsts` of kustomize v5.8.1 (Apache-2.0,
//! The Kubernetes Authors). Keep the order and the oddities: both are visible in the output.

/// Where a transformer writes. Empty group, version or kind matches everything.
#[derive(Debug, Clone, Copy)]
pub(super) struct FieldSpec {
    pub path: &'static str,
    pub group: &'static str,
    pub version: &'static str,
    pub kind: &'static str,
    /// Creates the field when it is missing.
    pub create: bool,
}

const fn spec(
    path: &'static str,
    group: &'static str,
    version: &'static str,
    kind: &'static str,
    create: bool,
) -> FieldSpec {
    FieldSpec {
        path,
        group,
        version,
        kind,
        create,
    }
}

/// Besides `metadata.namespace`, which every namespaced object gets.
pub(super) const NAMESPACE_FIELDS: &[FieldSpec] = &[
    spec("metadata/name", "", "", "Namespace", true),
    spec(
        "spec/service/namespace",
        "apiregistration.k8s.io",
        "",
        "APIService",
        true,
    ),
    spec(
        "spec/conversion/webhook/clientConfig/service/namespace",
        "apiextensions.k8s.io",
        "",
        "CustomResourceDefinition",
        false,
    ),
];

/// `commonLabels` and `includeSelectors` write here and to `TEMPLATE_LABEL_FIELDS`.
pub(super) const SELECTOR_LABEL_FIELDS: &[FieldSpec] = &[
    spec("spec/selector", "", "v1", "Service", true),
    spec("spec/selector", "", "v1", "ReplicationController", true),
    spec("spec/selector/matchLabels", "", "", "Deployment", true),
    spec(
        "spec/template/spec/affinity/podAffinity/preferredDuringSchedulingIgnoredDuringExecution/podAffinityTerm/labelSelector/matchLabels",
        "apps",
        "",
        "Deployment",
        false,
    ),
    spec(
        "spec/template/spec/affinity/podAffinity/requiredDuringSchedulingIgnoredDuringExecution/labelSelector/matchLabels",
        "apps",
        "",
        "Deployment",
        false,
    ),
    spec(
        "spec/template/spec/affinity/podAntiAffinity/preferredDuringSchedulingIgnoredDuringExecution/podAffinityTerm/labelSelector/matchLabels",
        "apps",
        "",
        "Deployment",
        false,
    ),
    spec(
        "spec/template/spec/affinity/podAntiAffinity/requiredDuringSchedulingIgnoredDuringExecution/labelSelector/matchLabels",
        "apps",
        "",
        "Deployment",
        false,
    ),
    spec(
        "spec/template/spec/topologySpreadConstraints/labelSelector/matchLabels",
        "apps",
        "",
        "Deployment",
        false,
    ),
    spec("spec/selector/matchLabels", "", "", "ReplicaSet", true),
    spec("spec/selector/matchLabels", "", "", "DaemonSet", true),
    spec("spec/selector/matchLabels", "apps", "", "StatefulSet", true),
    spec(
        "spec/template/spec/affinity/podAffinity/preferredDuringSchedulingIgnoredDuringExecution/podAffinityTerm/labelSelector/matchLabels",
        "apps",
        "",
        "StatefulSet",
        false,
    ),
    spec(
        "spec/template/spec/affinity/podAffinity/requiredDuringSchedulingIgnoredDuringExecution/labelSelector/matchLabels",
        "apps",
        "",
        "StatefulSet",
        false,
    ),
    spec(
        "spec/template/spec/affinity/podAntiAffinity/preferredDuringSchedulingIgnoredDuringExecution/podAffinityTerm/labelSelector/matchLabels",
        "apps",
        "",
        "StatefulSet",
        false,
    ),
    spec(
        "spec/template/spec/affinity/podAntiAffinity/requiredDuringSchedulingIgnoredDuringExecution/labelSelector/matchLabels",
        "apps",
        "",
        "StatefulSet",
        false,
    ),
    spec(
        "spec/template/spec/topologySpreadConstraints/labelSelector/matchLabels",
        "apps",
        "",
        "StatefulSet",
        false,
    ),
    spec("spec/selector/matchLabels", "batch", "", "Job", false),
    spec(
        "spec/jobTemplate/spec/selector/matchLabels",
        "batch",
        "",
        "CronJob",
        false,
    ),
    spec(
        "spec/selector/matchLabels",
        "policy",
        "",
        "PodDisruptionBudget",
        false,
    ),
    spec(
        "spec/podSelector/matchLabels",
        "networking.k8s.io",
        "",
        "NetworkPolicy",
        false,
    ),
    spec(
        "spec/ingress/from/podSelector/matchLabels",
        "networking.k8s.io",
        "",
        "NetworkPolicy",
        false,
    ),
    spec(
        "spec/egress/to/podSelector/matchLabels",
        "networking.k8s.io",
        "",
        "NetworkPolicy",
        false,
    ),
];

/// `includeTemplates` writes here.
pub(super) const TEMPLATE_LABEL_FIELDS: &[FieldSpec] = &[
    spec("metadata/labels", "", "", "", true),
    spec(
        "spec/template/metadata/labels",
        "",
        "v1",
        "ReplicationController",
        true,
    ),
    spec("spec/template/metadata/labels", "", "", "Deployment", true),
    spec("spec/template/metadata/labels", "", "", "ReplicaSet", true),
    spec("spec/template/metadata/labels", "", "", "DaemonSet", true),
    spec(
        "spec/template/metadata/labels",
        "apps",
        "",
        "StatefulSet",
        true,
    ),
    spec(
        "spec/volumeClaimTemplates[]/metadata/labels",
        "apps",
        "",
        "StatefulSet",
        true,
    ),
    spec("spec/template/metadata/labels", "batch", "", "Job", true),
    spec(
        "spec/jobTemplate/metadata/labels",
        "batch",
        "",
        "CronJob",
        true,
    ),
    spec(
        "spec/jobTemplate/spec/template/metadata/labels",
        "batch",
        "",
        "CronJob",
        true,
    ),
];

/// `commonAnnotations` writes here.
pub(super) const ANNOTATION_FIELDS: &[FieldSpec] = &[
    spec("metadata/annotations", "", "", "", true),
    spec(
        "spec/template/metadata/annotations",
        "",
        "v1",
        "ReplicationController",
        true,
    ),
    spec(
        "spec/template/metadata/annotations",
        "",
        "",
        "Deployment",
        true,
    ),
    spec(
        "spec/template/metadata/annotations",
        "",
        "",
        "ReplicaSet",
        true,
    ),
    spec(
        "spec/template/metadata/annotations",
        "",
        "",
        "DaemonSet",
        true,
    ),
    spec(
        "spec/template/metadata/annotations",
        "",
        "",
        "StatefulSet",
        true,
    ),
    spec(
        "spec/template/metadata/annotations",
        "batch",
        "",
        "Job",
        true,
    ),
    spec(
        "spec/jobTemplate/metadata/annotations",
        "batch",
        "",
        "CronJob",
        true,
    ),
    spec(
        "spec/jobTemplate/spec/template/metadata/annotations",
        "batch",
        "",
        "CronJob",
        true,
    ),
];

/// `images` reads and writes these on every kind but a CRD.
pub(super) const IMAGE_FIELDS: &[FieldSpec] = &[
    spec("spec/containers[]/image", "", "", "", true),
    spec("spec/initContainers[]/image", "", "", "", true),
    spec("spec/volumes[]/image/reference", "", "", "", true),
    spec("spec/template/spec/containers[]/image", "", "", "", true),
    spec(
        "spec/template/spec/initContainers[]/image",
        "",
        "",
        "",
        true,
    ),
    spec(
        "spec/template/spec/volumes[]/image/reference",
        "",
        "",
        "",
        true,
    ),
];

/// `replicas` writes here.
pub(super) const REPLICA_FIELDS: &[FieldSpec] = &[
    spec("spec/replicas", "", "", "Deployment", true),
    spec("spec/replicas", "", "", "ReplicationController", true),
    spec("spec/replicas", "", "", "ReplicaSet", true),
    spec("spec/replicas", "", "", "StatefulSet", true),
];
