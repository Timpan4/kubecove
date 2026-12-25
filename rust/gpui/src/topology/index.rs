//! What the map derives from one topology alone, whichever rows are visible.
//! It holds no UI state, so a large topology is indexed off the UI thread, and
//! a refresh that leaves the graph's structure alone keeps the previous index.

use super::layout::{self, Adjacency};
use crate::{
    collate::{Encoded, tie_chars},
    model::identity_hash,
};
use kubecove_lib::models::{
    ResourceSummary, ResourceTopology, TopologyEdge, TopologyNode, topology_workloads,
};
use std::{
    collections::HashMap,
    hash::{BuildHasherDefault, Hasher},
    sync::Arc,
};

/// Node numbers are positions in `ResourceTopology::nodes`, and edge numbers are
/// positions in `ResourceTopology::edges`.
pub struct Index {
    /// The last node with each id.
    pub(super) index: Arc<HashMap<String, usize>>,
    /// Per edge, the last edge with its id, which stands for all of them.
    pub(super) edge_positions: Vec<usize>,
    pub(super) edge_count: usize,
    /// Per node, the last node with its id, which stands for all of them.
    pub(super) canonical: Vec<usize>,
    /// Each node's owners in edge order, unknown endpoints left out.
    pub(super) parents: Adjacency,
    /// Workload and target of each usage reference to a known node.
    pub(super) references: Vec<(usize, usize)>,
    /// Source and target of each edge between known nodes.
    pub(super) endpoints: Vec<Option<(usize, usize)>>,
    /// Per canonical node: a historical ReplicaSet, which the toggle hides.
    pub(super) historical: Vec<bool>,
    ranks: Vec<usize>,
    pub(super) locals: Vec<Encoded>,
    /// Dense ranks of `locals`, so ordering siblings compares integers.
    local_ranks: Vec<usize>,
    /// The clusters the nodes belong to.
    pub(super) clusters: Vec<String>,
    identities: IdentityChains,
    /// Per node, its kind and API version as an index into `variant_nodes`.
    pub(super) variants: Vec<usize>,
    /// Per node, the node that heads its workload, or `NO_WORKLOAD`. Computed here with the
    /// backend's function, so a graph from an older server has groups too.
    pub(super) workloads: Vec<i32>,
    /// One node of each distinct kind and API version.
    variant_nodes: Vec<usize>,
    pub(super) stable_layout: Option<StableLayout>,
}

/// The layout order of the unfiltered graph. It holds for any filtered graph
/// that keeps every owner of the nodes it keeps.
pub(super) struct StableLayout {
    /// Per topology node, as `order` is.
    pub(super) depth: Vec<i32>,
    pub(super) order: Vec<usize>,
    /// The canonical nodes in layout order.
    pub(super) sequence: Vec<usize>,
}

impl Index {
    pub fn new(topology: &ResourceTopology) -> Self {
        let nodes = &topology.nodes;
        let edges = &topology.edges;

        // The graph keeps the last node of a repeated id, so the index does too.
        let index: HashMap<String, usize> = nodes
            .iter()
            .enumerate()
            .map(|(position, node)| (node.id.clone(), position))
            .collect();
        let last_edges: HashMap<&str, usize> = edges
            .iter()
            .enumerate()
            .map(|(position, edge)| (edge.id.as_str(), position))
            .collect();

        let endpoints = known_endpoints(edges, &index);
        let known_edges: Vec<(usize, usize)> = endpoints.iter().flatten().copied().collect();
        let (parents, _) = Adjacency::pair(nodes.len(), &known_edges, true);
        let historical = historical_replicasets(topology, &parents, &known_edges);

        let locals: Vec<Encoded> = nodes
            .iter()
            .map(|node| Encoded::new(layout::local_key(node)))
            .collect();
        let NodeTraits {
            clusters,
            variants,
            variant_nodes,
            references,
        } = NodeTraits::collect(nodes, &index);

        let workloads = topology_workloads(
            nodes,
            known_edges.iter().copied(),
            references.iter().copied(),
        );

        let mut built = Self {
            canonical: nodes.iter().map(|node| index[node.id.as_str()]).collect(),
            index: Arc::new(index),
            edge_positions: edges
                .iter()
                .map(|edge| last_edges[edge.id.as_str()])
                .collect(),
            edge_count: edges.len(),
            parents,
            references,
            endpoints,
            historical,
            ranks: layout::node_ranks(nodes),
            local_ranks: local_ranks(&locals),
            locals,
            clusters,
            identities: IdentityChains::new(nodes),
            variants,
            workloads,
            variant_nodes,
            stable_layout: None,
        };

        // Repeated edge ids can resolve to a different parent after filtering.
        let unique_edge_ids = last_edges.len() == edges.len();
        if unique_edge_ids {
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
        self.identities.nodes(hash)
    }
}

/// The nodes of each `identity_hash` in node order, linked through one flat list
/// instead of a list per hash.
struct IdentityChains {
    first: HashMap<u64, usize, BuildHasherDefault<Prehashed>>,
    /// Per node, the next node with its hash, or `END`.
    next: Vec<usize>,
}

impl IdentityChains {
    const END: usize = usize::MAX;

