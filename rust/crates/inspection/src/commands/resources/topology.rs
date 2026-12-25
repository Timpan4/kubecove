use super::{
    topology_collection::{collect_network_topology_inputs, collect_topology_inputs},
    topology_network::build_network_flow_topology,
    topology_rows::{TopologyLink, TopologyRows, sorted_edges},
};
use crate::commands::{
    BackendCancellationRegistry, ClusterAccess, ClusterLiveStore, FiniteRead, ListClient,
    diagnostic_field, discovery::crd_resource_kinds,
};
use crate::models::AppErrorKind;
use crate::models::{
    AppError, DiscoveredResourceKind, OwnerReferenceSummary, ResourceSummary, ResourceTopology,
    TopologyNode, TopologyRelation, topology_workloads,
};
use crate::runtime::State;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::{ObjectMeta, OwnerReference};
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
    // `concat` sizes the string once; ids are long and kept for every node and edge.
    [
        cluster,
        ":",
        api_version,
        ":",
        kind,
        ":",
        namespace.unwrap_or(""),
        ":",
        name,
    ]
    .concat()
}

pub(super) fn topology_edge_id(source: &str, target: &str, relation: TopologyRelation) -> String {
    let relation_name = match relation {
        TopologyRelation::Owns => "Owns",
        TopologyRelation::Creates => "Creates",
        TopologyRelation::RoutesTo => "RoutesTo",
        TopologyRelation::Selects => "Selects",
        TopologyRelation::Targets => "Targets",
    };

    [source, "=>", target, ":", relation_name].concat()
}

fn selectable_kind(kind: &str) -> bool {
    kind != "EndpointSlice"
}

// Some operators omit the controller flag. Keep the controller when present
// and only choose a non-controller if it is the sole declared owner.
fn topology_owner_index(owners: &[OwnerReference]) -> Option<usize> {
    owners
        .iter()
        .position(|owner| owner.controller == Some(true))
        .or((owners.len() == 1).then_some(0))
}

fn owner_summary(owner: OwnerReference) -> OwnerReferenceSummary {
    OwnerReferenceSummary {
        api_version: owner.api_version,
        kind: owner.kind,
        name: owner.name,
        uid: owner.uid,
    }
}

pub(super) fn topology_owner(metadata: &ObjectMeta) -> Option<OwnerReferenceSummary> {
    let owners = metadata.owner_references.as_deref()?;
    topology_owner_index(owners).map(|index| owner_summary(owners[index].clone()))
}

/// Moves identity out of metadata that `summary` was already built from.
pub(super) fn input_from_owned_metadata(
    metadata: &mut ObjectMeta,
    summary: ResourceSummary,
) -> TopologyInputResource {
    let owner = metadata.owner_references.take().and_then(|mut owners| {
        let index = topology_owner_index(&owners)?;
        Some(owner_summary(owners.swap_remove(index)))
    });

    TopologyInputResource {
        references: Vec::new(),
        uid: metadata.uid.take().unwrap_or_default(),
        owner,
        labels: metadata.labels.take().unwrap_or_default(),
        port_hints: Vec::new(),
        summary,
    }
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

#[cfg(test)]
pub(super) fn node_from_input(input: &TopologyInputResource) -> TopologyNode {
    node_from_owned_input(input_node_id(input), input.clone())
}

pub fn build_resource_topology(mut inputs: Vec<TopologyInputResource>) -> ResourceTopology {
    inputs.retain(|input| !is_ownership_noise(input));
    let rows = TopologyRows::new(inputs);
    let owner_positions = owner_positions(&rows);

    let mut warnings = Vec::new();
    let mut links = ownership_links(&rows, &owner_positions, &mut warnings);
    add_statefulset_pvc_links(&rows, &owner_positions, &mut links);
    warnings.sort();

    let order = rows.display_order(0..rows.len());
    let placed = PlacedLinks::new(&rows, &links, &order);
    let edges = sorted_edges(links, |position| rows.id(position));
    let nodes = rows.into_nodes(&order);
    let workloads = topology_workloads(
        &nodes,
        placed.owners.into_iter(),
        placed.references.into_iter(),
    );

    ResourceTopology {
        nodes,
        edges,
        warnings,
        workloads,
    }
}

/// Links and usage references as places in the display order, kept from before the rows
/// move into nodes.
struct PlacedLinks {
    owners: Vec<(usize, usize)>,
    references: Vec<(usize, usize)>,
}

impl PlacedLinks {
    fn new(rows: &TopologyRows, links: &[TopologyLink], order: &[usize]) -> Self {
        let mut places = vec![0; rows.len()];
        for (place, &position) in order.iter().enumerate() {
            places[position] = place;
        }

        let owners = links
            .iter()
            .map(|link| (places[link.source], places[link.target]))
            .collect();
        let mut references = Vec::new();
        for (position, input) in rows.inputs().enumerate() {
            references.extend(input.references.iter().filter_map(|reference| {
                let target = rows.position(&reference.target)?;
                Some((places[position], places[target]))
            }));
        }

        Self { owners, references }
    }
}

/// Each resource declares one owner, so these links never repeat.
fn ownership_links(
    rows: &TopologyRows,
    owner_positions: &[Option<usize>],
    warnings: &mut Vec<String>,
) -> Vec<TopologyLink> {
    let mut links = Vec::with_capacity(rows.len());
    for (position, input) in rows.inputs().enumerate() {
        let Some(owner) = &input.owner else {
            continue;
        };

        if let Some(owner_position) = owner_positions[position] {
            links.push(TopologyLink {
                source: owner_position,
                target: position,
                relation: TopologyRelation::Owns,
            });
        } else {
            warnings.push(format!(
                "{} {}/{} references owner {}/{} outside the loaded topology",
                input.summary.kind,
                input.summary.namespace.as_deref().unwrap_or("<cluster>"),
                input.summary.name,
                owner.kind,
                owner.name
            ));
        }
    }

    links
}

/// The position of the resource that carries each resource's owner uid. The last
/// resource carrying a uid owns it, matching map-insert order.
fn owner_positions(rows: &TopologyRows) -> Vec<Option<usize>> {
    let DeclaredOwners {
        slot_by_uid,
        slot_by_position,
    } = DeclaredOwners::collect(rows);

    let mut position_by_slot: Vec<Option<usize>> = vec![None; slot_by_uid.len()];
    for (position, input) in rows.inputs().enumerate() {
        if !input.uid.is_empty()
            && let Some(&slot) = slot_by_uid.get(input.uid.as_str())
        {
            position_by_slot[slot] = Some(position);
        }
    }

    slot_by_position
        .into_iter()
        .map(|slot| slot.and_then(|slot| position_by_slot[slot]))
        .collect()
}

/// The distinct owner uids, numbered by slot. Siblings share an owner, so these
/// are far fewer than the resources.
struct DeclaredOwners<'a> {
    slot_by_uid: HashMap<&'a str, usize>,
    /// The slot of each resource's owner.
    slot_by_position: Vec<Option<usize>>,
}

