use super::topology::{TopologyInputResource, topology_node_id};
use super::topology_rows::{TopologyLink, TopologyRows, topology_edge};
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
    let NetworkLinker {
        links,
        unlisted_ids,
        included,
        typed_services,
        mut warnings,
        ..
    } = link_network(&rows, &services, &ingress_backends, &endpoint_slices);

    let edges = network_edges(&rows, links, &unlisted_ids);
    warnings.extend(collection_warnings);
    warnings.sort();
    warnings.dedup();

    let order = rows.display_order((0..rows.len()).filter(|&position| included[position]));
    let mut nodes = rows.into_nodes(&order);
    // Network flow labels Service nodes with their type; the summary keeps the shared status.
    for (node, &position) in nodes.iter_mut().zip(&order) {
        if let Some(service_index) = typed_services[position] {
            node.status = Some(services[service_index].service_type.clone());
        }
    }

    ResourceTopology {
        nodes,
        edges,
        warnings,
    }
}

/// Edges in id order, without repeats.
fn network_edges(
    rows: &TopologyRows,
    links: Vec<TopologyLink>,
    unlisted_ids: &[String],
) -> Vec<TopologyEdge> {
    let end_id = |link_end: usize| match link_end.checked_sub(rows.len()) {
        Some(unlisted_index) => unlisted_ids[unlisted_index].as_str(),
        None => rows.id(link_end),
    };

    let mut edges: Vec<TopologyEdge> = links
        .into_iter()
        .map(|link| topology_edge(end_id(link.source), end_id(link.target), link.relation))
        .collect();
    edges.sort_by(|a, b| a.id.cmp(&b.id));
    edges.dedup_by(|later, kept| later.id == kept.id);
    edges.shrink_to_fit();

    edges
}

fn link_network<'a>(
    rows: &'a TopologyRows,
    services: &[NetworkService],
    ingress_backends: &[NetworkIngressBackend],
    endpoint_slices: &[NetworkEndpointSlice],
) -> NetworkLinker<'a> {
    let slices_by_service = slices_by_service(endpoint_slices);
    let pod_positions = namespaced_pod_positions(rows);
    let selector_pods = selector_pods(rows, &pod_positions, services, &slices_by_service);

    let mut linker = NetworkLinker::new(rows);
    for backend in ingress_backends {
        linker.link_ingress_backend(backend);
    }
    for (service_index, service) in services.iter().enumerate() {
        let service_slices = slices_by_service
            .get(&(service.namespace.as_str(), service.name.as_str()))
            .map_or(&[][..], Vec::as_slice);
        linker.link_service(service_index, service, service_slices, &selector_pods);
    }
    for slice in endpoint_slices
        .iter()
        .filter(|slice| slice.service_name.is_none())
    {
        linker.warnings.push(format!(
            "EndpointSlice {}/{} has no service-name label",
            slice.namespace, slice.name
        ));
    }

    linker
}

/// Collects edges and node membership by position in `rows`. A link end at or past
/// the row count indexes `unlisted_ids`, for a linked resource that was not collected.
struct NetworkLinker<'a> {
    rows: &'a TopologyRows,
    cluster: &'a str,
    links: Vec<TopologyLink>,
    unlisted_ids: Vec<String>,
    /// Whether each position becomes a node.
    included: Vec<bool>,
    /// The Service entry that labels each included position.
    typed_services: Vec<Option<usize>>,
    warnings: Vec<String>,
}

impl<'a> NetworkLinker<'a> {
    fn new(rows: &'a TopologyRows) -> Self {
        let included = rows
            .inputs()
            .map(|input| matches!(input.summary.kind.as_str(), "Ingress" | "Service"))
            .collect();
        let cluster = rows
            .inputs()
            .next()
            .map_or("", |input| input.summary.cluster.as_str());

        Self {
            rows,
            cluster,
            links: Vec::new(),
            unlisted_ids: Vec::new(),
            included,
            typed_services: vec![None; rows.len()],
            warnings: Vec::new(),
        }
    }