    fn new(nodes: &[TopologyNode]) -> Self {
        let mut first: HashMap<u64, usize, BuildHasherDefault<Prehashed>> =
            HashMap::with_capacity_and_hasher(nodes.len(), BuildHasherDefault::default());
        let mut next = vec![Self::END; nodes.len()];

        // Each node goes to the front of its chain, so the last node goes first.
        for (position, node) in nodes.iter().enumerate().rev() {
            if let Some(following) = first.insert(identity_hash(&node.summary), position) {
                next[position] = following;
            }
        }

        Self { first, next }
    }

    fn nodes(&self, hash: u64) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(self.first.get(&hash).copied(), move |&node| {
            Some(self.next[node]).filter(|&following| following != Self::END)
        })
    }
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

/// The fields of `Index` that one pass over the nodes fills.
struct NodeTraits {
    clusters: Vec<String>,
    variants: Vec<usize>,
    variant_nodes: Vec<usize>,
    references: Vec<(usize, usize)>,
}

impl NodeTraits {
    fn collect(nodes: &[TopologyNode], index: &HashMap<String, usize>) -> Self {
        let mut clusters: Vec<String> = Vec::new();
        let mut variants = Vec::with_capacity(nodes.len());
        let mut variant_nodes = Vec::new();
        let mut variant_ids = HashMap::new();
        let mut references = Vec::new();

        for (position, node) in nodes.iter().enumerate() {
            let summary = &node.summary;
            if !clusters.contains(&summary.cluster) {
                clusters.push(summary.cluster.clone());
            }

            let variant = *variant_ids
                .entry((summary.kind.as_str(), summary.api_version.as_deref()))
                .or_insert_with(|| {
                    variant_nodes.push(position);
                    variant_nodes.len() - 1
                });
            variants.push(variant);

            for reference in &node.references {
                if let Some(&target) = index.get(&reference.target) {
                    let workload = index[node.id.as_str()];
                    references.push((workload, target));
                }
            }
        }

        Self {
            clusters,
            variants,
            variant_nodes,
            references,
        }
    }
}

fn known_endpoints(
    edges: &[TopologyEdge],
    index: &HashMap<String, usize>,
) -> Vec<Option<(usize, usize)>> {
    edges
        .iter()
        .map(|edge| {
            let source = *index.get(edge.source.as_str())?;
            let target = *index.get(edge.target.as_str())?;
            Some((source, target))
        })
        .collect()
}

/// Whether `next` lays out exactly as `previous`: every field that `Index`,
/// `prepare` or `view` reads is equal. Status, health, age and the rest only reach
/// the cards and edge pulses, which read the current topology when they are drawn.
pub fn same_structure(previous: &ResourceTopology, next: &ResourceTopology) -> bool {
    previous.nodes.len() == next.nodes.len()
        && previous.edges.len() == next.edges.len()
        && previous
            .nodes
            .iter()
            .zip(&next.nodes)
            .all(|(previous, next)| same_node(previous, next))
        && previous
            .edges
            .iter()
            .zip(&next.edges)
            .all(|(previous, next)| same_edge(previous, next))
}

fn same_edge(previous: &TopologyEdge, next: &TopologyEdge) -> bool {
    previous.id == next.id && previous.source == next.source && previous.target == next.target
}

fn same_node(previous: &TopologyNode, next: &TopologyNode) -> bool {
    previous.id == next.id
        && previous.kind == next.kind
        && previous.name == next.name
        && previous.namespace == next.namespace
        && previous.deployment_revision == next.deployment_revision
        && same_summary(&previous.summary, &next.summary)
        && same_references(previous, next)
}

fn same_summary(previous: &ResourceSummary, next: &ResourceSummary) -> bool {
    previous.cluster == next.cluster
        && previous.kind == next.kind
        && previous.namespace == next.namespace
        && previous.name == next.name
        && previous.api_version == next.api_version
        && previous.dynamic == next.dynamic
        && previous.created_at == next.created_at
}

fn same_references(previous: &TopologyNode, next: &TopologyNode) -> bool {
    previous.references.len() == next.references.len()
        && previous
            .references
            .iter()
            .zip(&next.references)
            .all(|(previous, next)| previous.target == next.target && previous.usage == next.usage)
}

/// Equal ranks have equal text.
fn local_ranks(locals: &[Encoded]) -> Vec<usize> {
    let compare = |left: usize, right: usize| {
        let (left, right) = (&locals[left], &locals[right]);
        left.primary()
            .cmp(right.primary())
            .then_with(|| tie_chars(left.text.chars(), right.text.chars()))
    };
    let mut sorted: Vec<usize> = (0..locals.len()).collect();
    sorted.sort_unstable_by(|&left, &right| compare(left, right));

    let mut ranks = vec![0; locals.len()];
    let mut rank = 0;
    for neighbours in sorted.windows(2) {
        let (previous, node) = (neighbours[0], neighbours[1]);
        if compare(previous, node).is_ne() {
            rank += 1;
        }
        ranks[node] = rank;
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

    let deployment_revision = |replicaset: usize| {
        parents[replicaset]
            .iter()
            .map(|&parent| &nodes[parent])
            .find(|parent| parent.kind == "Deployment")
            .and_then(|deployment| deployment.deployment_revision)
    };

    nodes
        .iter()
        .enumerate()
        .map(|(position, node)| {
            let Some(revision) = node.deployment_revision else {
                return false;
            };
            if node.kind != "ReplicaSet" || owns_pods[position] {
                return false;
            }

            deployment_revision(position).is_some_and(|current| revision < current)
        })
        .collect()
}

impl StableLayout {
    /// `None` when the graph has a cycle, or its roots do not sort as numbered.
    fn new(topology: &ResourceTopology, index: &Index) -> Option<Self> {
        let graph = layout::Graph::ranked(
            topology.nodes.iter().enumerate(),
            topology.edges.iter().enumerate(),
            index,
        );
        if !is_acyclic(&graph) {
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
            &index.locals,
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
                .map(|graph_node| graph.source_nodes[graph_node])
                .collect(),
        };
        for (graph_node, &node) in graph.source_nodes.iter().enumerate() {
            stable.depth[node] = depth[graph_node];
            stable.order[node] = order[graph_node];
        }

        Some(stable)
    }
}

/// Visits each node after all its parents, which reaches every node only without a cycle.
fn is_acyclic(graph: &layout::Graph) -> bool {
    let node_count = graph.nodes.len();
    let mut unvisited_parents: Vec<usize> = (0..node_count)
        .map(|node| graph.parents[node].len())
        .collect();
    let mut ready: Vec<usize> = (0..node_count)
        .filter(|&node| unvisited_parents[node] == 0)
        .collect();

    let mut visited_count = 0;
    while let Some(node) = ready.pop() {
        visited_count += 1;
        for &child in &graph.children[node] {
            unvisited_parents[child] -= 1;
            if unvisited_parents[child] == 0 {
                ready.push(child);
            }
        }
    }

    visited_count == node_count
}
