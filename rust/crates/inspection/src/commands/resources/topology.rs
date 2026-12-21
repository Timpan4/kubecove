use super::{
    topology_collection::{collect_network_topology_inputs, collect_topology_inputs},
    topology_network::build_network_flow_topology,
};
use crate::commands::{
    BackendCancellationRegistry, ClusterAccess, ClusterLiveStore, FiniteRead, diagnostic_field,
    discovery::crd_resource_kinds, helpers::extract_owner_ref_summary,
};
use crate::models::AppErrorKind;
use crate::models::{
    AppError, DiscoveredResourceKind, OwnerReferenceSummary, ResourceSummary, ResourceTopology,
    TopologyEdge, TopologyNode, TopologyRelation,
};
use crate::runtime::State;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct TopologyInputResource {
    pub uid: String,
    pub references: Vec<crate::models::TopologyReference>,
    pub owner: Option<OwnerReferenceSummary>,
    pub labels: BTreeMap<String, String>,
    pub port_hints: Vec<String>,
    pub summary: ResourceSummary,
}

pub(super) const DEPLOYMENT_REVISION_LABEL: &str = "kubecove.dev/deployment-revision";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TopologyMode {
    Ownership,
    NetworkFlow,
}

impl TopologyMode {
    fn parse(mode: Option<String>) -> Result<Self, AppError> {
        match mode.as_deref().unwrap_or("ownership") {
            "ownership" => Ok(Self::Ownership),
            "networkFlow" => Ok(Self::NetworkFlow),
            value => Err(AppError::new(
                format!("unsupported topology mode: {value}"),
                AppErrorKind::Validation,
            )),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Ownership => "ownership",
            Self::NetworkFlow => "networkFlow",
        }
    }
}

pub(crate) fn topology_node_id(
    cluster: &str,
    api_version: &str,
    kind: &str,
    namespace: Option<&str>,
    name: &str,
) -> String {
    format!(
        "{}:{}:{}:{}:{}",
        cluster,
        api_version,
        kind,
        namespace.unwrap_or(""),
        name
    )
}

fn topology_edge_id(source: &str, target: &str, relation: TopologyRelation) -> String {
    format!("{source}=>{target}:{relation:?}")
}

fn selectable_kind(kind: &str) -> bool {
    kind != "EndpointSlice"
}

// Some operators omit the controller flag. Keep the controller when present
// and only choose a non-controller if it is the sole declared owner.
pub(super) fn topology_owner(metadata: &ObjectMeta) -> Option<OwnerReferenceSummary> {
    extract_owner_ref_summary(metadata).or_else(|| {
        let [owner] = metadata.owner_references.as_deref()? else {
            return None;
        };
        Some(OwnerReferenceSummary {
            api_version: owner.api_version.clone(),
            kind: owner.kind.clone(),
            name: owner.name.clone(),
            uid: owner.uid.clone(),
        })
    })
}

pub(crate) fn input_with_summary(
    metadata: &ObjectMeta,
    summary: ResourceSummary,
) -> TopologyInputResource {
    TopologyInputResource {
        references: Vec::new(),
        uid: metadata.uid.clone().unwrap_or_default(),
        owner: topology_owner(metadata),
        labels: metadata.labels.clone().unwrap_or_default(),
        port_hints: Vec::new(),
        summary,
    }
}

pub(super) fn input_node_id(input: &TopologyInputResource) -> String {
    topology_node_id(
        &input.summary.cluster,
        input.summary.api_version.as_deref().unwrap_or("v1"),
        &input.summary.kind,
        input.summary.namespace.as_deref(),
        &input.summary.name,
    )
}

pub(super) fn node_from_input(input: &TopologyInputResource) -> TopologyNode {
    TopologyNode {
        references: Vec::new(),
        id: input_node_id(input),
        kind: input.summary.kind.clone(),
        name: input.summary.name.clone(),
        namespace: input.summary.namespace.clone(),
        status: input.summary.status.clone(),
        health: input.summary.health,
        port_hints: input.port_hints.clone(),
        selectable: selectable_kind(&input.summary.kind),
        deployment_revision: input
            .labels
            .get(DEPLOYMENT_REVISION_LABEL)
            .and_then(|revision| revision.parse().ok()),
        summary: input.summary.clone(),
    }
}

