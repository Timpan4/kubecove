//! Reference evidence comes from the already listed workload specs. Never retain
//! values or keys, or infer ownership from a reference.
use super::topology::{TopologyInputResource, topology_node_id};
use super::topology_network::selector_matches;
use crate::models::{TopologyReference, TopologyUsage as Usage};
use k8s_openapi::api::core::v1::{PodSpec, Service};
use std::collections::{BTreeMap, HashMap};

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
    // The references stay in the returned graph.
    input.references.shrink_to_fit();
}

struct SelectingService<'a> {
    name: &'a str,
    selector: &'a BTreeMap<String, String>,
}

/// Services by namespace and the key and value of one label they require.
type ServiceIndex<'a> = HashMap<(Option<&'a str>, &'a str, &'a str), Vec<SelectingService<'a>>>;

pub(super) fn services(pods: &mut [TopologyInputResource], services: &[Service]) {
    let services_by_label = index_by_required_label(services);
    if services_by_label.is_empty() {
        return;
    }

    // Replicas are listed next to each other with equal labels, so match each run once.
    let same_selection = |a: &TopologyInputResource, b: &TopologyInputResource| {
        a.summary.namespace == b.summary.namespace
            && a.summary.cluster == b.summary.cluster
            && a.labels == b.labels
    };
    for pod_run in pods.chunk_by_mut(same_selection) {
        let targets = service_targets(&services_by_label, &pod_run[0]);
        if targets.is_empty() {
            continue;
        }

        for pod in pod_run {
            // Only this pass adds Service evidence, so distinct targets cannot repeat.
            pod.references.reserve_exact(targets.len());
            pod.references
                .extend(targets.iter().map(|target| TopologyReference {
                    target: target.clone(),
                    usage: Usage::Service,
                }));
        }
    }
}

fn index_by_required_label(services: &[Service]) -> ServiceIndex<'_> {
    let mut services_by_label = ServiceIndex::new();
    for service in services {
        let Some(selector) = service.spec.as_ref().and_then(|s| s.selector.as_ref()) else {
            continue;
        };
        let Some((key, value)) = selector.first_key_value() else {
            continue;
        };

        if let Some(name) = service.metadata.name.as_deref() {
            services_by_label
                .entry((service.metadata.namespace.as_deref(), key, value))
                .or_default()
                .push(SelectingService { name, selector });
        }
    }

    services_by_label
}

/// Node ids of the Services that select `pod`, by name and without repeats.
fn service_targets(
    services_by_label: &ServiceIndex<'_>,
    pod: &TopologyInputResource,
) -> Vec<String> {
    let namespace = pod.summary.namespace.as_deref();
    let mut names: Vec<&str> = Vec::new();
    for (key, value) in &pod.labels {
        let candidates = services_by_label
            .get(&(namespace, key.as_str(), value.as_str()))
            .into_iter()
            .flatten();
        for service in candidates {
            // The index covers one required label only.
            if selector_matches(service.selector, &pod.labels) {
                names.push(service.name);
            }
        }
    }
    names.sort_unstable();
    names.dedup();

    names
        .into_iter()
        .filter(|name| !name.is_empty())
        .map(|name| topology_node_id(&pod.summary.cluster, "v1", "Service", namespace, name))
        .collect()
}
