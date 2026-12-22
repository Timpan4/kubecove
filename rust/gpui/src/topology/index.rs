//! What the map derives from one topology alone, whichever rows are visible.
//! It holds no UI state, so a large topology is indexed off the UI thread, and
//! a refresh that leaves the graph's structure alone keeps the previous index.

use super::layout::{self, Adjacency};
use crate::{
    collate::{Encoded, tie_chars},
    model::identity_hash,
};
use kubecove_lib::models::{ResourceTopology, TopologyNode};
use std::{
    collections::HashMap,
    hash::{BuildHasherDefault, Hasher},
    sync::Arc,
};

const NONE: usize = usize::MAX;

pub struct Index {
    pub(super) index: Arc<HashMap<String, usize>>,
    pub(super) edge_positions: Vec<usize>,
    pub(super) edge_count: usize,
    /// Per node, the last node with its id, which stands for all of them.
    pub(super) canonical: Vec<usize>,
    /// Each node's owners in edge order, unknown endpoints left out.
    pub(super) parents: Adjacency,
    /// Workload and target of each usage reference to a known node.
    pub(super) references: Vec<(usize, usize)>,
    pub(super) endpoints: Vec<Option<(usize, usize)>>,
    /// Per canonical node: a historical ReplicaSet, which the toggle hides.
    pub(super) historical: Vec<bool>,
    ranks: Vec<usize>,
    pub(super) locals: Vec<Encoded>,
    /// Dense ranks of `locals`, so ordering siblings compares integers.
    local_ranks: Vec<usize>,
    /// The clusters the nodes belong to.
    pub(super) clusters: Vec<String>,
    /// The first node of each `identity_hash`; `next_identity` links the rest
    /// in node order.
    first_identity: HashMap<u64, usize, BuildHasherDefault<Prehashed>>,
    next_identity: Vec<usize>,
    /// Per node, its kind and API version as an index into `variant_nodes`.
    pub(super) variants: Vec<usize>,
    /// One node of each distinct kind and API version.
    variant_nodes: Vec<usize>,
    pub(super) stable_layout: Option<StableLayout>,
}

/// The layout order of the unfiltered graph. It holds for any filtered graph
/// that keeps every owner of the nodes it keeps.
pub(super) struct StableLayout {
    pub(super) depth: Vec<i32>,
    pub(super) order: Vec<usize>,
    /// The canonical nodes in layout order.
    pub(super) sequence: Vec<usize>,
}

/// `identity_hash` values are SipHash output already.
#[derive(Default)]
struct Prehashed(u64);

impl Hasher for Prehashed {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = self.0.rotate_left(8) ^ u64::from(byte);
        }
    }
    fn write_u64(&mut self, value: u64) {
        self.0 = value;
    }
}

