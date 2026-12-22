use super::topology::{TopologyInputResource, topology_node_id};
use super::topology_rows::{TopologyRows, topology_edge};
use crate::models::{ResourceTopology, TopologyEdge, TopologyRelation};
use std::collections::{BTreeMap, HashMap};

#[derive(Debug, Clone)]
pub(crate) struct NetworkService {
    pub namespace: String,
    pub name: String,
    pub service_type: String,
    pub selector: BTreeMap<String, String>,
}

#[derive(Debug, Clone)]
pub(crate) struct NetworkIngressBackend {
    pub namespace: String,
    pub ingress_name: String,
    pub service_name: String,
}

#[derive(Debug, Clone)]
pub(crate) struct NetworkEndpointSlice {
    pub namespace: String,
    pub name: String,
    pub service_name: Option<String>,
    pub target_pods: Vec<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct NetworkTopologyInputs {
    pub resources: Vec<TopologyInputResource>,
    pub services: Vec<NetworkService>,
    pub ingress_backends: Vec<NetworkIngressBackend>,
    pub endpoint_slices: Vec<NetworkEndpointSlice>,
    pub warnings: Vec<String>,
}

pub(crate) fn build_network_flow_topology(inputs: NetworkTopologyInputs) -> ResourceTopology {
    let NetworkTopologyInputs {
        mut resources,
        services,
        ingress_backends,
        endpoint_slices,
        warnings: collection_warnings,
    } = inputs;
    // Reference evidence belongs to the ownership graph only.
    for input in &mut resources {
        input.references.clear();
    }
    let rows = TopologyRows::new(resources);
    let NetworkLinks {
        links,
        unlisted,
        included,
        typed_services,
        mut warnings,
    } = link_network(&rows, &services, &ingress_backends, &endpoint_slices);

    let id = |end: usize| match end.checked_sub(rows.len()) {
        Some(index) => unlisted[index].as_str(),
        None => rows.id(end),
    };
    let mut edges: Vec<TopologyEdge> = links
        .into_iter()
        .map(|(source, target, relation)| topology_edge(id(source), id(target), relation))
        .collect();
    edges.sort_by(|a, b| a.id.cmp(&b.id));
    edges.dedup_by(|later, kept| later.id == kept.id);
    edges.shrink_to_fit();
    warnings.extend(collection_warnings);
    warnings.sort();
    warnings.dedup();

    let order = rows.display_order((0..rows.len()).filter(|&position| included[position]));
    let mut nodes = rows.into_nodes(&order);
    // Network flow labels Service nodes with their type; the summary keeps the shared status.
    for (node, &position) in nodes.iter_mut().zip(&order) {
        if let Some(service) = typed_services[position] {
            node.status = Some(services[service].service_type.clone());
        }
    }

    ResourceTopology {
        nodes,
        edges,
        warnings,
    }
}

/// Edges and node membership by position in the rows. A link end at or past the
/// row count indexes `unlisted`, for a linked resource that was not collected.
struct NetworkLinks {
    links: Vec<(usize, usize, TopologyRelation)>,
    unlisted: Vec<String>,
    included: Vec<bool>,
    /// The Service entry that labels each included position.
    typed_services: Vec<Option<usize>>,
    warnings: Vec<String>,
}

fn link_network(
    rows: &TopologyRows,
    services: &[NetworkService],
    ingress_backends: &[NetworkIngressBackend],
    endpoint_slices: &[NetworkEndpointSlice],
) -> NetworkLinks {
    let mut links = Vec::new();
    let mut unlisted = Vec::new();
    let mut warnings = Vec::new();
    let mut typed_services = vec![None; rows.len()];
    let mut included: Vec<bool> = rows
        .inputs()
        .map(|input| matches!(input.summary.kind.as_str(), "Ingress" | "Service"))
        .collect();
    let cluster = rows
        .inputs()
        .next()
        .map_or("", |input| input.summary.cluster.as_str());
    let resource_id = |kind: &str, api_version: &str, namespace: &str, name: &str| {
        topology_node_id(cluster, api_version, kind, Some(namespace), name)
    };

    let mut slices_by_service: HashMap<(&str, &str), Vec<&NetworkEndpointSlice>> = HashMap::new();
    for slice in endpoint_slices {
        if let Some(service_name) = slice.service_name.as_deref() {
            slices_by_service
                .entry((&slice.namespace, service_name))
                .or_default()
                .push(slice);
        }
    }

    let pods: Vec<usize> = rows
        .inputs()
        .enumerate()
        .filter(|(_, input)| input.summary.kind == "Pod" && input.summary.namespace.is_some())
        .map(|(position, _)| position)
        .collect();
    let mut selector_pods = SelectorPods::new();
    for service in services {
        let namespace = service.namespace.as_str();
        if !slices_by_service.contains_key(&(namespace, service.name.as_str())) {
            for (key, value) in &service.selector {
                selector_pods.entry((namespace, key, value)).or_default();
            }
        }
    }
    if !selector_pods.is_empty() {
        // Replicas are neighbours with equal labels, so each run is matched once.
        let same_labels = |&a: &usize, &b: &usize| {
            let (a, b) = (rows.input(a), rows.input(b));
            a.summary.namespace == b.summary.namespace && a.labels == b.labels
        };
        for run in pods.chunk_by(same_labels) {
            let pod = rows.input(run[0]);
            let namespace = pod.summary.namespace.as_deref().unwrap_or_default();
            for (key, value) in &pod.labels {
                if let Some(runs) = selector_pods.get_mut(&(namespace, key, value)) {
                    runs.push(run);
                }
            }
        }
    }

    for backend in ingress_backends {
        let ingress = rows.position(&resource_id(
            "Ingress",
            "networking.k8s.io/v1",
            &backend.namespace,
            &backend.ingress_name,
        ));
        let service = rows.position(&resource_id(
            "Service",
            "v1",
            &backend.namespace,
            &backend.service_name,
        ));
        match (ingress, service) {
            (Some(ingress), Some(service)) => {
                links.push((ingress, service, TopologyRelation::RoutesTo));
            }
            (Some(_), None) => warnings.push(format!(
                "Ingress {}/{} routes to missing Service/{}",
                backend.namespace, backend.ingress_name, backend.service_name
            )),
            (None, _) => {}
        }
    }

    // The position of a collected resource, or an end past the rows for its bare id.
    let mut link_end = |id: String| {
        rows.position(&id).unwrap_or_else(|| {
            unlisted.push(id);
            rows.len() + unlisted.len() - 1
        })
    };
    for (index, service) in services.iter().enumerate() {
        let service_end = link_end(resource_id(
            "Service",
            "v1",
            &service.namespace,
            &service.name,
        ));
        if included.get(service_end) == Some(&true) {
            typed_services[service_end] = Some(index);
        }
        let service_slices = slices_by_service
            .get(&(service.namespace.as_str(), service.name.as_str()))
            .map_or(&[][..], Vec::as_slice);

        let mut has_linked_pod = false;
        let mut has_pod_targets = false;
        for slice in service_slices {
            let slice_end = link_end(resource_id(
                "EndpointSlice",
                "discovery.k8s.io/v1",
                &slice.namespace,
                &slice.name,
            ));
            if let Some(included) = included.get_mut(slice_end) {
                *included = true;
                links.push((service_end, slice_end, TopologyRelation::Targets));
            }

            for pod_name in &slice.target_pods {
                has_pod_targets = true;
                let pod_id = resource_id("Pod", "v1", &slice.namespace, pod_name);
                if let Some(pod) = rows.position(&pod_id) {
                    included[pod] = true;
                    has_linked_pod = true;
                    links.push((slice_end, pod, TopologyRelation::Targets));
                }
            }
        }

        if service_slices.is_empty()
            && let Some(runs) = selector_candidates(&selector_pods, service)
        {
            for &run in runs {
                if !selector_matches(&service.selector, &rows.input(run[0]).labels) {
                    continue;
                }
                has_linked_pod = true;
                links.reserve(run.len());
                for &pod in run {
                    included[pod] = true;
                    links.push((service_end, pod, TopologyRelation::Selects));
                }
            }
        }

        if service.service_type == "ExternalName" {
            continue;
        }

        if service_slices.is_empty() && service.selector.is_empty() {
            warnings.push(format!(
                "Service {}/{} has no selector or EndpointSlice targets",
                service.namespace, service.name
            ));
        } else if (service_slices.is_empty() || has_pod_targets) && !has_linked_pod {
            warnings.push(format!(
                "Service {}/{} has no matching Pod endpoints",
                service.namespace, service.name
            ));
        }
    }

    for slice in endpoint_slices
        .iter()
        .filter(|slice| slice.service_name.is_none())
    {
        warnings.push(format!(
            "EndpointSlice {}/{} has no service-name label",
            slice.namespace, slice.name
        ));
    }

    NetworkLinks {
        links,
        unlisted,
        included,
        typed_services,
        warnings,
    }
}

/// Runs of neighbouring Pods with equal labels, by namespace and one required label.
type SelectorPods<'a> = HashMap<(&'a str, &'a str, &'a str), Vec<&'a [usize]>>;

fn selector_candidates<'index, 'pods>(
    index: &'index SelectorPods<'pods>,
    service: &'pods NetworkService,
) -> Option<&'index [&'pods [usize]]> {
    let namespace = service.namespace.as_str();
    service
        .selector
        .iter()
        .map(|(key, value)| {
            index
                .get(&(namespace, key, value))
                .map_or(&[][..], Vec::as_slice)
        })
        .min_by_key(|runs| runs.len())
}

fn selector_matches(
    selector: &BTreeMap<String, String>,
    labels: &BTreeMap<String, String>,
) -> bool {
    selector
        .iter()
        .all(|(key, value)| labels.get(key) == Some(value))
}
