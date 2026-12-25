//! Accepting a topology read. A large graph is compared, indexed and dropped
//! off the UI thread. When only status, health or age changed, the index, the
//! element ids, the focus handles and the laid-out views all stay.

use super::{MapState, TopologyLoad};
use crate::topology::{self, Index};
use gpui_kit::{BackgroundExecutor, SharedString};
use kubecove_lib::models::ResourceTopology;
use std::sync::Arc;

/// Smaller graphs index faster than a thread hop is worth.
const LARGE_NODE_COUNT: usize = 512;
/// A node whose id the previous graph does not have.
const NEW_NODE: usize = usize::MAX;

fn is_large(topology: &ResourceTopology) -> bool {
    topology.nodes.len() >= LARGE_NODE_COUNT
}

/// A topology and what it alone decides.
#[derive(Clone)]
pub(super) struct Graph {
    topology: Arc<ResourceTopology>,
    index: Arc<Index>,
    node_ids: Arc<Vec<SharedString>>,
}

/// A graph ready to show, compared with the one shown when its read ended.
pub(super) struct Loaded {
    graph: Graph,
    /// The index of the graph it was compared with.
    compared_with: Option<Arc<Index>>,
    /// Per node, the compared graph's node with its id, or `NEW_NODE`. Empty when
    /// the index did not change or there was no graph to compare with.
    carried_nodes: Vec<usize>,
}

impl Loaded {
    /// Indexes a large graph on `executor`, as that would hold up input and frames.
    pub(super) async fn prepare(
        topology: Arc<ResourceTopology>,
        previous: Option<Graph>,
        executor: &BackgroundExecutor,
    ) -> Self {
        if !is_large(&topology) {
            return Self::new(topology, previous);
        }

        executor
            .spawn(async move { Self::new(topology, previous) })
            .await
    }

    fn new(topology: Arc<ResourceTopology>, previous: Option<Graph>) -> Self {
        // With repeated ids a refresh hands one node's focus handle to all of
        // them, so only unique ids can keep their handles in place.
        if let Some(previous) = &previous
            && previous.index.unique_ids()
            && topology::same_structure(&previous.topology, &topology)
        {
            return Self {
                graph: Graph {
                    topology,
                    index: previous.index.clone(),
                    node_ids: previous.node_ids.clone(),
                },
                compared_with: Some(previous.index.clone()),
                carried_nodes: Vec::new(),
            };
        }

        let node_ids = topology
            .nodes
            .iter()
            .map(|node| SharedString::from(format!("map-node:{}", node.id)))
            .collect();
        let index = Arc::new(Index::new(&topology));
        let carried_nodes = previous.as_ref().map_or_else(Vec::new, |previous| {
            carried_nodes(&previous.index, &topology)
        });

        Self {
            graph: Graph {
                topology,
                index,
                node_ids: Arc::new(node_ids),
            },
            compared_with: previous.map(|previous| previous.index),
            carried_nodes,
        }
    }
}

fn carried_nodes(previous: &Index, topology: &ResourceTopology) -> Vec<usize> {
    topology
        .nodes
        .iter()
        .map(|node| previous.position(&node.id).unwrap_or(NEW_NODE))
        .collect()
}

/// Drops a replaced graph, whose strings take a while to free when it is large.
pub(super) fn retire(graph: Option<Graph>, executor: &BackgroundExecutor) {
    if let Some(graph) = graph.filter(|graph| is_large(&graph.topology)) {
        executor.spawn(async move { drop(graph) }).detach();
    }
}

impl MapState {
    /// The shown graph, sharing its data.
    pub(super) fn graph(&self) -> Option<Graph> {
        let (TopologyLoad::Ready(topology), Some(index)) = (&self.topology, &self.index) else {
            return None;
        };
        Some(Graph {
            topology: topology.clone(),
            index: index.clone(),
            node_ids: self.node_ids.clone(),
        })
    }

    /// Shows a read topology and returns the graph it replaces, to `retire`.
    pub(super) fn show_topology(&mut self, loaded: Loaded) -> Option<Graph> {
        let shown = self.graph();
        let Loaded {
            graph,
            compared_with,
            carried_nodes: compared_nodes,
        } = loaded;

        // The kind selection decides the links again for each new topology.
        self.links_stale = true;
        self.topology = TopologyLoad::Ready(graph.topology.clone());

        let is_shown = |index: &Arc<Index>| {
            self.index
                .as_ref()
                .is_some_and(|shown_index| Arc::ptr_eq(shown_index, index))
        };
        if is_shown(&graph.index) {
            return shown;
        }

        // Another graph can have been shown since the read ended.
        let compared_with_shown = compared_with.as_ref().is_some_and(is_shown);
        let carried = match &self.index {
            None => Vec::new(),
            Some(_) if compared_with_shown => compared_nodes,
            Some(index) => carried_nodes(index, &graph.topology),
        };

        self.carry_focus(&carried, &graph);
        self.node_ids = graph.node_ids;
        self.index = Some(graph.index);
        self.clear_derived();
        shown
    }

    /// Hands the focus handles of the shown nodes to the nodes of `next` that they
    /// are carried to.
    fn carry_focus(&mut self, carried_nodes: &[usize], next: &Graph) {
        let mut handles = std::mem::take(&mut self.resource_focus);
        let unique_ids = next.index.unique_ids();

        self.resource_focus
            .extend(carried_nodes.iter().map(|&shown_node| {
                let handle = handles.get_mut(shown_node)?;
                if unique_ids {
                    handle.take()
                } else {
                    handle.clone()
                }
            }));
        self.resource_focus
            .resize_with(next.topology.nodes.len(), || None);
    }

    /// Drops the graph of an earlier person or server.
    pub(in crate::inspector) fn forget_topology(&mut self) {
        self.clear_topology(TopologyLoad::Loading);
    }

    /// Replaces the graph with `load`, which is not `Ready`, and returns the
    /// graph to `retire`.
    pub(super) fn clear_topology(&mut self, load: TopologyLoad) -> Option<Graph> {
        let shown = self.graph();
        self.topology = load;
        self.index = None;
        self.node_ids = Arc::default();
        self.resource_focus.clear();
        self.clear_derived();
        shown
    }

    fn clear_derived(&mut self) {
        self.prepared.take();
        self.built.take();
        self.unselected_built.take();
        self.edge_cache.take();
        self.unselected_edge_cache.take();
    }
}