/// Edges between resources, by their position in the deduplicated input list.
#[derive(Default)]
struct IndexEdges {
    edges: Vec<(usize, usize, TopologyRelation)>,
    seen: HashSet<(usize, usize, TopologyRelation)>,
}

impl IndexEdges {
    fn push(&mut self, source: usize, target: usize, relation: TopologyRelation) {
        if self.seen.insert((source, target, relation)) {
            self.edges.push((source, target, relation));
        }
    }
}

pub fn build_resource_topology(inputs: Vec<TopologyInputResource>) -> ResourceTopology {
    // Each node id is built once. Later passes refer to resources by position,
    // and every summary moves into its node instead of being cloned.
    let mut keyed: Vec<(String, TopologyInputResource)> = inputs
        .into_iter()
        .filter(|input| !is_ownership_noise(input))
        .map(|input| (input_node_id(&input), input))
        .collect();
    // Ascending ids; for a repeated id the last input wins, as a map insert would.
    keyed.sort_by(|a, b| a.0.cmp(&b.0));
    keyed.dedup_by(|later, kept| {
        let duplicate = later.0 == kept.0;
        if duplicate {
            std::mem::swap(later, kept);
        }
        duplicate
    });
    let (ids, inputs): (Vec<String>, Vec<TopologyInputResource>) = keyed.into_iter().unzip();

    // The last resource carrying a uid owns it, matching map-insert order.
    let index_by_uid: HashMap<&str, usize> = inputs
        .iter()
        .enumerate()
        .filter(|(_, input)| !input.uid.is_empty())
        .map(|(index, input)| (input.uid.as_str(), index))
        .collect();

    let mut edges = IndexEdges::default();
    let mut warnings = Vec::new();
    for (target, input) in inputs.iter().enumerate() {
        let Some(owner) = &input.owner else {
            continue;
        };
        let Some(&source) = index_by_uid.get(owner.uid.as_str()) else {
            warnings.push(format!(
                "{} {}/{} references owner {}/{} outside the loaded topology",
                input.summary.kind,
                input.summary.namespace.as_deref().unwrap_or("<cluster>"),
                input.summary.name,
                owner.kind,
                owner.name
            ));
            continue;
        };
        edges.push(source, target, TopologyRelation::Owns);
    }
    add_statefulset_pvc_edges(&inputs, &index_by_uid, &mut edges);

    let mut edges: Vec<TopologyEdge> = edges
        .edges
        .into_iter()
        .map(|(source, target, relation)| TopologyEdge {
            id: topology_edge_id(&ids[source], &ids[target], relation),
            source: ids[source].clone(),
            target: ids[target].clone(),
            relation,
        })
        .collect();
    edges.sort_by(|a, b| a.id.cmp(&b.id));
    warnings.sort();

    // Sort positions, not nodes, so the sort never moves whole summaries.
    let mut order: Vec<usize> = (0..inputs.len()).collect();
    order.sort_by(|&a, &b| {
        let (a, b) = (&inputs[a].summary, &inputs[b].summary);
        topology_kind_rank(&a.kind)
            .cmp(&topology_kind_rank(&b.kind))
            .then_with(|| a.namespace.cmp(&b.namespace))
            .then_with(|| a.name.cmp(&b.name))
    });
    let mut slots: Vec<Option<(String, TopologyInputResource)>> =
        ids.into_iter().zip(inputs).map(Some).collect();
    let nodes = order
        .into_iter()
        .filter_map(|index| slots[index].take())
        .map(|(id, input)| node_from_owned_input(id, input))
        .collect();

    ResourceTopology {
        nodes,
        edges,
        warnings,
    }
}