impl Index {
    pub fn new(topology: &ResourceTopology) -> Self {
        let nodes = &topology.nodes;
        // The graph keeps the last node of a repeated id, so the index does too.
        let index: HashMap<_, _> = nodes
            .iter()
            .enumerate()
            .map(|(i, node)| (node.id.clone(), i))
            .collect();
        let canonical = nodes.iter().map(|node| index[node.id.as_str()]).collect();
        let edge_index: HashMap<_, _> = topology
            .edges
            .iter()
            .enumerate()
            .map(|(i, edge)| (edge.id.as_str(), i))
            .collect();
        let endpoints: Vec<Option<(usize, usize)>> = topology
            .edges
            .iter()
            .map(|edge| {
                Some((
                    *index.get(edge.source.as_str())?,
                    *index.get(edge.target.as_str())?,
                ))
            })
            .collect();
        let known: Vec<(usize, usize)> = endpoints.iter().flatten().copied().collect();
        let (parents, _) = Adjacency::pair(nodes.len(), &known, true);
        let historical = historical_replicasets(topology, &parents, &known);
        let locals: Vec<_> = nodes
            .iter()
            .map(|node| Encoded::new(layout::local_key(node)))
            .collect();

        let mut clusters: Vec<String> = Vec::new();
        let mut variants = Vec::with_capacity(nodes.len());
        let mut variant_nodes = Vec::new();
        let mut variant_ids = HashMap::new();
        let mut references = Vec::new();
        for (i, node) in nodes.iter().enumerate() {
            let summary = &node.summary;
            if !clusters.contains(&summary.cluster) {
                clusters.push(summary.cluster.clone());
            }
            variants.push(
                *variant_ids
                    .entry((summary.kind.as_str(), summary.api_version.as_deref()))
                    .or_insert_with(|| {
                        variant_nodes.push(i);
                        variant_nodes.len() - 1
                    }),
            );
            for usage in &node.references {
                if let Some(&target) = index.get(&usage.target) {
                    references.push((index[node.id.as_str()], target));
                }
            }
        }
        let mut first_identity: HashMap<u64, usize, BuildHasherDefault<Prehashed>> =
            HashMap::with_capacity_and_hasher(nodes.len(), BuildHasherDefault::default());
        let mut next_identity = vec![NONE; nodes.len()];
        for (i, node) in nodes.iter().enumerate().rev() {
            if let Some(next) = first_identity.insert(identity_hash(&node.summary), i) {
                next_identity[i] = next;
            }
        }

        let mut built = Self {
            ranks: layout::node_ranks(nodes),
            local_ranks: local_ranks(&locals),
            edge_positions: topology
                .edges
                .iter()
                .map(|edge| edge_index[edge.id.as_str()])
                .collect(),
            edge_count: topology.edges.len(),
            index: Arc::new(index),
            canonical,
            parents,
            references,
            endpoints,
            historical,
            locals,
            clusters,
            first_identity,
            next_identity,
            variants,
            variant_nodes,
            stable_layout: None,
        };
        // Raw duplicate edges can resolve to a different parent after filtering.
        if edge_index.len() == topology.edges.len() {
            built.stable_layout = StableLayout::new(topology, &built);
        }
        built
    }

    pub(super) fn rank(&self, index: usize) -> usize {
        self.ranks[index]
    }

    pub(super) fn local_rank(&self, index: usize) -> usize {
        self.local_ranks[index]
    }

    /// Whether no two nodes share an id.
    pub fn unique_ids(&self) -> bool {
        self.index.len() == self.canonical.len()
    }

    /// The node that stands for `id`.
    pub fn position(&self, id: &str) -> Option<usize> {
        self.index.get(id).copied()
    }

    /// One node of each distinct kind and API version, in the order that the
    /// `links` mask of `prepare_changed` follows.
    pub fn variant_nodes(&self) -> &[usize] {
        &self.variant_nodes
    }

    /// The nodes whose `identity_hash` is `hash`, in node order. Equal hashes
    /// still need their fields compared.
    pub(super) fn identified(&self, hash: u64) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(self.first_identity.get(&hash).copied(), move |&node| {
            Some(self.next_identity[node]).filter(|&next| next != NONE)
        })
    }
}

/// Whether `b` lays out exactly as `a`: every field that `Index`, `prepare` or
/// `view` reads is equal. Status, health, age and the rest only reach the cards
/// and edge pulses, which read the current topology when they are drawn.
pub fn same_structure(a: &ResourceTopology, b: &ResourceTopology) -> bool {
    a.nodes.len() == b.nodes.len()
        && a.edges.len() == b.edges.len()
        && a.nodes.iter().zip(&b.nodes).all(|(a, b)| same_node(a, b))
        && a.edges
            .iter()
            .zip(&b.edges)
            .all(|(a, b)| a.id == b.id && a.source == b.source && a.target == b.target)
}

