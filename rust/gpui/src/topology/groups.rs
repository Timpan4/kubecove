//! The ownership map's groups by namespace and workload, counted from the table's rows.
//! Port of `topology-groups.ts`; both follow `tests/fixtures/kubernetes/topology-groups-contract.json`.

use super::{Index, loose_key};
use crate::model::identity_hash;
use kubecove_lib::models::{NO_WORKLOAD, ResourceSummary, ResourceTopology};
use std::collections::HashMap;

/// Maps above this many nodes open grouped, as `GROUP_ABOVE` does on the web.
pub const GROUP_ABOVE: usize = 500;
/// The name of everything outside the workloads.
pub const NO_WORKLOAD_LABEL: &str = "Other resources";
/// A row without a node in the graph.
pub const NO_NODE: u32 = u32::MAX;

/// One namespace. `None` holds the cluster-scoped resources.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NamespaceGroup {
    pub namespace: Option<String>,
    /// Rows the table shows for it.
    pub objects: u32,
    /// Rows that were read and that the filters leave out.
    pub hidden: u32,
    /// Kinds this account may not list here. Their objects cannot be counted.
    pub denied: u32,
    /// Kinds whose list failed for another reason.
    pub unavailable: u32,
}

impl NamespaceGroup {
    pub fn label(&self) -> &str {
        namespace_label(self.namespace.as_deref())
    }
}

/// One workload, or with `NO_WORKLOAD` as its head, everything outside them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkloadGroup {
    pub head: i32,
    pub objects: u32,
    pub hidden: u32,
}

impl WorkloadGroup {
    pub fn node(&self) -> Option<usize> {
        usize::try_from(self.head).ok()
    }
}

/// A list that failed, in the read's own terms.
pub struct FailedRead<'a> {
    /// `None` when the list covered every namespace.
    pub namespace: Option<&'a str>,
    pub denied: bool,
}

#[derive(Default)]
pub struct Groups {
    pub namespaces: Vec<NamespaceGroup>,
    /// Rows shown and hidden, by heading node.
    objects: Vec<u32>,
    hidden: Vec<u32>,
    pub total_objects: u32,
    pub total_hidden: u32,
    /// Kinds that no namespace of the scope could list.
    pub denied: u32,
}

pub fn namespace_label(namespace: Option<&str>) -> &str {
    namespace.unwrap_or("Cluster scoped")
}

/// The node of each row, or `NO_NODE`. `identities` are the rows' `identity_hash` values.
pub fn row_nodes(
    index: &Index,
    topology: &ResourceTopology,
    rows: &[ResourceSummary],
    identities: &[u64],
) -> Vec<u32> {
    rows.iter()
        .zip(identities)
        .map(|(row, &hash)| {
            index
                .find(topology, row, hash)
                .and_then(|node| u32::try_from(node).ok())
                .unwrap_or(NO_NODE)
        })
        .collect()
}

impl Index {
    pub fn node_count(&self) -> usize {
        self.workloads.len()
    }

    /// The node that stands for `resource`.
    pub fn node_of(
        &self,
        topology: &ResourceTopology,
        resource: &ResourceSummary,
    ) -> Option<usize> {
        self.find(topology, resource, identity_hash(resource))
    }

    fn find(
        &self,
        topology: &ResourceTopology,
        resource: &ResourceSummary,
        hash: u64,
    ) -> Option<usize> {
        self.identified(hash)
            .find(|&node| loose_key(&topology.nodes[node].summary) == loose_key(resource))
            .map(|node| self.canonical[node])
    }

    /// The node that heads the workload of `node`.
    pub fn head_of(&self, node: usize) -> Option<usize> {
        usize::try_from(self.workloads[node]).ok()
    }

    /// The heading node of a row's workload, or `NO_WORKLOAD`.
    pub fn row_head(&self, node: u32) -> i32 {
        self.workloads
            .get(node as usize)
            .copied()
            .unwrap_or(NO_WORKLOAD)
    }

    /// The nodes of one workload and what they use directly, such as a shared ConfigMap.
    pub fn branch(&self, head: usize) -> Vec<bool> {
        let belongs =
            |node: usize| usize::try_from(self.workloads[node]).is_ok_and(|other| other == head);
        let mut kept: Vec<bool> = (0..self.workloads.len()).map(belongs).collect();
        for &(user, used) in &self.references {
            kept[used] |= belongs(user);
        }
        kept
    }
}