fn node_from_owned_input(id: String, input: TopologyInputResource) -> TopologyNode {
    let TopologyInputResource {
        labels,
        port_hints,
        summary,
        ..
    } = input;
    TopologyNode {
        id,
        references: input.references,
        kind: summary.kind.clone(),
        name: summary.name.clone(),
        namespace: summary.namespace.clone(),
        status: summary.status.clone(),
        health: summary.health,
        port_hints,
        selectable: selectable_kind(&summary.kind),
        deployment_revision: labels
            .get(DEPLOYMENT_REVISION_LABEL)
            .and_then(|revision| revision.parse().ok()),
        summary,
    }
}

fn is_ownership_noise(input: &TopologyInputResource) -> bool {
    input.summary.kind == "ConfigMap" && input.summary.name == "kube-root-ca.crt"
}

pub(super) fn push_edge(
    edges: &mut Vec<TopologyEdge>,
    edge_keys: &mut HashSet<String>,
    source: String,
    target: String,
    relation: TopologyRelation,
) {
    let id = topology_edge_id(&source, &target, relation);
    if edge_keys.insert(id.clone()) {
        edges.push(TopologyEdge {
            id,
            source,
            target,
            relation,
        });
    }
}

pub(super) fn topology_kind_rank(kind: &str) -> usize {
    match kind {
        "Deployment" | "DaemonSet" | "StatefulSet" | "CronJob" | "Service" | "Ingress"
        | "ConfigMap" | "Secret" => 0,
        "ReplicaSet" | "Job" => 1,
        "EndpointSlice" | "Pod" => 2,
        "PersistentVolumeClaim" => 3,
        _ => 4,
    }
}

fn add_statefulset_pvc_edges(
    inputs: &[TopologyInputResource],
    index_by_uid: &HashMap<&str, usize>,
    edges: &mut IndexEdges,
) {
    let statefulsets: HashSet<(&str, &str)> = inputs
        .iter()
        .filter(|input| input.summary.kind == "StatefulSet")
        .filter_map(|input| {
            Some((
                input.summary.namespace.as_deref()?,
                input.summary.name.as_str(),
            ))
        })
        .collect();

    // A claim named `<template>-<pod>` belongs to the first StatefulSet Pod, in
    // input order, whose name follows one of the claim's dashes. Index those Pods
    // by namespace and name, keeping the earliest input position for each key.
    let mut pod_owners: HashMap<(&str, &str), (usize, &OwnerReferenceSummary)> = HashMap::new();
    for (position, pod) in inputs.iter().enumerate() {
        if pod.summary.kind != "Pod" {
            continue;
        }
        let (Some(namespace), Some(owner)) = (pod.summary.namespace.as_deref(), &pod.owner) else {
            continue;
        };
        if owner.kind == "StatefulSet" && statefulsets.contains(&(namespace, owner.name.as_str())) {
            pod_owners
                .entry((namespace, pod.summary.name.as_str()))
                .or_insert((position, owner));
        }
    }

    for (target, pvc) in inputs.iter().enumerate() {
        if pvc.summary.kind != "PersistentVolumeClaim" {
            continue;
        }
        let Some(namespace) = pvc.summary.namespace.as_deref() else {
            continue;
        };
        let claim = pvc.summary.name.as_str();
        let Some((_, owner)) = claim
            .match_indices('-')
            .filter_map(|(dash, _)| pod_owners.get(&(namespace, &claim[dash + 1..])))
            .min_by_key(|(position, _)| *position)
        else {
            continue;
        };
        if let Some(&source) = index_by_uid.get(owner.uid.as_str()) {
            edges.push(source, target, TopologyRelation::Creates);
        }
    }
}

