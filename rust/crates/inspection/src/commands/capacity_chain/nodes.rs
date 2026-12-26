//! What each node has left and which declared constraints the Pod misses there.
//!
//! This compares cordons, taints, the node selector and required node affinity. Rules that
//! depend on other Pods or on volumes are named as not compared. An empty list of obstacles
//! therefore never says that a node will take the Pod.
use super::Reads;
use crate::commands::quantity::Quantity;
use crate::commands::resources::workload_diagnosis::capacity::{
    MAX_NODES, PODS, Requested, Room, SHOWN_NODES, amount_row, requested, shortages,
};
use crate::commands::resources::workload_diagnosis::requests::Amounts;
use crate::commands::resources::workload_diagnosis::scheduling::node_term;
use crate::models::{
    AppError, CapacityFindingKind, CapacityNode, CapacityNodes, DeliveryGapReason, NodeObstacle,
    NodeObstacleKind,
};
use k8s_openapi::api::core::v1::{
    Node, NodeSelectorRequirement, NodeSelectorTerm, PodSpec, Taint, Toleration,
};
use kube::api::{Api, ListParams, ObjectMeta};
use kubecove_kube::commands::list_projection;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

const POOL_LABEL: &str = "karpenter.sh/nodepool";
const UNSCHEDULABLE_TAINT: &str = "node.kubernetes.io/unschedulable";

/// Nodes read per Karpenter `NodePool`.
pub(super) type Pools = BTreeMap<String, usize>;

pub(super) struct Comparison {
    pub(super) nodes: CapacityNodes,
    /// What holds for every node that was read.
    pub(super) findings: Vec<(CapacityFindingKind, String)>,
    pub(super) pools: Pools,
}

/// The labels stay, unlike in the rows of other node lists.
#[derive(Clone, Deserialize)]
struct NodeRow {
    #[serde(deserialize_with = "list_projection::metadata")]
    metadata: ObjectMeta,
    #[serde(default)]
    spec: Spec,
    #[serde(default)]
    status: Status,
}

#[derive(Clone, Default, Deserialize)]
struct Spec {
    unschedulable: Option<bool>,
    taints: Option<Vec<Taint>>,
}

#[derive(Clone, Default, Deserialize)]
struct Status {
    allocatable: Option<BTreeMap<String, String>>,
}

pub(super) async fn read(
    reads: &mut Reads,
    spec: &PodSpec,
    wanted: Option<&Amounts>,
) -> Result<Option<Comparison>, AppError> {
    let api: Api<Node> = Api::all(reads.client.clone());
    let nodes = reads
        .list::<_, NodeRow>(api, ListParams::default(), MAX_NODES, "Nodes")
        .await?;
    let Some(nodes) = nodes else {
        return Ok(None);
    };
    if !nodes.complete {
        reads.gap(
            DeliveryGapReason::Truncated,
            format!("Nodes: only {MAX_NODES} were read, so they are not compared."),
            None,
        );
        return Ok(None);
    }
    let (requested, pods_read) = requested(reads).await?.unzip();
    let mut wanted = wanted.cloned().unwrap_or_default();
    wanted.insert(PODS.into(), Quantity::parse("1").unwrap_or_default());
    let mut unparsed = false;
    let mut rooms: Vec<(&NodeRow, Vec<(&String, Room)>)> = nodes
        .items
        .iter()
        .map(|node| {
            let (room, complete) = room(node, &wanted, requested.as_ref());
            unparsed |= !complete;
            (node, room)
        })
        .collect();
    if unparsed {
        reads.gap(
            DeliveryGapReason::Unavailable,
            "Nodes: some report an allocatable amount that could not be parsed.".into(),
            None,
        );
    }
    let known = requested
        .as_ref()
        .is_some_and(|by_node| by_node.values().all(Option::is_some));
    let findings = if unparsed {
        // A skipped amount would make a node look short of nothing.
        constraint_findings(&nodes.items, spec)
    } else {
        findings(&rooms, spec, &wanted, known)
    };
    rooms.sort_by_key(|(node, room)| {
        let short = room.iter().filter(|(_, room)| room.short()).count();
        let obstacles = obstacles(node, spec).len();
        (obstacles + short, node.metadata.name.clone())
    });
    let mut pools = Pools::new();
    for node in &nodes.items {
        if let Some(pool) = label(node, POOL_LABEL) {
            *pools.entry(pool.to_string()).or_default() += 1;
        }
    }
    Ok(Some(Comparison {
        nodes: CapacityNodes {
            read: nodes.items.len(),
            pods_read,
            not_compared: not_compared(spec),
            nodes: rooms
                .into_iter()
                .take(SHOWN_NODES)
                .map(|(node, room)| CapacityNode {
                    name: node.metadata.name.clone().unwrap_or_default(),
                    obstacles: obstacles(node, spec),
                    amounts: room
                        .into_iter()
                        // The Pod count is of interest only when it is what runs out.
                        .filter(|(resource, room)| *resource != PODS || room.short())
                        .map(amount_row)
                        .collect(),
                })
                .collect(),
        },
        findings,
        pools,
    }))
}