/// Counts the rows of the map's context into its groups. `scoped` says whether a row was
/// read for the scope, and `shown` whether the table's filters keep it. Each shown row
/// counts once, so the groups add up to the table.
pub fn count<'a>(
    index: &Index,
    rows: &[ResourceSummary],
    row_nodes: &[u32],
    scoped: impl Fn(usize) -> bool,
    shown: impl Fn(usize) -> bool,
    failed: impl Iterator<Item = FailedRead<'a>>,
) -> Groups {
    let mut groups = Groups {
        objects: vec![0; index.workloads.len()],
        hidden: vec![0; index.workloads.len()],
        ..Groups::default()
    };
    let mut slots: HashMap<Option<&str>, usize> = HashMap::new();

    // Rows of one namespace are often neighbours, so a repeated one skips the map.
    let mut previous: Option<(Option<&str>, usize)> = None;
    for (position, row) in rows.iter().enumerate() {
        if !scoped(position) {
            continue;
        }
        let namespace = row.namespace.as_deref();
        let slot = match previous {
            Some((known, slot)) if known == namespace => slot,
            _ => slot_of(&mut slots, &mut groups.namespaces, namespace),
        };
        previous = Some((namespace, slot));

        let group = &mut groups.namespaces[slot];
        let head = usize::try_from(index.row_head(row_nodes[position])).ok();
        if shown(position) {
            group.objects += 1;
            groups.total_objects += 1;
            if let Some(head) = head {
                groups.objects[head] += 1;
            }
        } else {
            group.hidden += 1;
            groups.total_hidden += 1;
            if let Some(head) = head {
                groups.hidden[head] += 1;
            }
        }
    }

    for failure in failed {
        let Some(namespace) = failure.namespace else {
            groups.denied += u32::from(failure.denied);
            continue;
        };
        let slot = slots.get(&Some(namespace)).copied().unwrap_or_else(|| {
            let known = |group: &NamespaceGroup| group.namespace.as_deref() == Some(namespace);
            let found = groups.namespaces.iter().position(known);
            found.unwrap_or_else(|| {
                groups.namespaces.push(NamespaceGroup {
                    namespace: Some(namespace.to_owned()),
                    ..NamespaceGroup::default()
                });
                groups.namespaces.len() - 1
            })
        });
        let group = &mut groups.namespaces[slot];
        if failure.denied {
            group.denied += 1;
        } else {
            group.unavailable += 1;
        }
    }

    // Cluster-scoped resources come last.
    groups.namespaces.sort_unstable_by(|left, right| {
        (left.namespace.is_none(), &left.namespace)
            .cmp(&(right.namespace.is_none(), &right.namespace))
    });
    groups
}

fn slot_of<'a>(
    slots: &mut HashMap<Option<&'a str>, usize>,
    namespaces: &mut Vec<NamespaceGroup>,
    namespace: Option<&'a str>,
) -> usize {
    *slots.entry(namespace).or_insert_with(|| {
        namespaces.push(NamespaceGroup {
            namespace: namespace.map(str::to_owned),
            ..NamespaceGroup::default()
        });
        namespaces.len() - 1
    })
}

impl Groups {
    /// The workloads of one namespace that show at least one row, by name, then
    /// everything outside them.
    pub fn workloads(
        &self,
        topology: &ResourceTopology,
        namespace: Option<&str>,
    ) -> Vec<WorkloadGroup> {
        let Some(group) = self
            .namespaces
            .iter()
            .find(|group| group.namespace.as_deref() == namespace)
        else {
            return Vec::new();
        };

        let mut workloads = Vec::new();
        let (mut objects, mut hidden) = (0, 0);
        for (head, node) in topology.nodes.iter().enumerate() {
            let (shown, left_out) = (self.objects[head], self.hidden[head]);
            if shown + left_out == 0 || node.namespace.as_deref() != namespace {
                continue;
            }
            objects += shown;
            hidden += left_out;
            if let Some(head) = i32::try_from(head).ok().filter(|_| shown > 0) {
                workloads.push(WorkloadGroup {
                    head,
                    objects: shown,
                    hidden: left_out,
                });
            }
        }
        workloads.sort_unstable_by_key(|workload| {
            workload.node().map(|head| {
                let node = &topology.nodes[head];
                (node.name.as_str(), node.kind.as_str(), head)
            })
        });
        if group.objects > objects {
            workloads.push(WorkloadGroup {
                head: NO_WORKLOAD,
                objects: group.objects - objects,
                hidden: group.hidden - hidden,
            });
        }
        workloads
    }
}

