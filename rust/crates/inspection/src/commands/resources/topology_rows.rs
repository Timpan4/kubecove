//! Index-based view of topology inputs, shared by the ownership and network builders.
//! Resources are addressed by position in ascending node-id order. Links hold positions,
//! and each input moves into its node once, when the order of the nodes is known.
use super::topology::{
    TopologyInputResource, input_node_id, node_from_owned_input, topology_edge_id,
    topology_kind_rank,
};
use crate::models::{TopologyEdge, TopologyNode, TopologyRelation};

pub(super) struct TopologyRows {
    inputs: Vec<TopologyInputResource>,
    /// The node id of each input.
    ids: Vec<String>,
    /// Input indices in ascending id order, without repeated ids.
    rows: Vec<usize>,
}

impl TopologyRows {
    /// For a repeated id the last input wins, as a map insert would.
    pub(super) fn new(inputs: Vec<TopologyInputResource>) -> Self {
        let ids: Vec<String> = inputs.iter().map(input_node_id).collect();
        let mut rows: Vec<usize> = (0..inputs.len()).collect();
        // Put the last input of a repeated id first, so deduplication retains it.
        rows.sort_by(|&a, &b| ids[a].cmp(&ids[b]).then_with(|| b.cmp(&a)));
        rows.dedup_by(|later, kept| ids[*later] == ids[*kept]);
        Self { inputs, ids, rows }
    }

    pub(super) fn len(&self) -> usize {
        self.rows.len()
    }

    pub(super) fn id(&self, position: usize) -> &str {
        &self.ids[self.rows[position]]
    }

    pub(super) fn input(&self, position: usize) -> &TopologyInputResource {
        &self.inputs[self.rows[position]]
    }

    /// Inputs by ascending position.
    pub(super) fn inputs(&self) -> impl Iterator<Item = &TopologyInputResource> {
        self.rows.iter().map(|&row| &self.inputs[row])
    }

    pub(super) fn position(&self, id: &str) -> Option<usize> {
        self.rows
            .binary_search_by(|&row| self.ids[row].as_str().cmp(id))
            .ok()
    }

    /// Orders positions by kind rank, namespace and name, then by position.
    pub(super) fn display_order(&self, positions: impl Iterator<Item = usize>) -> Vec<usize> {
        let mut keyed: Vec<(usize, Option<&str>, &str, usize)> = Vec::with_capacity(self.len());
        keyed.extend(positions.map(|position| {
            let summary = &self.input(position).summary;
            (
                topology_kind_rank(&summary.kind),
                summary.namespace.as_deref(),
                summary.name.as_str(),
                position,
            )
        }));
        keyed.sort();
        keyed.iter().map(|&(_, _, _, position)| position).collect()
    }

    /// Moves the inputs at `order` into nodes. Each position may appear once.
    pub(super) fn into_nodes(self, order: &[usize]) -> Vec<TopologyNode> {
        let Self {
            inputs,
            mut ids,
            rows,
        } = self;
        let mut slots: Vec<Option<TopologyInputResource>> = inputs.into_iter().map(Some).collect();
        // Nodes are large, so the result is allocated once at its exact size.
        let mut nodes = Vec::with_capacity(order.len());
        for &position in order {
            let row = rows[position];
            if let Some(input) = slots[row].take() {
                nodes.push(node_from_owned_input(std::mem::take(&mut ids[row]), input));
            }
        }
        nodes
    }
}

pub(super) fn topology_edge(
    source: &str,
    target: &str,
    relation: TopologyRelation,
) -> TopologyEdge {
    TopologyEdge {
        id: topology_edge_id(source, target, relation),
        source: source.to_string(),
        target: target.to_string(),
        relation,
    }
}