/// The amounts on one node, and whether all of them could be parsed.
fn room<'a>(
    node: &NodeRow,
    wanted: &'a Amounts,
    requested: Option<&Requested>,
) -> (Vec<(&'a String, Room)>, bool) {
    let name = node.metadata.name.as_deref().unwrap_or_default();
    let empty = Some(Amounts::new());
    // A node without a Pod in the list has nothing requested. One it cannot sum is unknown.
    let sum = requested.and_then(|by_node| by_node.get(name).unwrap_or(&empty).as_ref());
    let mut rooms = Vec::new();
    for (resource, wanted) in wanted {
        let allocatable = node.status.allocatable.as_ref();
        let text = allocatable.and_then(|amounts| amounts.get(resource));
        // A resource the node does not list is one it does not have.
        let Some(allocatable) =
            text.map_or(Some(Quantity::default()), |text| Quantity::parse(text))
        else {
            continue;
        };
        rooms.push((
            resource,
            Room {
                allocatable,
                requested: sum.map(|sum| sum.get(resource).copied().unwrap_or_default()),
                wanted: *wanted,
            },
        ));
    }
    let complete = rooms.len() == wanted.len();
    (rooms, complete)
}

fn findings(
    rooms: &[(&NodeRow, Vec<(&String, Room)>)],
    spec: &PodSpec,
    wanted: &Amounts,
    requests_known: bool,
) -> Vec<(CapacityFindingKind, String)> {
    if rooms.is_empty() {
        let none = "The context reports no nodes.".to_string();
        return vec![(CapacityFindingKind::InsufficientRoom, none)];
    }
    let mut found = constraint_findings(rooms.iter().map(|(node, _)| *node), spec);
    let room = shortages(rooms, wanted, requests_known);
    found.extend(
        room.into_iter()
            .map(|text| (CapacityFindingKind::InsufficientRoom, text)),
    );
    let blocked = |(node, room): &(&NodeRow, Vec<(&String, Room)>)| {
        !obstacles(node, spec).is_empty() || room.iter().any(|(_, room)| room.short())
    };
    if found.is_empty() && rooms.iter().all(blocked) {
        found.push((
            CapacityFindingKind::UnsatisfiedConstraint,
            "Every node either misses a declared constraint or has too little left.".into(),
        ));
    }
    found
}

/// Constraints that not one node meets.
fn constraint_findings<'a>(
    nodes: impl IntoIterator<Item = &'a NodeRow>,
    spec: &PodSpec,
) -> Vec<(CapacityFindingKind, String)> {
    let kinds: Vec<BTreeSet<NodeObstacleKind>> = nodes
        .into_iter()
        .map(|node| {
            let obstacles = obstacles(node, spec);
            obstacles.iter().map(|obstacle| obstacle.kind).collect()
        })
        .collect();
    let count = kinds.len();
    let everywhere = |kind| count > 0 && kinds.iter().all(|found| found.contains(&kind));
    let none = if count == 1 {
        "The only node does not meet".to_string()
    } else {
        format!("None of the {count} nodes meets")
    };
    let mut found = Vec::new();
    if everywhere(NodeObstacleKind::NodeSelector) {
        found.push(format!("{none} the node selector {}.", selector(spec)));
    }
    if everywhere(NodeObstacleKind::NodeAffinity) {
        found.push(format!(
            "{none} the required node affinity {}.",
            affinity_text(spec)
        ));
    }
    if everywhere(NodeObstacleKind::Taint) {
        found.push("Every node has a taint that the Pod does not tolerate.".into());
    }
    if everywhere(NodeObstacleKind::Cordoned) {
        found.push("Every node is cordoned.".into());
    }
    found
        .into_iter()
        .map(|text| (CapacityFindingKind::UnsatisfiedConstraint, text))
        .collect()
}