pub async fn resource_topology_from(
    access: &ClusterAccess,
    cluster_context: String,
    namespaces: Vec<String>,
    mode: Option<String>,
    custom_resource_kinds: Option<Vec<DiscoveredResourceKind>>,
    custom_resource_kinds_are_present: bool,
) -> Result<ResourceTopology, AppError> {
    for namespace in &namespaces {
        crate::commands::helpers::validate_namespace(Some(namespace))?;
    }
    let mode = TopologyMode::parse(mode)?;
    let client = access.read_client(&cluster_context).await?;
    match mode {
        TopologyMode::Ownership => {
            let custom_resource_kinds = match custom_resource_kinds {
                Some(kinds) => kinds,
                None => crd_resource_kinds(client.clone()).await?,
            };
            ownership_from(
                client,
                &cluster_context,
                &namespaces,
                async { Ok(custom_resource_kinds) },
                custom_resource_kinds_are_present,
            )
            .await
        }
        TopologyMode::NetworkFlow => {
            let inputs =
                collect_network_topology_inputs(client, &cluster_context, &namespaces).await?;
            Ok(build_network_flow_topology(inputs))
        }
    }
}

async fn ownership_from(
    client: kube::Client,
    cluster_context: &str,
    namespaces: &[String],
    custom_resource_kinds: impl Future<Output = Result<Vec<DiscoveredResourceKind>, AppError>>,
    custom_resource_kinds_are_present: bool,
) -> Result<ResourceTopology, AppError> {
    let collection = Box::pin(collect_topology_inputs(
        client,
        cluster_context,
        namespaces,
        custom_resource_kinds,
        custom_resource_kinds_are_present,
    ))
    .await?;
    let mut topology = build_resource_topology(collection.resources);
    topology.warnings.extend(collection.warnings);
    topology.warnings.sort();
    topology.warnings.dedup();
    Ok(topology)
}

pub async fn list_resource_topology(
    cluster_context: String,
    namespaces: Vec<String>,
    mode: Option<String>,
    kubeconfig_env_var: Option<String>,
    request_id: Option<String>,
    cancel_scope: Option<String>,
    live_store: State<'_, ClusterLiveStore>,
    cancellations: State<'_, BackendCancellationRegistry>,
) -> Result<Arc<ResourceTopology>, AppError> {
    let mode = TopologyMode::parse(mode)?;
    let namespace_count = namespaces.len();
    FiniteRead::new("list_resource_topology")
        .label("context", &cluster_context)
        .label("namespaces", namespaces.join(","))
        .label("mode", mode.as_str())
        .cancellable(&cancellations, cancel_scope, request_id)
        .run(
            async {
                let access = ClusterAccess::resolve(kubeconfig_env_var.as_deref())?;
                let source_key = access.source_key().to_string();
                for namespace in &namespaces {
                    crate::commands::helpers::validate_namespace(Some(namespace))?;
                }
                let store = live_store.inner().clone();
                live_store
                    .topology(
                        source_key,
                        cluster_context.clone(),
                        namespaces.clone(),
                        mode.as_str().to_owned(),
                        move || async move {
                            let client = access.read_client(&cluster_context).await?;
                            match mode {
                                TopologyMode::NetworkFlow => Ok(build_network_flow_topology(
                                    collect_network_topology_inputs(
                                        client,
                                        &cluster_context,
                                        &namespaces,
                                    )
                                    .await?,
                                )),
                                TopologyMode::Ownership => {
                                    // Join the table's in-flight presence scan while native workloads load.
                                    let kinds = async {
                                        crate::commands::discovery::present_for_scope(
                                            access,
                                            &store,
                                            cluster_context.clone(),
                                            namespaces.clone(),
                                        )
                                        .await
                                        .map(Arc::unwrap_or_clone)
                                    };
                                    Box::pin(ownership_from(
                                        client,
                                        &cluster_context,
                                        &namespaces,
                                        kinds,
                                        true,
                                    ))
                                    .await
                                }
                            }
                        },
                    )
                    .await
            },
            |topology| {
                vec![
                    diagnostic_field("mode", mode.as_str()),
                    diagnostic_field("namespaces", namespace_count),
                    diagnostic_field("nodes", topology.nodes.len()),
                    diagnostic_field("edges", topology.edges.len()),
                    diagnostic_field("warnings", topology.warnings.len()),
                ]
            },
        )
        .await
}
