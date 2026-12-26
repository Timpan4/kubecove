//! A topology index joined to the visible rows, with reusable filtering and
//! layout work buffers.

use super::{Index, layout, loose_key};
use crate::model::{RowsId, Visible};
use kubecove_lib::models::ResourceTopology;
use std::{cell::RefCell, ops::Deref, sync::Arc};

#[cfg(test)]
mod layout_tests;
#[cfg(test)]
mod tests;

/// A topology's index joined to the rows its nodes stand for.
pub struct Source {
    topology_index: Arc<Index>,
    rows: RowsId,
    matches: Vec<RowMatch>,
    /// The nodes of the open group, while the map shows one group only.
    branch: Option<Vec<bool>>,
    layout: RefCell<layout::Scratch>,
    filter: RefCell<Filter>,
}

/// A node and a row of the same resource.
struct RowMatch {
    canonical_node: usize,
    row: usize,
}

/// The last `Source::mark`, by canonical node.
#[derive(Default)]
struct Filter {
    kept: Vec<bool>,
    /// The kept nodes that match a visible row themselves.
    matched: Vec<bool>,
    /// Matched nodes, and then kept ancestors, whose owners are still to be kept.
    pending: Vec<usize>,
    /// Every known owner of a kept node is kept, which the stable layout needs.
    ancestor_closed: bool,
}

impl Filter {
    fn reset(&mut self, node_count: usize) {
        self.kept.resize(node_count, false);
        self.kept.fill(false);
        self.matched.resize(node_count, false);
        self.matched.fill(false);
        self.pending.clear();
    }
}

/// The part of a topology that a filter keeps.
pub(super) struct KeptGraph {
    /// Per canonical node, whether it was kept.
    pub(super) kept: Vec<bool>,
    pub(super) ancestor_closed: bool,
    /// Topology indices, repeated ids included.
    pub(super) nodes: Vec<usize>,
    pub(super) edges: Vec<usize>,
}

impl Deref for Source {
    type Target = Index;

    fn deref(&self) -> &Index {
        &self.topology_index
    }
}

impl Source {
    #[cfg(any(test, debug_assertions, feature = "topology-spike"))]
    pub fn new(topology: &ResourceTopology, rows: &Visible) -> Self {
        Self::join(Arc::new(Index::new(topology)), topology, rows)
    }

    /// `index` describes `topology`'s structure.
    pub fn join(index: Arc<Index>, topology: &ResourceTopology, rows: &Visible) -> Self {
        let mut source = Self {
            topology_index: index,
            rows: rows.source().identity(),
            matches: Vec::new(),
            branch: None,
            layout: RefCell::default(),
            filter: RefCell::default(),
        };
        source.rejoin(topology, rows);
        source
    }

    /// Matches the nodes to newly prepared rows.
    pub fn rejoin(&mut self, topology: &ResourceTopology, rows: &Visible) {
        let _span = crate::frame_profile::scope("topology", "join_rows");
        let index = &self.topology_index;
        self.matches.clear();

        // The rows cover every workspace context, while the graph has one
        // context's nodes. Rows carry their context index and identity hash,
        // prepared off the UI thread, so a row costs array reads and, in a
        // context with nodes, one lookup.
        let prepared = rows.source();
        let all_rows = rows.all_rows();
        let context_has_nodes: Vec<bool> = prepared
            .context_names()
            .iter()
            .map(|context| index.clusters.contains(context))
            .collect();
        let row_keys = prepared
            .row_contexts()
            .iter()
            .zip(prepared.row_identities());

        for (row, (&context, &hash)) in row_keys.enumerate() {
            // Contexts are positions in `context_names`, so they fit `usize`.
            if !context_has_nodes[context as usize] {
                continue;
            }
            // Different resources can have equal hashes.
            for node in index.identified(hash) {
                if loose_key(&topology.nodes[node].summary) == loose_key(&all_rows[row]) {
                    self.matches.push(RowMatch {
                        canonical_node: index.canonical[node],
                        row,
                    });
                }
            }
        }

        self.rows = prepared.identity();
    }

    /// Limits later marks to `branch`, or to the whole graph without one.
    pub fn set_branch(&mut self, branch: Option<Vec<bool>>) {
        self.branch = branch;
    }

    pub fn matches(&self, rows: &Visible) -> bool {
        self.rows == rows.source().identity()
    }

    pub(super) fn index(&self) -> &Arc<Index> {
        &self.topology_index
    }

    /// `ancestor_closed` says every kept node's parents were kept, which the
    /// precomputed layout needs.
    pub(super) fn depth_and_order(
        &self,
        graph: &layout::Graph,
        ancestor_closed: bool,
    ) -> (Vec<i32>, Vec<usize>) {
        if let Some(stable) = self.stable_layout.as_ref().filter(|_| ancestor_closed) {
            return graph
                .source_nodes
                .iter()
                .map(|&node| (stable.depth[node], stable.order[node]))
                .unzip();
        }

        let depth_span = crate::frame_profile::scope("topology", "depth");
        let depth = layout::depths(graph);
        drop(depth_span);

        let _order_span = crate::frame_profile::scope("topology", "order");
        let order = layout::order_keys(
            graph,
            &depth,
            &graph.source_nodes,
            &self.locals,
            &mut self.layout.borrow_mut(),
        );

        (depth, order)
    }