fn label<'a>(node: &'a NodeRow, key: &str) -> Option<&'a str> {
    let labels = node.metadata.labels.as_ref()?;
    labels.get(key).map(String::as_str)
}

fn obstacles(node: &NodeRow, spec: &PodSpec) -> Vec<NodeObstacle> {
    let mut found = Vec::new();
    let mut add = |kind, detail| found.push(NodeObstacle { kind, detail });
    let tolerations = spec.tolerations.as_deref().unwrap_or_default();
    let tolerated = |taint: &Taint| tolerations.iter().any(|item| tolerates(item, taint));
    let cordon = Taint {
        key: UNSCHEDULABLE_TAINT.into(),
        effect: "NoSchedule".into(),
        ..Taint::default()
    };
    if node.spec.unschedulable == Some(true) && !tolerated(&cordon) {
        add(NodeObstacleKind::Cordoned, String::new());
    }
    for taint in node.spec.taints.iter().flatten() {
        let hard = matches!(taint.effect.as_str(), "NoSchedule" | "NoExecute");
        // Kubernetes adds this taint to a cordoned node, which is reported already.
        if hard && taint.key != UNSCHEDULABLE_TAINT && !tolerated(taint) {
            add(NodeObstacleKind::Taint, taint_text(taint));
        }
    }
    let mut selected = spec.node_selector.iter().flatten();
    if selected.any(|(key, value)| label(node, key) != Some(value.as_str())) {
        add(NodeObstacleKind::NodeSelector, selector(spec));
    }
    if required_terms(spec).is_some_and(|terms| !terms.iter().any(|term| term_matches(term, node)))
    {
        add(NodeObstacleKind::NodeAffinity, affinity_text(spec));
    }
    found
}

fn selector(spec: &PodSpec) -> String {
    let pairs = spec.node_selector.iter().flatten();
    let pairs: Vec<_> = pairs.map(|(key, value)| format!("{key}={value}")).collect();
    pairs.join(", ")
}

fn required_terms(spec: &PodSpec) -> Option<&[NodeSelectorTerm]> {
    let node = spec.affinity.as_ref()?.node_affinity.as_ref()?;
    let required = node
        .required_during_scheduling_ignored_during_execution
        .as_ref()?;
    Some(&required.node_selector_terms)
}

fn affinity_text(spec: &PodSpec) -> String {
    let terms = required_terms(spec).unwrap_or_default();
    terms.iter().map(node_term).collect::<Vec<_>>().join(" or ")
}

fn taint_text(taint: &Taint) -> String {
    match taint.value.as_deref().filter(|value| !value.is_empty()) {
        Some(value) => format!("{}={value}:{}", taint.key, taint.effect),
        None => format!("{}:{}", taint.key, taint.effect),
    }
}