/// Every state of a group in words, with the counts that are zero left out.
pub fn notes(objects: u32, hidden: u32, denied: u32, unavailable: u32, is_stale: bool) -> String {
    let kinds = |count: u32| format!("{count} {}", if count == 1 { "kind" } else { "kinds" });
    let mut notes = Vec::new();
    if hidden > 0 {
        notes.push(format!("{hidden} hidden"));
    }
    if denied > 0 {
        notes.push(format!("{} denied", kinds(denied)));
    }
    if unavailable > 0 {
        notes.push(format!("{} unavailable", kinds(unavailable)));
    }
    if is_stale && objects > 0 {
        notes.push(format!("{objects} stale"));
    }
    notes.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn summary(identity: &Value) -> Value {
        json!({"kind": identity[0], "cluster": "dev", "name": identity[2],
               "namespace": identity[1], "age": "1m", "health": "healthy"})
    }

    // The counts are the web's, and each group keeps as many rows as it counts.
    #[test]
    fn counts_follow_the_shared_contract_with_a_denied_namespace() {
        // Read when the test runs: an embedded file would have to be in the GPUI compiler cache key.
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/kubernetes/topology-groups-contract.json"
        );
        let contract: Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let fixture = &contract["groups"];
        let list = |key: &str| fixture[key].as_array().unwrap();
        let id = |identity: &Value| {
            format!(
                "{}/{}",
                identity[0].as_str().unwrap(),
                identity[2].as_str().unwrap()
            )
        };
        let nodes: Vec<Value> = list("nodes")
            .iter()
            .map(|node| {
                json!({"id": id(node), "kind": node[0], "name": node[2], "namespace": node[1],
                       "status": null, "health": "healthy", "selectable": true,
                       "summary": summary(node)})
            })
            .collect();
        let edges: Vec<Value> = list("owners")
            .iter()
            .enumerate()
            .map(|(edge, pair)| {
                json!({"id": edge.to_string(), "source": pair[0], "target": pair[1],
                       "relation": "owns"})
            })
            .collect();
        let topology: ResourceTopology =
            serde_json::from_value(json!({"nodes": nodes, "edges": edges, "warnings": []}))
                .unwrap();
        let rows: Vec<ResourceSummary> = list("rows")
            .iter()
            .map(|row| serde_json::from_value(summary(row)).unwrap())
            .collect();
        let shown = |row: usize| list("filtered").iter().any(|kept| *kept == json!(row));
        let index = Index::new(&topology);
        let hashes: Vec<u64> = rows.iter().map(identity_hash).collect();
        let nodes = row_nodes(&index, &topology, &rows, &hashes);

        let groups = count(
            &index,
            &rows,
            &nodes,
            |_| true,
            shown,
            list("denied").iter().map(|read| FailedRead {
                namespace: read[1].as_str(),
                denied: true,
            }),
        );

        let namespaces: Vec<Value> = groups
            .namespaces
            .iter()
            .map(|group| {
                json!({"namespace": group.namespace, "objects": group.objects,
                       "hidden": group.hidden, "denied": group.denied})
            })
            .collect();
        assert_eq!(json!(namespaces), fixture["expected"]["namespaces"]);
        let workloads = groups.workloads(&topology, Some("shop"));
        let named: Vec<Value> = workloads
            .iter()
            .map(|workload| {
                let node = workload.node().map(|head| &topology.nodes[head]);
                json!({"kind": node.map(|node| &node.kind),
                       "name": node.map_or("Other resources", |node| &node.name),
                       "objects": workload.objects, "hidden": workload.hidden})
            })
            .collect();
        assert_eq!(json!(named), fixture["expected"]["shop"]);
        for workload in workloads {
            let kept = (0..rows.len()).filter(|&row| {
                shown(row)
                    && rows[row].namespace.as_deref() == Some("shop")
                    && index.row_head(nodes[row]) == workload.head
            });
            assert_eq!(kept.count(), workload.objects as usize);
        }
    }
}
