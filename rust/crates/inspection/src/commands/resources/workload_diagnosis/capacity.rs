//! Node allocatable against the requests already on each node, for the resources one Pod asks for.
//!
//! This compares amounts. It does not apply taints, affinity or volume topology, so it can say
//! that no node has enough left but never that a node will take the Pod.
use super::Reads;
use super::requests::{Amounts, RequestSpec, display, pod_requests};
use crate::commands::quantity::Quantity;
use crate::models::{AppError, DeliveryGapReason, NodeAmount, NodeCapacity, NodeRoom};
use k8s_openapi::api::core::v1::{Node, Pod};
use kube::api::{Api, ListParams};
use kubecove_kube::commands::list_projection::Typed;
use serde::Deserialize;
use serde::de::IgnoredAny;
use std::collections::BTreeMap;

pub(crate) const MAX_NODES: usize = 1000;
const MAX_PODS: usize = 10_000;
pub(crate) const SHOWN_NODES: usize = 10;
/// Kubernetes counts each Pod against the node's `pods` allocatable.
pub(crate) const PODS: &str = "pods";

#[derive(Clone, Default, Deserialize)]
pub(crate) struct NodeSpec {
    unschedulable: Option<bool>,
}

#[derive(Clone, Default, Deserialize)]
pub(crate) struct NodeStatus {
    allocatable: Option<BTreeMap<String, String>>,
}

type NodeRow = Typed<Node, NodeStatus, NodeSpec>;
type PodRow = Typed<Pod, IgnoredAny, RequestSpec>;

/// Requests per node name. A node is `None` when one of its Pods has an unreadable amount.
pub(crate) type Requested = BTreeMap<String, Option<Amounts>>;

pub(crate) async fn read(
    reads: &mut Reads,
    wanted: &Amounts,
) -> Result<Option<NodeCapacity>, AppError> {
    let nodes: Api<Node> = Api::all(reads.client.clone());
    let nodes = reads
        .list::<_, NodeRow>(nodes, ListParams::default(), MAX_NODES, "Nodes")
        .await?;
    let Some(nodes) = nodes else {
        return Ok(None);
    };
    if !nodes.complete {
        reads.gap(
            DeliveryGapReason::Truncated,
            format!("Nodes: only {MAX_NODES} were read, so capacity is not summarized."),
            None,
        );
        return Ok(None);
    }
    let (requested, pods_read) = requested(reads).await?.unzip();
    Ok(Some(summarize(
        &nodes.items,
        requested.as_ref(),
        pods_read,
        wanted,
    )))
}

/// Requests per node, with the number of Pods they were read from.
pub(crate) async fn requested(reads: &mut Reads) -> Result<Option<(Requested, usize)>, AppError> {
    // Finished Pods hold no requests, and an unassigned Pod holds none on any node.
    let assigned = "spec.nodeName!=,status.phase!=Succeeded,status.phase!=Failed";
    let pods: Api<Pod> = Api::all(reads.client.clone());
    let what = "Pods in all namespaces, for the requests on each node";
    let pods = reads
        .list::<_, PodRow>(pods, ListParams::default().fields(assigned), MAX_PODS, what)
        .await?;
    let pods = match pods {
        Some(pods) if !pods.complete => {
            reads.gap(
                DeliveryGapReason::Truncated,
                format!("{what}: more than {MAX_PODS} exist, so they are not summed."),
                None,
            );
            None
        }
        pods => pods.map(|pods| pods.items),
    };
    let requested = pods.map(|pods| (requested_by_node(&pods), pods.len()));
    let mut sums = requested.iter().flat_map(|(by_node, _)| by_node.values());
    if sums.any(Option::is_none) {
        reads.gap(
            DeliveryGapReason::Unavailable,
            "Requests on some nodes: a Pod has an amount that could not be parsed.".into(),
            None,
        );
    }
    Ok(requested)
}

fn requested_by_node(pods: &[PodRow]) -> Requested {
    let one = Quantity::parse("1").unwrap_or_default();
    let mut nodes = Requested::new();
    for spec in pods.iter().filter_map(|pod| pod.spec.as_ref()) {
        let Some(node) = spec.node_name.clone().filter(|name| !name.is_empty()) else {
            continue;
        };
        let sum = nodes.entry(node).or_insert_with(|| Some(Amounts::new()));
        match (sum.as_mut(), pod_requests(spec)) {
            (Some(sum), Some(mut pod)) => {
                pod.amounts.insert(PODS.into(), one);
                for (resource, amount) in pod.amounts {
                    let total = sum.entry(resource).or_default();
                    *total = *total + amount;
                }
            }
            _ => *sum = None,
        }
    }
    nodes
}

/// One resource on one node.
pub(crate) struct Room {
    pub(crate) allocatable: Quantity,
    pub(crate) requested: Option<Quantity>,
    pub(crate) wanted: Quantity,
}

impl Room {
    fn left(&self) -> Option<Quantity> {
        self.requested.map(|requested| self.allocatable - requested)
    }

    /// Short even if the node were empty.
    fn never(&self) -> bool {
        self.allocatable < self.wanted
    }

    pub(crate) fn short(&self) -> bool {
        self.never() || self.left().is_some_and(|left| left < self.wanted)
    }
}

