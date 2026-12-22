//! Index-based view of topology inputs, shared by the ownership and network builders.
//! Resources are addressed by position in ascending node-id order. Links hold positions,
//! and each input moves into its node once, when the order of the nodes is known.

use super::topology::{
    TopologyInputResource, input_node_id, node_from_owned_input, topology_edge_id,
    topology_kind_rank,
};
use crate::commands::MIN_RESOURCES_PER_THREAD;
use crate::models::{TopologyEdge, TopologyNode, TopologyRelation};
use rayon::prelude::*;

pub(super) struct TopologyRows {
    inputs: Vec<TopologyInputResource>,
    /// The node id of each input.
    ids: Vec<String>,
    /// The input at each position: ascending by id, without repeated ids.
    input_indices: Vec<usize>,
}

/// An edge whose ends are positions.
pub(super) struct TopologyLink {
    pub(super) source: usize,
    pub(super) target: usize,
    pub(super) relation: TopologyRelation,
}

impl TopologyRows {
    /// For a repeated id the last input wins, as a map insert would.
    pub(super) fn new(inputs: Vec<TopologyInputResource>) -> Self {
        let ids: Vec<String> = inputs
            .par_iter()
            .with_min_len(MIN_RESOURCES_PER_THREAD)
            .map(input_node_id)
            .collect();
        let mut input_indices: Vec<usize> = (0..inputs.len()).collect();

        // Put the last input of a repeated id first, so deduplication retains it.
        input_indices.par_sort_unstable_by(|&a, &b| ids[a].cmp(&ids[b]).then_with(|| b.cmp(&a)));
        input_indices.dedup_by(|later, kept| ids[*later] == ids[*kept]);

        Self {
            inputs,
            ids,
            input_indices,
        }
    }

    pub(super) fn len(&self) -> usize {
        self.input_indices.len()
    }

    pub(super) fn id(&self, position: usize) -> &str {
        &self.ids[self.input_indices[position]]
    }

    pub(super) fn input(&self, position: usize) -> &TopologyInputResource {
        &self.inputs[self.input_indices[position]]
    }

    /// Inputs by ascending position.
    pub(super) fn inputs(&self) -> impl Iterator<Item = &TopologyInputResource> {
        self.input_indices.iter().map(|&index| &self.inputs[index])
    }

    pub(super) fn position(&self, id: &str) -> Option<usize> {
        self.input_indices
            .binary_search_by(|&index| self.ids[index].as_str().cmp(id))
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
        keyed.par_sort_unstable();

        keyed.iter().map(|&(_, _, _, position)| position).collect()
    }

    /// Moves the inputs at `order` into nodes. Each position may appear once.
    pub(super) fn into_nodes(self, order: &[usize]) -> Vec<TopologyNode> {
        let Self {
            inputs,
            mut ids,
            input_indices,
        } = self;
        let mut remaining_inputs: Vec<Option<TopologyInputResource>> =
            inputs.into_iter().map(Some).collect();

        let mut ordered_inputs = Vec::with_capacity(order.len());
        for &position in order {
            let index = input_indices[position];
            if let Some(input) = remaining_inputs[index].take() {
                ordered_inputs.push((std::mem::take(&mut ids[index]), input));
            }
        }

        // Nodes are large, so the result is allocated once at its exact size.
        let mut nodes = Vec::with_capacity(ordered_inputs.len());
        nodes.par_extend(
            ordered_inputs
                .into_par_iter()
                .with_min_len(MIN_RESOURCES_PER_THREAD)
                .map(|(id, input)| node_from_owned_input(id, input)),
        );

        nodes
    }
}

/// The edges of `links` by ascending id. `end_id` names the node at each link end.
pub(super) fn sorted_edges<'a>(
    links: Vec<TopologyLink>,
    end_id: impl Fn(usize) -> &'a str + Send + Sync,
) -> Vec<TopologyEdge> {
    let mut edges: Vec<TopologyEdge> = links
        .into_par_iter()
        .with_min_len(MIN_RESOURCES_PER_THREAD)
        .map(|link| topology_edge(end_id(link.source), end_id(link.target), link.relation))
        .collect();
    edges.par_sort_by(|a, b| a.id.cmp(&b.id));

    edges
}

fn topology_edge(source: &str, target: &str, relation: TopologyRelation) -> TopologyEdge {
    TopologyEdge {
        id: topology_edge_id(source, target, relation),
        source: source.to_string(),
        target: target.to_string(),
        relation,
    }
}
