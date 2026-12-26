//! Which workload each topology node belongs to. The backend sends the result with the
//! topology, so a client opens a workload without another read. The browser mock mirrors
//! this in `src/lib/tauri-dev-mock-topology-groups.ts`; both follow
//! `tests/fixtures/kubernetes/topology-groups-contract.json`.

use super::{ResourceTopology, TopologyNode};
use std::collections::HashMap;

/// A node outside every workload, listed under "Other resources" of its namespace.
pub const NO_WORKLOAD: i32 = -1;

const NONE: u32 = u32::MAX;
const VISITING: u32 = u32::MAX - 1;
const SHARED: u32 = u32::MAX - 2;

fn runs_pods(kind: &str) -> bool {
    matches!(
        kind,
        "Deployment"
            | "DaemonSet"
            | "StatefulSet"
            | "CronJob"
            | "Job"
            | "ReplicaSet"
            | "ReplicationController"
            | "Pod"
    )
}

/// Per node, the position of the node that heads its workload, or `NO_WORKLOAD`.
///
/// A workload is headed by the topmost owner in the same namespace, and it needs a kind that
/// runs Pods somewhere below. A `ConfigMap`, Secret or claim that only one workload uses joins
/// it, and one that several use stays outside. `links` are owner and owned, `references` are
/// user and used, both as node positions.
pub fn topology_workloads(
    nodes: &[TopologyNode],
    links: impl Iterator<Item = (usize, usize)>,
    references: impl Iterator<Item = (usize, usize)>,
) -> Vec<i32> {
    let same_namespace = |a: usize, b: usize| nodes[a].namespace == nodes[b].namespace;

    // The lowest position wins between several owners, so edge order does not matter.
    let mut parents = vec![NONE; nodes.len()];
    for (owner, owned) in links {
        if owner != owned && same_namespace(owner, owned) {
            parents[owned] = parents[owned].min(position(owner));
        }
    }

    let roots = topmost_owners(&parents);
    let mut heads_pods = vec![false; nodes.len()];
    for (node, &root) in nodes.iter().zip(&roots) {
        heads_pods[root as usize] |= runs_pods(&node.kind);
    }

    let mut claimed_by = vec![NONE; nodes.len()];
    for (user, used) in references {
        let head = roots[user];
        let outside = !heads_pods[roots[used] as usize];
        if outside && heads_pods[head as usize] && same_namespace(user, used) {
            let claim = &mut claimed_by[used];
            *claim = if *claim == NONE || *claim == head {
                head
            } else {
                SHARED
            };
        }
    }

    roots
        .iter()
        .zip(&claimed_by)
        .map(|(&root, &claim)| {
            let head = if heads_pods[root as usize] {
                root
            } else {
                claim
            };
            // `NONE` and `SHARED` do not fit, and neither names a workload.
            i32::try_from(head).unwrap_or(NO_WORKLOAD)
        })
        .collect()
}

/// `topology_workloads` for a graph that does not carry them, resolving ids first.
pub fn resolve_topology_workloads(topology: &ResourceTopology) -> Vec<i32> {
    let positions: HashMap<&str, usize> = topology
        .nodes
        .iter()
        .enumerate()
        .map(|(position, node)| (node.id.as_str(), position))
        .collect();
    let at = |id: &str| positions.get(id).copied();

    topology_workloads(
        &topology.nodes,
        topology
            .edges
            .iter()
            .filter_map(|edge| Some((at(&edge.source)?, at(&edge.target)?))),
        topology.nodes.iter().enumerate().flat_map(|(user, node)| {
            node.references
                .iter()
                .filter_map(move |reference| Some((user, at(&reference.target)?)))
        }),
    )
}

fn position(index: usize) -> u32 {
    // A topology is far below this many nodes; a wrong owner is safer than a panic.
    u32::try_from(index).unwrap_or(NONE)
}

/// Follows each owner chain to its end once. The nodes of an ownership cycle share the
/// lowest position in it.
fn topmost_owners(parents: &[u32]) -> Vec<u32> {
    let mut roots = vec![NONE; parents.len()];
    let mut path: Vec<u32> = Vec::new();

    for start in 0..parents.len() {
        path.clear();
        let mut current = position(start);
        let root = loop {
            let index = current as usize;
            match roots[index] {
                NONE => {}
                VISITING => {
                    let entry = path.iter().position(|&node| node == current).unwrap_or(0);
                    break path[entry..].iter().copied().min().unwrap_or(current);
                }
                known => break known,
            }
            roots[index] = VISITING;
            path.push(current);
            if parents[index] == NONE {
                break current;
            }
            current = parents[index];
        };
        for &node in &path {
            roots[node as usize] = root;
        }
    }

    roots
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn follows_the_shared_contract() {
        let contract: Value = serde_json::from_str(include_str!(
            "../../../../tests/fixtures/kubernetes/topology-groups-contract.json"
        ))
        .unwrap();
        for case in contract["workloads"].as_array().unwrap() {
            let text = |value: &Value| value.as_str().unwrap().to_owned();
            let nodes: Vec<Value> = case["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .map(|node| {
                    let [kind, namespace, name] = [0, 1, 2].map(|field| node[field].clone());
                    let references: Vec<Value> = case["references"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .filter(|reference| reference[0] == name)
                        .map(|reference| {
                            serde_json::json!({"target": reference[1], "usage": "files"})
                        })
                        .collect();
                    serde_json::json!({
                        "id": name, "kind": kind, "name": name, "namespace": namespace,
                        "status": null, "health": "healthy", "selectable": true,
                        "references": references,
                        "summary": {"kind": kind, "cluster": "dev", "name": name,
                                    "namespace": namespace, "age": "1m"},
                    })
                })
                .collect();
            let edges: Vec<Value> = case["owners"]
                .as_array()
                .unwrap()
                .iter()
                .map(|pair| {
                    serde_json::json!({
                        "id": format!("{}>{}", text(&pair[0]), text(&pair[1])),
                        "source": pair[0], "target": pair[1], "relation": "owns",
                    })
                })
                .collect();
            let topology: ResourceTopology = serde_json::from_value(
                serde_json::json!({"nodes": nodes, "edges": edges, "warnings": []}),
            )
            .unwrap();
            assert_eq!(
                serde_json::json!(resolve_topology_workloads(&topology)),
                case["expected"],
                "{}",
                case["name"]
            );
        }
    }
}