fn summarize(
    nodes: &[NodeRow],
    requested: Option<&Requested>,
    pods_read: Option<usize>,
    wanted: &Amounts,
) -> NodeCapacity {
    let mut wanted = wanted.clone();
    wanted.insert(PODS.into(), Quantity::parse("1").unwrap_or_default());
    let empty = Some(Amounts::new());
    let mut unparsed = Vec::new();
    let mut rooms: Vec<(&NodeRow, Vec<(&String, Room)>)> = Vec::new();
    for node in nodes {
        let name = node.metadata.name.as_deref().unwrap_or_default();
        let status = node.status.as_ref();
        let allocatable = status.and_then(|status| status.allocatable.as_ref());
        // A node without a Pod in the list has nothing requested. One it cannot sum is unknown.
        let sum = requested.and_then(|by_node| by_node.get(name).unwrap_or(&empty).as_ref());
        let mut room = Vec::new();
        for (resource, wanted) in &wanted {
            let text = allocatable.and_then(|amounts| amounts.get(resource));
            let Some(allocatable) =
                text.map_or(Some(Quantity::default()), |text| Quantity::parse(text))
            else {
                unparsed.push(name);
                continue;
            };
            room.push((
                resource,
                Room {
                    allocatable,
                    requested: sum.map(|sum| sum.get(resource).copied().unwrap_or_default()),
                    wanted: *wanted,
                },
            ));
        }
        rooms.push((node, room));
    }
    let known = requested.is_some_and(|by_node| by_node.values().all(Option::is_some));
    let findings = if unparsed.is_empty() {
        findings(&rooms, &wanted, known)
    } else {
        vec!["Some nodes report an allocatable amount that could not be parsed.".into()]
    };
    rooms.sort_by_key(|(node, room)| {
        let short = room.iter().filter(|(_, room)| room.short()).count();
        (short, node.metadata.name.clone())
    });
    NodeCapacity {
        nodes_read: nodes.len(),
        pods_read,
        findings,
        nodes: rooms
            .into_iter()
            .take(SHOWN_NODES)
            .map(|(node, room)| NodeRoom {
                name: node.metadata.name.clone().unwrap_or_default(),
                cordoned: node.spec.as_ref().and_then(|spec| spec.unschedulable) == Some(true),
                amounts: room.into_iter().map(amount_row).collect(),
            })
            .collect(),
    }
}

pub(crate) fn amount_row((resource, room): (&String, Room)) -> NodeAmount {
    NodeAmount {
        resource: resource.clone(),
        allocatable: display(resource, room.allocatable),
        requested: room.requested.map(|amount| display(resource, amount)),
        unrequested: room.left().map(|amount| display(resource, amount)),
        short: room.short(),
    }
}

/// Resources that no node has enough of.
pub(crate) fn shortages<N>(
    rooms: &[(N, Vec<(&String, Room)>)],
    wanted: &Amounts,
    requests_known: bool,
) -> Vec<String> {
    let mut findings = Vec::new();
    for (resource, amount) in wanted {
        let of = |test: fn(&Room) -> bool| {
            let on_node = |room: &Vec<(&String, Room)>| {
                room.iter()
                    .any(|(name, room)| *name == resource && test(room))
            };
            rooms.iter().filter(|(_, room)| on_node(room)).count()
        };
        let request = display(resource, *amount);
        let slots = resource == PODS;
        if of(Room::never) == rooms.len() {
            findings.push(if slots {
                "No node allows any Pods.".into()
            } else {
                format!("No node has enough allocatable {resource}. The Pod requests {request}.")
            });
        } else if requests_known && of(Room::short) == rooms.len() {
            findings.push(if slots {
                "Every node currently holds as many Pods as it allows.".into()
            } else {
                format!(
                    "No node currently has enough unrequested {resource}. The Pod requests {request}."
                )
            });
        }
    }
    findings
}

fn findings(
    rooms: &[(&NodeRow, Vec<(&String, Room)>)],
    wanted: &Amounts,
    requests_known: bool,
) -> Vec<String> {
    if rooms.is_empty() {
        return vec!["The context reports no nodes.".into()];
    }
    let findings = shortages(rooms, wanted, requests_known);
    if !findings.is_empty() {
        return findings;
    }
    if !requests_known {
        return vec![
            "Allocatable alone does not rule out every node. How much of it is requested is unknown."
                .into(),
        ];
    }
    let enough = rooms
        .iter()
        .filter(|(_, room)| !room.iter().any(|(_, room)| room.short()))
        .count();
    vec![match enough {
        0 => "No single node currently has enough of every requested resource unrequested.".into(),
        _ => format!(
            "{enough} of {} nodes currently have enough unrequested. Taints, affinity and other constraints are not counted here.",
            rooms.len()
        ),
    }]
}

#[cfg(test)]
pub(super) mod test_support {
    use super::*;

    pub(crate) fn capacity(
        nodes: serde_json::Value,
        pods: Option<serde_json::Value>,
        wanted: &Amounts,
    ) -> NodeCapacity {
        let nodes: Vec<NodeRow> = serde_json::from_value(nodes).unwrap();
        let pods: Option<Vec<PodRow>> = pods.map(|pods| serde_json::from_value(pods).unwrap());
        let requested = pods.as_deref().map(requested_by_node);
        let read = pods.map(|pods| pods.len());
        summarize(&nodes, requested.as_ref(), read, wanted)
    }
}