fn same_node(a: &TopologyNode, b: &TopologyNode) -> bool {
    a.id == b.id
        && a.kind == b.kind
        && a.name == b.name
        && a.namespace == b.namespace
        && a.deployment_revision == b.deployment_revision
        && a.summary.cluster == b.summary.cluster
        && a.summary.kind == b.summary.kind
        && a.summary.namespace == b.summary.namespace
        && a.summary.name == b.summary.name
        && a.summary.api_version == b.summary.api_version
        && a.summary.dynamic == b.summary.dynamic
        && a.summary.created_at == b.summary.created_at
        && a.references.len() == b.references.len()
        && a.references
            .iter()
            .zip(&b.references)
            .all(|(a, b)| a.target == b.target && a.usage == b.usage)
}

/// Equal ranks have equal text.
fn local_ranks(locals: &[Encoded]) -> Vec<usize> {
    let compare = |a: usize, b: usize| {
        let (a, b) = (&locals[a], &locals[b]);
        a.primary()
            .cmp(b.primary())
            .then_with(|| tie_chars(a.text.chars(), b.text.chars()))
    };
    let mut sorted: Vec<usize> = (0..locals.len()).collect();
    sorted.sort_unstable_by(|&a, &b| compare(a, b));
    let mut ranks = vec![0; locals.len()];
    let mut rank = 0;
    for (at, &local) in sorted.iter().enumerate() {
        if at > 0 && compare(sorted[at - 1], local).is_ne() {
            rank += 1;
        }
        ranks[local] = rank;
    }
    ranks
}

/// `filterHistoricalReplicaSets`: a ReplicaSet with no Pod children whose
/// revision is below its Deployment parent's revision.
fn historical_replicasets(
    topology: &ResourceTopology,
    parents: &Adjacency,
    edges: &[(usize, usize)],
) -> Vec<bool> {
    let nodes = &topology.nodes;
    let mut owns_pods = vec![false; nodes.len()];
    for &(source, target) in edges {
        if nodes[target].kind == "Pod" {
            owns_pods[source] = true;
        }
    }
    (0..nodes.len())
        .map(|index| {
            let node = &nodes[index];
            let Some(revision) = node.deployment_revision else {
                return false;
            };
            if node.kind != "ReplicaSet" || owns_pods[index] {
                return false;
            }
            parents[index]
                .iter()
                .map(|&parent| &nodes[parent])
                .find(|parent| parent.kind == "Deployment")
                .and_then(|deployment| deployment.deployment_revision)
                .is_some_and(|deployment| revision < deployment)
        })
        .collect()
}

impl StableLayout {
    fn new(topology: &ResourceTopology, source: &Index) -> Option<Self> {
        let graph = layout::Graph::ranked(
            topology.nodes.iter().enumerate(),
            topology.edges.iter().enumerate(),
            source,
        );
        let mut incoming: Vec<_> = (0..graph.nodes.len())
            .map(|i| graph.parents[i].len())
            .collect();
        let mut pending: Vec<_> = (0..graph.nodes.len())
            .filter(|&i| incoming[i] == 0)
            .collect();
        let mut visited = 0;
        while let Some(node) = pending.pop() {
            visited += 1;
            for &child in &graph.children[node] {
                incoming[child] -= 1;
                if incoming[child] == 0 {
                    pending.push(child);
                }
            }
        }
        if visited != graph.nodes.len() {
            return None;
        }
        // Ancestor-closed filtering leaves DAG depths and relative path order
        // unchanged. Placement still depends on the remaining children.
        let depth = layout::depths(&graph);
        let mut scratch = layout::Scratch::default();
        let order = layout::order_keys(
            &graph,
            &depth,
            &graph.source_nodes,
            &source.locals,
            &mut scratch,
        );
        if !scratch.preserves_root_order() {
            return None;
        }
        let mut stable = Self {
            depth: vec![0; topology.nodes.len()],
            order: vec![0; topology.nodes.len()],
            sequence: layout::sorted(&graph, &depth, &order)
                .into_iter()
                .map(|node| graph.source_nodes[node])
                .collect(),
        };
        for (i, &raw) in graph.source_nodes.iter().enumerate() {
            stable.depth[raw] = depth[i];
            stable.order[raw] = order[i];
        }
        Some(stable)
    }
}
