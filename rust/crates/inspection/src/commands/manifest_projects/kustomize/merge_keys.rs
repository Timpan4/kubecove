//! Which lists a strategic merge combines by key, and by which one.
//!
//! Read from the `OpenAPI` schema built into kustomize v5.8.1 (Kubernetes 1.21): the lists with
//! `x-kubernetes-patch-strategy: merge`. Every other list is replaced as a whole.

use super::kinds::has_schema;

/// Lists of plain values merge by the value itself.
pub(super) const BY_VALUE: &[&str] = &[""];

/// Below a Pod spec.
const POD_SPEC_LISTS: &[(&str, &[&str])] = &[
    ("containers", &["name"]),
    ("containers[]/env", &["name"]),
    ("containers[]/ports", &["containerPort", "protocol"]),
    ("containers[]/volumeDevices", &["devicePath"]),
    ("containers[]/volumeMounts", &["mountPath"]),
    ("ephemeralContainers", &["name"]),
    ("ephemeralContainers[]/env", &["name"]),
    ("ephemeralContainers[]/volumeDevices", &["devicePath"]),
    ("ephemeralContainers[]/volumeMounts", &["mountPath"]),
    ("hostAliases", &["ip"]),
    ("imagePullSecrets", &["name"]),
    ("initContainers", &["name"]),
    ("initContainers[]/env", &["name"]),
    ("initContainers[]/ports", &["containerPort", "protocol"]),
    ("initContainers[]/volumeDevices", &["devicePath"]),
    ("initContainers[]/volumeMounts", &["mountPath"]),
    (
        "topologySpreadConstraints",
        &["topologyKey", "whenUnsatisfiable"],
    ),
    ("volumes", &["name"]),
];

/// Below the root of one kind.
const KIND_LISTS: &[(&str, &str, &[&str])] = &[
    ("Service", "spec/ports", &["port", "protocol"]),
    ("ServiceAccount", "secrets", &["name"]),
    ("Node", "spec/podCIDRs", BY_VALUE),
    ("CSINode", "spec/drivers", &["name"]),
    ("MutatingWebhookConfiguration", "webhooks", &["name"]),
    ("ValidatingWebhookConfiguration", "webhooks", &["name"]),
];

/// The merge rules for one kind of object.
#[derive(Debug, Clone, Copy)]
pub(super) struct MergeKeys<'a> {
    kind: &'a str,
    known: bool,
    pod_spec: Option<&'static str>,
}

impl<'a> MergeKeys<'a> {
    pub(super) fn new(api_version: &str, kind: &'a str) -> Self {
        let known = has_schema(api_version, kind);
        let pod_spec = match kind {
            "Pod" => Some("spec/"),
            "PodTemplate" => Some("template/spec/"),
            "Deployment"
            | "StatefulSet"
            | "DaemonSet"
            | "ReplicaSet"
            | "Job"
            | "ReplicationController" => Some("spec/template/spec/"),
            "CronJob" => Some("spec/jobTemplate/spec/template/spec/"),
            _ => None,
        };
        Self {
            kind,
            known,
            pod_spec: pod_spec.filter(|_| known),
        }
    }

    /// The merge keys of the list at `path`, such as `spec/template/spec/containers[]/env`.
    pub(super) fn of(&self, path: &str) -> Option<&'static [&'static str]> {
        if !self.known {
            return None;
        }
        if let Some(rest) = self.pod_spec.and_then(|root| path.strip_prefix(root))
            && let Some((_, keys)) = POD_SPEC_LISTS.iter().find(|(list, _)| *list == rest)
        {
            return Some(keys);
        }
        if let Some((_, _, keys)) = KIND_LISTS
            .iter()
            .find(|(kind, list, _)| *kind == self.kind && *list == path)
        {
            return Some(keys);
        }
        let ends_with = |list: &str| {
            path.strip_suffix(list)
                .is_some_and(|parent| parent.is_empty() || parent.ends_with('/'))
        };
        if ends_with("metadata/finalizers") {
            Some(BY_VALUE)
        } else if ends_with("metadata/ownerReferences") {
            Some(&["uid"])
        } else if ends_with("status/conditions") {
            Some(&["type"])
        } else {
            None
        }
    }
}