    fn resource_id(&self, kind: &str, api_version: &str, namespace: &str, name: &str) -> String {
        topology_node_id(self.cluster, api_version, kind, Some(namespace), name)
    }

    /// The position of a collected resource, or an end past the rows for its bare id.
    fn link_end(&mut self, id: String) -> usize {
        if let Some(position) = self.rows.position(&id) {
            return position;
        }

        let unlisted_end = self.rows.len() + self.unlisted_ids.len();
        self.unlisted_ids.push(id);
        unlisted_end
    }

    fn link_ingress_backend(&mut self, backend: &NetworkIngressBackend) {
        let ingress_position = self.rows.position(&self.resource_id(
            "Ingress",
            "networking.k8s.io/v1",
            &backend.namespace,
            &backend.ingress_name,
        ));
        let service_position = self.rows.position(&self.resource_id(
            "Service",
            "v1",
            &backend.namespace,
            &backend.service_name,
        ));

        match (ingress_position, service_position) {
            (Some(source), Some(target)) => self.links.push(TopologyLink {
                source,
                target,
                relation: TopologyRelation::RoutesTo,
            }),
            (Some(_), None) => self.warnings.push(format!(
                "Ingress {}/{} routes to missing Service/{}",
                backend.namespace, backend.ingress_name, backend.service_name
            )),
            (None, _) => {}
        }
    }

    /// Links a Service to its `EndpointSlices`, or to the Pods it selects when it has none.
    fn link_service(
        &mut self,
        service_index: usize,
        service: &NetworkService,
        service_slices: &[&NetworkEndpointSlice],
        selector_pods: &SelectorPods<'_>,
    ) {
        let service_id = self.resource_id("Service", "v1", &service.namespace, &service.name);
        let service_end = self.link_end(service_id);
        if self.included.get(service_end) == Some(&true) {
            self.typed_services[service_end] = Some(service_index);
        }

        let lacks_expected_pods = if service_slices.is_empty() {
            !self.link_selected_pods(service_end, service, selector_pods)
        } else {
            let slice_pods = self.link_slices(service_end, service_slices);
            slice_pods.any_named && !slice_pods.any_linked
        };

        if service.service_type == "ExternalName" {
            return;
        }

        if service_slices.is_empty() && service.selector.is_empty() {
            self.warnings.push(format!(
                "Service {}/{} has no selector or EndpointSlice targets",
                service.namespace, service.name
            ));
        } else if lacks_expected_pods {
            self.warnings.push(format!(
                "Service {}/{} has no matching Pod endpoints",
                service.namespace, service.name
            ));
        }
    }

    /// Links a Service to its slices, and each slice to its collected Pods.
    fn link_slices(
        &mut self,
        service_end: usize,
        service_slices: &[&NetworkEndpointSlice],
    ) -> SlicePods {
        let mut slice_pods = SlicePods::default();
        for slice in service_slices {
            let slice_id = self.resource_id(
                "EndpointSlice",
                "discovery.k8s.io/v1",
                &slice.namespace,
                &slice.name,
            );
            let slice_end = self.link_end(slice_id);
            if let Some(included) = self.included.get_mut(slice_end) {
                *included = true;
                self.links.push(TopologyLink {
                    source: service_end,
                    target: slice_end,
                    relation: TopologyRelation::Targets,
                });
            }

            for pod_name in &slice.target_pods {
                slice_pods.any_named = true;
                let pod_id = self.resource_id("Pod", "v1", &slice.namespace, pod_name);
                if let Some(pod_position) = self.rows.position(&pod_id) {
                    slice_pods.any_linked = true;
                    self.included[pod_position] = true;
                    self.links.push(TopologyLink {
                        source: slice_end,
                        target: pod_position,
                        relation: TopologyRelation::Targets,
                    });
                }
            }
        }

        slice_pods
    }

