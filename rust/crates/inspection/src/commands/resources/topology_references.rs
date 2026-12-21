//! Reference evidence comes from the already listed workload specs. Never retain
//! values or keys, or infer ownership from a reference.
use super::topology::{TopologyInputResource, topology_node_id};
use crate::models::{TopologyReference, TopologyUsage as Usage};
use k8s_openapi::api::core::v1::{PodSpec, Service};
use std::collections::HashMap;

fn add(input: &mut TopologyInputResource, kind: &str, name: &str, usage: Usage) {
    if name.is_empty() || (kind == "ConfigMap" && name == "kube-root-ca.crt") {
        return;
    }
    let target = topology_node_id(
        &input.summary.cluster,
        "v1",
        kind,
        input.summary.namespace.as_deref(),
        name,
    );
    if !input
        .references
        .iter()
        .any(|r| r.target == target && r.usage == usage)
    {
        input.references.push(TopologyReference { target, usage });
    }
}

pub(super) fn spec(input: &mut TopologyInputResource, pod: &PodSpec) {
    for container in pod
        .containers
        .iter()
        .chain(pod.init_containers.iter().flatten())
    {
        for source in container.env_from.iter().flatten() {
            if let Some(cm) = &source.config_map_ref {
                add(input, "ConfigMap", &cm.name, Usage::Environment);
            }
            if let Some(secret) = &source.secret_ref {
                add(input, "Secret", &secret.name, Usage::Environment);
            }
        }
        for source in container
            .env
            .iter()
            .flatten()
            .filter_map(|v| v.value_from.as_ref())
        {
            if let Some(cm) = &source.config_map_key_ref {
                add(input, "ConfigMap", &cm.name, Usage::Environment);
            }
            if let Some(secret) = &source.secret_key_ref {
                add(input, "Secret", &secret.name, Usage::Environment);
            }
        }
    }
    for volume in pod.volumes.iter().flatten() {
        if let Some(cm) = &volume.config_map {
            add(input, "ConfigMap", &cm.name, Usage::Files);
        }
        if let Some(name) = volume
            .secret
            .as_ref()
            .and_then(|s| s.secret_name.as_deref())
        {
            add(input, "Secret", name, Usage::Files);
        }
        if let Some(pvc) = &volume.persistent_volume_claim {
            add(
                input,
                "PersistentVolumeClaim",
                &pvc.claim_name,
                Usage::Storage,
            );
        }
        for source in volume
            .projected
            .iter()
            .flat_map(|p| p.sources.iter().flatten())
        {
            if let Some(cm) = &source.config_map {
                add(input, "ConfigMap", &cm.name, Usage::Files);
            }
            if let Some(secret) = &source.secret {
                add(input, "Secret", &secret.name, Usage::Files);
            }
        }
    }
    for secret in pod.image_pull_secrets.iter().flatten() {
        add(input, "Secret", &secret.name, Usage::ImagePull);
    }
}

// Index selectors by one required label, then check every requirement on candidates.
pub(super) fn services(pods: &mut [TopologyInputResource], services: &[Service]) {
    let mut by_label = HashMap::new();
    for service in services {
        let Some(selector) = service.spec.as_ref().and_then(|s| s.selector.as_ref()) else {
            continue;
        };
        let Some((key, value)) = selector.first_key_value() else {
            continue;
        };
        if let Some(name) = service.metadata.name.as_deref() {
            by_label
                .entry((service.metadata.namespace.as_deref(), key, value))
                .or_insert_with(Vec::new)
                .push((name, selector));
        }
    }
    if by_label.is_empty() {
        return;
    }
    for pod in pods {
        let mut matched = Vec::new();
        for (key, value) in &pod.labels {
            if let Some(services) = by_label.get(&(pod.summary.namespace.as_deref(), key, value)) {
                for (name, selector) in services {
                    if selector.iter().all(|(k, v)| pod.labels.get(k) == Some(v)) {
                        matched.push(*name);
                    }
                }
            }
        }
        matched.sort_unstable();
        for name in matched {
            add(pod, "Service", name, Usage::Service);
        }
    }
}
