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
    topology: Arc<Index>,
    rows: RowsId,
    /// Canonical node and row of each matching pair.
    matches: Vec<(usize, usize)>,
    layout: RefCell<layout::Scratch>,
    filter: RefCell<Filter>,
}

#[derive(Default)]
struct Filter {
    kept: Vec<bool>,
    matched: Vec<bool>,
    pending: Vec<usize>,
    /// Every known owner of a kept node is kept, which the stable layout needs.
    ancestor_closed: bool,
}

impl Deref for Source {
    type Target = Index;
    fn deref(&self) -> &Index {
        &self.topology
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
            topology: index,
            rows: rows.source().identity(),
            matches: Vec::new(),
            layout: RefCell::default(),
            filter: RefCell::default(),
        };
        source.rejoin(topology, rows);
        source
    }

    /// Matches the nodes to newly prepared rows.
    pub fn rejoin(&mut self, topology: &ResourceTopology, rows: &Visible) {
        let _span = crate::frame_profile::scope("topology", "join_rows");
        let index = &self.topology;
        let matches = &mut self.matches;
        matches.clear();
        // The rows cover every workspace context, while the graph has one
        // context's nodes. Rows carry their context index and identity hash,
        // prepared off the UI thread, so a row costs array reads and, in a
        // context with nodes, one lookup. Equal hashes compare keys.
        let prepared = rows.source();
        let with_nodes: Vec<bool> = prepared
            .context_names()
            .iter()
            .map(|context| index.clusters.contains(context))
            .collect();
        let all_rows = rows.all_rows();
        for (i, (&context, &hash)) in prepared
            .row_contexts()
            .iter()
            .zip(prepared.row_identities())
            .enumerate()
        {
            if !with_nodes[context as usize] {
                continue;
            }
            for node in index.identified(hash) {
                if loose_key(&topology.nodes[node].summary) == loose_key(&all_rows[i]) {
                    matches.push((index.canonical[node], i));
                }
            }
        }
        self.rows = prepared.identity();
    }

    pub fn matches(&self, rows: &Visible) -> bool {
        self.rows == rows.source().identity()
    }

    pub(super) fn index(&self) -> &Arc<Index> {
        &self.topology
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
                .map(|&i| (stable.depth[i], stable.order[i]))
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
    /// over `Index::variant_nodes` of kinds outside a narrowed kind selection, it keeps the matching nodes
    /// and the masked nodes one edge from them instead, as
    /// `filterTopologyByTableRows` does on the web. With `hide_historical`, the
    /// historical ReplicaSets and their edges are removed first, as
    /// `filterHistoricalReplicaSets` does on the web.
    pub(super) fn mark(&self, rows: &Visible, links: Option<&[bool]>, hide_historical: bool) {
        let mut scratch = self.filter.borrow_mut();
        let Filter {
            kept,
            matched,
            pending,
            ancestor_closed,
        } = &mut *scratch;
        kept.resize(self.canonical.len(), false);
        kept.fill(false);
        matched.resize(self.canonical.len(), false);
        matched.fill(false);
        pending.clear();
        let hidden = |node: usize| hide_historical && self.historical[node];
        for &(node, row) in &self.matches {
            if !kept[node] && rows.contains_index(row) && !hidden(node) {
                kept[node] = true;
                matched[node] = true;
                pending.push(node);
            }
        }
        if let Some(links) = links {
            let links = |node: usize| links[self.variants[node]];
            // Keep the workload's direct references without turning them into ownership edges.
            for &(source, target) in &self.references {
                kept[target] |= matched[source] && links(target) && !hidden(target);
            }
            for &(source, target) in self.endpoints.iter().flatten() {
                if hidden(source) || hidden(target) {
                    continue;
                }
                kept[target] |= matched[source] && links(target);
                kept[source] |= matched[target] && links(source);
            }
        } else {
            while let Some(node) = pending.pop() {
                for &parent in &self.parents[node] {
                    if hidden(parent) {
                        continue;
                    }
                    if !std::mem::replace(&mut kept[parent], true) {
                        pending.push(parent);
                    }
                }
            }
        }
        *ancestor_closed = (links.is_none() && !hide_historical)
            || self
                .endpoints
                .iter()
                .flatten()
                .all(|&(source, target)| kept[source] || !kept[target]);
    }

    /// Whether the last `mark` kept exactly `kept`, and so the same edges.
    pub(super) fn marked(&self, kept: &[bool]) -> bool {
        self.filter.borrow().kept == kept
    }

    /// The last `mark`: each canonical node's flag, and whether the stable
    /// layout applies.
    pub(super) fn marks(&self) -> (Vec<bool>, bool) {
        let filter = self.filter.borrow();
        (filter.kept.clone(), filter.ancestor_closed)
    }

    /// The nodes and edges `kept` leaves, as topology indices.
    pub(super) fn kept(&self, kept: &[bool]) -> (Vec<usize>, Vec<usize>) {
        (
            (0..self.canonical.len())
                .filter(|&i| kept[self.canonical[i]])
                .collect(),
            self.endpoints
                .iter()
                .enumerate()
                .filter(|(_, ends)| {
                    ends.is_some_and(|(source, target)| kept[source] && kept[target])
                })
                .map(|(i, _)| i)
                .collect(),
        )
    }

    #[cfg(test)]
    pub(super) fn filter(
        &self,
        rows: &Visible,
        links: Option<&[bool]>,
        hide_historical: bool,
    ) -> (Vec<usize>, Vec<usize>) {
        self.mark(rows, links, hide_historical);
        self.kept(&self.marks().0)
    }
}