/// `ToleratesTaint` in `k8s.io/api/core/v1`.
fn tolerates(toleration: &Toleration, taint: &Taint) -> bool {
    // An empty effect or key tolerates every one.
    let differs = |wanted: Option<&str>, actual: &str| {
        wanted.is_some_and(|wanted| !wanted.is_empty() && wanted != actual)
    };
    if differs(toleration.effect.as_deref(), &taint.effect)
        || differs(toleration.key.as_deref(), &taint.key)
    {
        return false;
    }
    let value = toleration.value.as_deref().unwrap_or_default();
    let tainted = taint.value.as_deref().unwrap_or_default();
    match toleration.operator.as_deref() {
        None | Some("" | "Equal") => value == tainted,
        Some("Exists") => true,
        Some(operator) => compare(operator, tainted, value),
    }
}

/// `Gt` and `Lt` compare whole numbers. Text that is not one never matches.
fn compare(operator: &str, left: &str, right: &str) -> bool {
    let (Ok(left), Ok(right)) = (left.parse::<i64>(), right.parse::<i64>()) else {
        return false;
    };
    match operator {
        "Gt" => left > right,
        "Lt" => left < right,
        _ => false,
    }
}

/// An empty term matches no node, as in Kubernetes.
fn term_matches(term: &NodeSelectorTerm, node: &NodeRow) -> bool {
    let labels = term.match_expressions.as_deref().unwrap_or_default();
    let fields = term.match_fields.as_deref().unwrap_or_default();
    if labels.is_empty() && fields.is_empty() {
        return false;
    }
    labels
        .iter()
        .all(|item| requirement_met(item, label(node, &item.key)))
        && fields.iter().all(|item| {
            // `metadata.name` is the only field Kubernetes accepts.
            let name = node.metadata.name.as_deref();
            requirement_met(item, name.filter(|_| item.key == "metadata.name"))
        })
}

fn requirement_met(requirement: &NodeSelectorRequirement, actual: Option<&str>) -> bool {
    let values = requirement.values.as_deref().unwrap_or_default();
    let listed = actual.is_some_and(|actual| values.iter().any(|value| value == actual));
    match requirement.operator.as_str() {
        "In" => listed,
        "NotIn" => !listed,
        "Exists" => actual.is_some(),
        "DoesNotExist" => actual.is_none(),
        operator => actual
            .zip(values.first())
            .is_some_and(|(actual, value)| compare(operator, actual, value)),
    }
}

fn not_compared(spec: &PodSpec) -> Vec<String> {
    let affinity = spec.affinity.as_ref();
    let near = affinity.and_then(|affinity| affinity.pod_affinity.as_ref());
    let near = near.and_then(|rule| {
        rule.required_during_scheduling_ignored_during_execution
            .as_ref()
    });
    let apart = affinity.and_then(|affinity| affinity.pod_anti_affinity.as_ref());
    let apart = apart.and_then(|rule| {
        rule.required_during_scheduling_ignored_during_execution
            .as_ref()
    });
    let mut spread = spec.topology_spread_constraints.iter().flatten();
    let mut volumes = spec.volumes.iter().flatten();
    let mut ports = spec
        .containers
        .iter()
        .flat_map(|container| container.ports.iter().flatten());
    [
        (near.is_some_and(|terms| !terms.is_empty()), "Pod affinity"),
        (
            apart.is_some_and(|terms| !terms.is_empty()),
            "Pod anti-affinity",
        ),
        (
            spread.any(|rule| rule.when_unsatisfiable != "ScheduleAnyway"),
            "topology spread",
        ),
        (
            volumes.any(|volume| {
                volume.persistent_volume_claim.is_some() || volume.ephemeral.is_some()
            }),
            "volume topology",
        ),
        (
            ports.any(|port| port.host_port.is_some_and(|port| port > 0)),
            "host ports",
        ),
        (
            spec.resource_claims
                .as_ref()
                .is_some_and(|claims| !claims.is_empty()),
            "device claims",
        ),
    ]
    .into_iter()
    .filter(|(declared, _)| *declared)
    .map(|(_, name)| name.to_string())
    .collect()
}