impl<'a> DeclaredOwners<'a> {
    fn collect(rows: &'a TopologyRows) -> Self {
        let mut slot_by_uid: HashMap<&str, usize> = HashMap::new();
        let mut slot_by_position = Vec::with_capacity(rows.len());

        // Siblings are often neighbours, so a repeated uid skips the map.
        let mut previous: Option<(&str, usize)> = None;
        for input in rows.inputs() {
            let Some(owner) = &input.owner else {
                slot_by_position.push(None);
                continue;
            };

            let uid = owner.uid.as_str();
            let slot = match previous {
                Some((previous_uid, slot)) if previous_uid == uid => slot,
                _ => {
                    let next_slot = slot_by_uid.len();
                    *slot_by_uid.entry(uid).or_insert(next_slot)
                }
            };
            previous = Some((uid, slot));
            slot_by_position.push(Some(slot));
        }

        Self {
            slot_by_uid,
            slot_by_position,
        }
    }
}

pub(super) fn node_from_owned_input(id: String, input: TopologyInputResource) -> TopologyNode {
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

/// Links each claim named `<template>-<pod>` to the owner of its `StatefulSet` Pod.
fn add_statefulset_pvc_links(
    rows: &TopologyRows,
    owner_positions: &[Option<usize>],
    links: &mut Vec<TopologyLink>,
) {
    let pod_positions = statefulset_pod_positions(rows);
    if pod_positions.is_empty() {
        return;
    }

    for (position, pvc) in rows.inputs().enumerate() {
        if pvc.summary.kind != "PersistentVolumeClaim" {
            continue;
        }
        let Some(namespace) = pvc.summary.namespace.as_deref() else {
            continue;
        };

        // Template and Pod names hold dashes too, so the Pod name may follow any
        // dash. The first matching Pod by position wins.
        let claim_name = pvc.summary.name.as_str();
        let owner_position = claim_name
            .match_indices('-')
            .filter_map(|(dash, _)| pod_positions.get(&(namespace, &claim_name[dash + 1..])))
            .min()
            .and_then(|&pod_position| owner_positions[pod_position]);

        if let Some(owner_position) = owner_position {
            links.push(TopologyLink {
                source: owner_position,
                target: position,
                relation: TopologyRelation::Creates,
            });
        }
    }
}

type NamespaceAndName<'a> = (&'a str, &'a str);

/// The earliest position of each Pod that a loaded `StatefulSet` owns.
fn statefulset_pod_positions(rows: &TopologyRows) -> HashMap<NamespaceAndName<'_>, usize> {
    let mut pod_positions = HashMap::new();

    let statefulsets: HashSet<NamespaceAndName<'_>> = rows
        .inputs()
        .filter(|input| input.summary.kind == "StatefulSet")
        .filter_map(|input| {
            Some((
                input.summary.namespace.as_deref()?,
                input.summary.name.as_str(),
            ))
        })
        .collect();
    if statefulsets.is_empty() {
        return pod_positions;
    }

    for (position, pod) in rows.inputs().enumerate() {
        if pod.summary.kind != "Pod" {
            continue;
        }
        let (Some(namespace), Some(owner)) = (pod.summary.namespace.as_deref(), &pod.owner) else {
            continue;
        };

        if owner.kind == "StatefulSet" && statefulsets.contains(&(namespace, owner.name.as_str())) {
            pod_positions
                .entry((namespace, pod.summary.name.as_str()))
                .or_insert(position);
        }
    }

    pod_positions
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
    let client = access.list_client(&cluster_context).await?;
    match mode {
        TopologyMode::Ownership => {
            let custom_resource_kinds = match custom_resource_kinds {
                Some(kinds) => kinds,
                None => crd_resource_kinds(client.client().clone()).await?,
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
    client: ListClient,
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
                let access = ClusterAccess::resolve(kubeconfig_env_var.as_deref())?
                    .sharing_lists(&live_store);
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
                            let client = access.list_client(&cluster_context).await?;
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