    /// Returns whether the selector matched any Pod.
    fn link_selected_pods(
        &mut self,
        service_end: usize,
        service: &NetworkService,
        selector_pods: &SelectorPods<'_>,
    ) -> bool {
        let Some(pod_runs) = selector_candidates(selector_pods, service) else {
            return false;
        };

        let mut any_linked = false;
        for &pod_run in pod_runs {
            if !selector_matches(&service.selector, &self.rows.input(pod_run[0]).labels) {
                continue;
            }

            any_linked = true;
            self.links.reserve(pod_run.len());
            for &pod_position in pod_run {
                self.included[pod_position] = true;
                self.links.push(TopologyLink {
                    source: service_end,
                    target: pod_position,
                    relation: TopologyRelation::Selects,
                });
            }
        }

        any_linked
    }
}

/// The Pods that the slices of one Service target.
#[derive(Default)]
struct SlicePods {
    any_named: bool,
    any_linked: bool,
}

/// `EndpointSlices` by the namespace and name of their Service.
type SlicesByService<'a> = HashMap<(&'a str, &'a str), Vec<&'a NetworkEndpointSlice>>;

fn slices_by_service(endpoint_slices: &[NetworkEndpointSlice]) -> SlicesByService<'_> {
    let mut slices_by_service = SlicesByService::new();
    for slice in endpoint_slices {
        if let Some(service_name) = slice.service_name.as_deref() {
            slices_by_service
                .entry((&slice.namespace, service_name))
                .or_default()
                .push(slice);
        }
    }

    slices_by_service
}

fn namespaced_pod_positions(rows: &TopologyRows) -> Vec<usize> {
    rows.inputs()
        .enumerate()
        .filter(|(_, input)| input.summary.kind == "Pod" && input.summary.namespace.is_some())
        .map(|(position, _)| position)
        .collect()
}

/// Runs of neighbouring Pods with equal labels, by namespace and one required label.
type SelectorPods<'a> = HashMap<(&'a str, &'a str, &'a str), Vec<&'a [usize]>>;

/// Indexes Pods by the labels that Services without `EndpointSlices` select on.
fn selector_pods<'a>(
    rows: &'a TopologyRows,
    pod_positions: &'a [usize],
    services: &'a [NetworkService],
    slices_by_service: &SlicesByService<'_>,
) -> SelectorPods<'a> {
    let mut selector_pods = SelectorPods::new();
    for service in services {
        let namespace = service.namespace.as_str();
        if !slices_by_service.contains_key(&(namespace, service.name.as_str())) {
            for (key, value) in &service.selector {
                selector_pods.entry((namespace, key, value)).or_default();
            }
        }
    }
    if selector_pods.is_empty() {
        return selector_pods;
    }

    // Replicas are neighbours with equal labels, so each run is matched once.
    let same_labels = |&a: &usize, &b: &usize| {
        let (a, b) = (rows.input(a), rows.input(b));
        a.summary.namespace == b.summary.namespace && a.labels == b.labels
    };
    for pod_run in pod_positions.chunk_by(same_labels) {
        let first_pod = rows.input(pod_run[0]);
        let namespace = first_pod.summary.namespace.as_deref().unwrap_or_default();
        for (key, value) in &first_pod.labels {
            if let Some(pod_runs) = selector_pods.get_mut(&(namespace, key, value)) {
                pod_runs.push(pod_run);
            }
        }
    }

    selector_pods
}

/// The runs under the selector's rarest label, or `None` for an empty selector.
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
        .min_by_key(|pod_runs| pod_runs.len())
}

pub(super) fn selector_matches(
    selector: &BTreeMap<String, String>,
    labels: &BTreeMap<String, String>,
) -> bool {
    selector
        .iter()
        .all(|(key, value)| labels.get(key) == Some(value))
}
