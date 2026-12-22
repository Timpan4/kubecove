//! Accepting a topology read. A large graph is compared, indexed and dropped
//! off the UI thread. When only status, health or age changed, the index, the
//! element ids, the focus handles and the laid-out views all stay.

use super::{MapState, TopologyLoad};
use crate::topology::{self, Index};
use gpui_kit::{BackgroundExecutor, SharedString};
use kubecove_lib::models::ResourceTopology;
use std::sync::Arc;

/// Graphs below this many nodes index faster than a thread hop is worth.
const LARGE: usize = 512;
const NONE: usize = usize::MAX;

pub(super) fn large(topology: &ResourceTopology) -> bool {
    topology.nodes.len() >= LARGE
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
    previous: Option<Arc<Index>>,
    /// Per node, the previous graph's node with its id, or `NONE`. Empty when
    /// the index did not change or there was no previous graph.
    carried: Vec<usize>,
}

impl Loaded {
    pub(super) fn new(topology: Arc<ResourceTopology>, previous: Option<Graph>) -> Self {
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
                previous: Some(previous.index.clone()),
                carried: Vec::new(),
            };
        }
        let node_ids = topology
            .nodes
            .iter()
            .map(|node| SharedString::from(format!("map-node:{}", node.id)))
            .collect();
        let index = Arc::new(Index::new(&topology));
        Self {
            carried: previous.as_ref().map_or_else(Vec::new, |previous| {
                carried_nodes(&previous.index, &topology)
            }),
            previous: previous.map(|previous| previous.index),
            graph: Graph {
                topology,
                index,
                node_ids: Arc::new(node_ids),
            },
        }
    }
}

fn carried_nodes(previous: &Index, topology: &ResourceTopology) -> Vec<usize> {
    topology
        .nodes
        .iter()
        .map(|node| previous.position(&node.id).unwrap_or(NONE))
        .collect()
}

/// Drops a replaced graph, whose strings take a while to free when it is large.
pub(super) fn retire(graph: Option<Graph>, executor: &BackgroundExecutor) {
    if let Some(graph) = graph.filter(|graph| large(&graph.topology)) {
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
            previous,
            carried,
        } = loaded;
        // The kind selection decides the links again for each new topology.
        self.links_stale = true;
        self.topology = TopologyLoad::Ready(graph.topology.clone());
        if self
            .index
            .as_ref()
            .is_some_and(|index| Arc::ptr_eq(index, &graph.index))
        {
            return shown;
        }
        let compared = match (&self.index, &previous) {
            (Some(shown), Some(previous)) => Arc::ptr_eq(shown, previous),
            (None, None) => true,
            _ => false,
        };
        let carried = match &self.index {
            Some(index) if !compared => carried_nodes(index, &graph.topology),
            Some(_) => carried,
            None => Vec::new(),
        };
        let mut handles = std::mem::take(&mut self.resource_focus);
        let unique = graph.index.unique_ids();
        self.resource_focus.extend(carried.iter().map(|&node| {
            let handle = handles.get_mut(node)?;
            if unique {
                handle.take()
            } else {
                handle.clone()
            }
        }));
        self.resource_focus
            .resize_with(graph.topology.nodes.len(), || None);
        self.node_ids = graph.node_ids;
        self.index = Some(graph.index);
        self.clear_derived();
        shown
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