    /// The graph's nodes in layout order. The stable sequence is a stable sort
    /// of all nodes by the same comparison, so its kept part is the sort of the
    /// kept nodes.
    pub(super) fn sorted(
        &self,
        graph: &layout::Graph,
        depth: &[i32],
        order: &[usize],
        ancestor_closed: bool,
    ) -> Vec<usize> {
        match &self.stable_layout {
            Some(stable) if ancestor_closed => stable
                .sequence
                .iter()
                .filter_map(|&node| graph.index.at(node))
                .collect(),
            _ => layout::sorted(graph, depth, order),
        }
    }

    /// Marks the nodes matching `rows` and their ancestors. With `links`, a mask
    /// over `Index::variant_nodes` of kinds outside a narrowed kind selection, it
    /// keeps the matching nodes and the masked nodes one edge from them instead, as
    /// `filterTopologyByTableRows` does on the web. With `hide_historical`, the
    /// historical ReplicaSets and their edges are removed first, as
    /// `filterHistoricalReplicaSets` does on the web.
    pub(super) fn mark(&self, rows: &Visible, links: Option<&[bool]>, hide_historical: bool) {
        let filter = &mut *self.filter.borrow_mut();
        let outside = |node: usize| self.branch.as_ref().is_some_and(|branch| !branch[node]);
        let is_hidden = |node: usize| (hide_historical && self.historical[node]) || outside(node);

        filter.reset(self.canonical.len());
        self.keep_matches(filter, rows, is_hidden);
        if let Some(links) = links {
            let is_link = |node: usize| links[self.variants[node]];
            self.keep_linked(filter, is_link, is_hidden);
        } else {
            self.keep_ancestors(filter, is_hidden);
        }

        let kept_all_ancestors = links.is_none() && !hide_historical && self.branch.is_none();
        filter.ancestor_closed = kept_all_ancestors || self.keeps_every_owner(&filter.kept);
    }

    fn keep_matches(&self, filter: &mut Filter, rows: &Visible, is_hidden: impl Fn(usize) -> bool) {
        for &RowMatch {
            canonical_node: node,
            row,
        } in &self.matches
        {
            if !filter.kept[node] && rows.contains_index(row) && !is_hidden(node) {
                filter.kept[node] = true;
                filter.matched[node] = true;
                filter.pending.push(node);
            }
        }
    }

    fn keep_linked(
        &self,
        filter: &mut Filter,
        is_link: impl Fn(usize) -> bool,
        is_hidden: impl Fn(usize) -> bool,
    ) {
        let Filter { kept, matched, .. } = filter;

        // Keep the workload's direct references without turning them into ownership edges.
        for &(workload, target) in &self.references {
            kept[target] |= matched[workload] && is_link(target) && !is_hidden(target);
        }

        for &(source, target) in self.endpoints.iter().flatten() {
            if is_hidden(source) || is_hidden(target) {
                continue;
            }
            kept[target] |= matched[source] && is_link(target);
            kept[source] |= matched[target] && is_link(source);
        }
    }

    fn keep_ancestors(&self, filter: &mut Filter, is_hidden: impl Fn(usize) -> bool) {
        while let Some(node) = filter.pending.pop() {
            for &parent in &self.parents[node] {
                if is_hidden(parent) {
                    continue;
                }

                let already_kept = std::mem::replace(&mut filter.kept[parent], true);
                if !already_kept {
                    filter.pending.push(parent);
                }
            }
        }
    }

    fn keeps_every_owner(&self, kept: &[bool]) -> bool {
        self.endpoints
            .iter()
            .flatten()
            .all(|&(owner, owned)| kept[owner] || !kept[owned])
    }

    /// Whether the last `mark` kept exactly `kept`, and so the same edges.
    pub(super) fn marked(&self, kept: &[bool]) -> bool {
        self.filter.borrow().kept == kept
    }

    /// What the last `mark` leaves of the topology.
    pub(super) fn kept_graph(&self) -> KeptGraph {
        let filter = self.filter.borrow();
        let kept = filter.kept.clone();

        let nodes = (0..self.canonical.len())
            .filter(|&node| kept[self.canonical[node]])
            .collect();
        let edges = self
            .endpoints
            .iter()
            .enumerate()
            .filter(|(_, endpoints)| {
                endpoints.is_some_and(|(source, target)| kept[source] && kept[target])
            })
            .map(|(edge, _)| edge)
            .collect();

        KeptGraph {
            kept,
            ancestor_closed: filter.ancestor_closed,
            nodes,
            edges,
        }
    }

    #[cfg(test)]
    pub(super) fn filter(
        &self,
        rows: &Visible,
        links: Option<&[bool]>,
        hide_historical: bool,
    ) -> (Vec<usize>, Vec<usize>) {
        self.mark(rows, links, hide_historical);
        let graph = self.kept_graph();

        (graph.nodes, graph.edges)
    }
}
