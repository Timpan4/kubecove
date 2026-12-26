//! Ownership-map view model, ported from `topology-view.ts`,
//! `topology-implementation.ts` and the table filter in
//! `resourceBrowserModel.ts`. Rendering lives in `inspector/map.rs`.

pub mod groups;
mod index;
mod layout;
mod references;
mod sections;
pub use index::{Index, same_structure};
pub(crate) use layout::{CANVAS_PADDING, SUPPORT_HEIGHT};
use references::References;
mod source;
use source::KeptGraph;
pub use source::Source;
pub mod node;
#[cfg(any(debug_assertions, feature = "topology-spike"))]
pub mod synthetic;

use crate::model::{Visible, identity_hash};
use kubecove_lib::models::{ResourceSummary, ResourceTopology};
use layout::{Graph, NODE_HEIGHT, NODE_WIDTH, STANDALONE_NODE_WIDTH};
#[cfg(test)]
use std::collections::HashMap;
use std::{collections::HashSet, sync::Arc};

/// xyflow's `minZoom` and `maxZoom` for the ownership map. The zoom controls disable at these limits.
pub const MIN_ZOOM: f32 = 0.12;
pub const MAX_ZOOM: f32 = 1.4;
const FIT_PADDING: f32 = 0.08;

/// Map entries refer to the topology by index, so a built view does not
/// borrow it and can outlive the frame it was built for.
pub enum FlowItem {
    /// An index into `ResourceTopology::nodes`.
    Resource(usize),
    /// Ownerless resources of one kind; `members` index the filtered graph.
    Group {
        kind: String,
        members: Vec<usize>,
        section_count: Option<usize>,
        expanded: bool,
    },
}

/// A placed map node. Coordinates are absolute flow units.
pub struct FlowNode {
    pub item: FlowItem,
    pub shared: bool,
    pub usage: Option<std::sync::Arc<str>>,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub selected: bool,
    pub connected: bool,
    pub dimmed: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EdgeState {
    /// No resource is selected.
    Idle,
    /// On the selected resource's path.
    Active,
    Inactive,
}

/// An edge between two entries of `View::nodes`.
pub struct FlowEdge {
    pub source: usize,
    pub target: usize,
    pub state: EdgeState,
}

pub struct View {
    pub header_count: usize,
    pub nodes: Vec<FlowNode>,
    pub edges: Vec<FlowEdge>,
    /// Topology nodes after the table filter, before focusing on a selection.
    pub topology_nodes: usize,
    pub consumers: Vec<(usize, std::sync::Arc<str>)>,
    pub reference_stops: Vec<usize>,
    pub dividers: Vec<f32>,
    pub divider_width: f32,
    /// The graph shows only the selected resource's root subtree.
    pub focused: bool,
    /// The selected entry of `nodes`.
    pub selected: Option<usize>,
    /// Some node is selected or connected to the selection.
    pub on_path: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    pub x: f32,
    pub y: f32,
    pub zoom: f32,
}

impl Viewport {
    pub fn clamp_zoom(zoom: f32) -> f32 {
        zoom.clamp(MIN_ZOOM, MAX_ZOOM)
    }
}

fn loose_key(row: &ResourceSummary) -> (&str, &str, Option<&str>, &str) {
    (&row.cluster, &row.kind, row.namespace.as_deref(), &row.name)
}

/// `filterTopologyByTableRows`: matching resources plus every ancestor that
/// explains their ownership. Reference for `Source::filter` without the
/// historical ReplicaSet filter.
#[cfg(test)]
fn filter_by_rows(topology: &ResourceTopology, rows: &Visible) -> (Vec<usize>, Vec<usize>) {
    let keys: HashSet<_> = rows.iter().map(loose_key).collect();
    let known: HashSet<&str> = topology.nodes.iter().map(|node| node.id.as_str()).collect();
    let mut incoming: HashMap<&str, Vec<&str>> = HashMap::new();
    for edge in &topology.edges {
        incoming
            .entry(edge.target.as_str())
            .or_default()
            .push(edge.source.as_str());
    }
    let mut kept: HashSet<&str> = topology
        .nodes
        .iter()
        .filter(|node| keys.contains(&loose_key(&node.summary)))
        .map(|node| node.id.as_str())
        .collect();
    let mut pending: Vec<&str> = kept.iter().copied().collect();
    while let Some(id) = pending.pop() {
        for &parent in incoming.get(id).into_iter().flatten() {
            if known.contains(parent) && kept.insert(parent) {
                pending.push(parent);
            }
        }
    }
    (
        topology
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| kept.contains(node.id.as_str()))
            .map(|(index, _)| index)
            .collect(),
        topology
            .edges
            .iter()
            .enumerate()
            .filter(|(_, edge)| {
                kept.contains(edge.source.as_str()) && kept.contains(edge.target.as_str())
            })
            .map(|(index, _)| index)
            .collect(),
    )
}

/// `syncedTopologyNodeId`: the kept topology node of `resource`. An exact
/// identity match wins over a match that ignores apiVersion.
fn selected_node(
    topology: &ResourceTopology,
    prepared: &Prepared,
    resource: &ResourceSummary,
) -> Option<usize> {
    let hash = identity_hash(resource);
    let loose_matches = || {
        prepared.source.identified(hash).filter(move |&node| {
            prepared.kept[prepared.source.canonical[node]]
                && loose_key(&topology.nodes[node].summary) == loose_key(resource)
        })
    };

    loose_matches()
        .find(|&node| topology.nodes[node].summary.api_version == resource.api_version)
        .or_else(|| loose_matches().next())
}

fn visit_descendants(
    graph: &Graph,
    mut pending: Vec<usize>,
    nodes: &mut [bool],
    edges: &mut [bool],
) {
    while let Some(node) = pending.pop() {
        for &edge in &graph.outgoing[node] {
            let target = graph.endpoints[edge].1;
            if !std::mem::replace(&mut edges[edge], true) && !nodes[target] {
                nodes[target] = true;
                pending.push(target);
            }
        }
    }
}

/// `selectedTopologyPath`: ancestors and descendants of `selected`.
fn selected_path(graph: &Graph, selected: usize) -> (Vec<bool>, Vec<bool>) {
    let mut nodes = vec![false; graph.nodes.len()];
    let mut edges = vec![false; graph.edges.len()];
    nodes[selected] = true;
    let mut pending = vec![selected];
    while let Some(node) = pending.pop() {
        for &edge in &graph.incoming[node] {
            let source = graph.endpoints[edge].0;
            if !std::mem::replace(&mut edges[edge], true) && !nodes[source] {
                nodes[source] = true;
                pending.push(source);
            }
        }
    }
    visit_descendants(graph, vec![selected], &mut nodes, &mut edges);
    (nodes, edges)
}

/// `selectedTopologyRootSubtree`: everything under the selection's roots.
fn root_subtree(graph: &Graph, selected: usize, refs: &References) -> (Vec<bool>, Vec<bool>) {
    let mut seen = vec![false; graph.nodes.len()];
    let mut roots = Vec::new();
    let mut pending = vec![selected];
    while let Some(node) = pending.pop() {
        if std::mem::replace(&mut seen[node], true) {
            continue;
        }
        if graph.incoming[node].is_empty() {
            roots.push(node);
        }
        for &edge in &graph.incoming[node] {
            pending.push(graph.endpoints[edge].0);
        }
    }
    let mut nodes = vec![false; graph.nodes.len()];
    let mut edges = vec![false; graph.edges.len()];
    let users = refs.consumers.get(&selected);
    if graph.incoming[selected].is_empty()
        && graph.outgoing[selected].is_empty()
        && let Some(users) = users
    {
        roots.extend(users.iter().map(|(root, _)| *root));
    }
    for &root in &roots {
        nodes[root] = true;
        if users.is_none_or(|u| u.len() == 1)
            && let Some(targets) = refs.by_root.get(&root)
        {
            for &target in targets {
                nodes[target] = true;
            }
        }
    }
    visit_descendants(graph, roots, &mut nodes, &mut edges);
    (nodes, edges)
}

/// Selection-independent layout. Indices refer to the source topology;
/// changing selection never changes filtering, depths or tree placement.
pub struct Prepared {
    source: Arc<Index>,
    /// Per canonical topology node, whether the filter kept it. With `source`
    /// it decides everything below.
    kept: Vec<bool>,
    /// How many topology nodes the filter kept, repeated ids included.
    topology_nodes: usize,
    source_edges: Vec<usize>,
    /// Every graph node in layout order.
    sorted: Vec<usize>,
    positions: Vec<Option<(f32, f32)>>,
    graph: layout::GraphData,
    references: References,
    rows: sections::Rows,
}

/// Lays out the nodes that `rows` keep. `links` marks the kinds outside a narrowed
/// kind selection; see `Source::mark`. `hide_historical` is the table's "Hide
/// historical ReplicaSets" toggle.
pub fn prepare(
    topology: &ResourceTopology,
    rows: &Visible,
    source: &Source,
    links: Option<&[bool]>,
    hide_historical: bool,
) -> Prepared {
    let filter_span = crate::frame_profile::scope("topology", "filter");
    source.mark(rows, links, hide_historical);
    let kept_graph = source.kept_graph();
    drop(filter_span);

    lay_out(topology, source, kept_graph)
}

/// `prepare`, or `None` when the filter keeps the nodes it kept for `previous`, as
/// the layout would come out the same. `previous` was laid out from the same
/// `source` index.
pub fn prepare_changed(
    topology: &ResourceTopology,
    rows: &Visible,
    source: &Source,
    links: Option<&[bool]>,
    hide_historical: bool,
    previous: &Prepared,
) -> Option<Prepared> {
    let filter_span = crate::frame_profile::scope("topology", "filter");
    source.mark(rows, links, hide_historical);
    if source.marked(&previous.kept) {
        return None;
    }
    let kept_graph = source.kept_graph();
    drop(filter_span);

    Some(lay_out(topology, source, kept_graph))
}

fn lay_out(topology: &ResourceTopology, source: &Source, kept_graph: KeptGraph) -> Prepared {
    let KeptGraph {
        kept,
        ancestor_closed,
        nodes,
        edges,
    } = kept_graph;

    let graph_span = crate::frame_profile::scope("topology", "graph");
    let graph = Graph::ranked(
        nodes.iter().map(|&index| (index, &topology.nodes[index])),
        edges.iter().map(|&index| (index, &topology.edges[index])),
        source,
    );
    drop(graph_span);

    let layout_span = crate::frame_profile::scope("topology", "depth_and_order");
    let (depth, order) = source.depth_and_order(&graph, ancestor_closed);
    let sorted = source.sorted(&graph, &depth, &order, ancestor_closed);
    drop(layout_span);

    let positions_span = crate::frame_profile::scope("topology", "positions");
    let references = References::build(&graph);
    let mut rows = sections::Rows::default();
    let positions =
        layout::positions_with_references(&graph, &depth, &sorted, &references, &mut rows);
    drop(positions_span);

    Prepared {
        source: source.index().clone(),
        kept,
        topology_nodes: nodes.len(),
        source_edges: edges,
        sorted,
        positions,
        references,
        rows,
        graph: graph.into_data(),
    }
}

/// Whether an edge that the filter kept starts or ends at the node `id`.
fn has_edges(topology: &ResourceTopology, prepared: &Prepared, id: &str) -> bool {
    let graph = &prepared.graph;

    // The graph drops the edges that repeat an id. When it dropped none, its
    // adjacency answers without a scan.
    let kept_every_edge = prepared.source_edges.len() == graph.source_edges.len();
    if kept_every_edge {
        return graph.index.get(id).is_some_and(|&node| {
            !graph.parents[node].is_empty() || !graph.children[node].is_empty()
        });
    }

    prepared.source_edges.iter().any(|&index| {
        let edge = &topology.edges[index];
        edge.source == id || edge.target == id
    })
}

/// Builds selection and standalone expansion from the prepared layout.
pub fn view(
    topology: &ResourceTopology,
    prepared: &Prepared,
    selected: Option<&ResourceSummary>,
    expanded_kinds: &HashSet<String>,
    network: bool,
    full: bool,
) -> View {
    let nodes: Vec<_> = prepared
        .graph
        .source_nodes
        .iter()
        .map(|&index| &topology.nodes[index])
        .collect();
    let edges: Vec<_> = prepared
        .graph
        .source_edges
        .iter()
        .map(|&index| &topology.edges[index])
        .collect();
    let topology_nodes = prepared.topology_nodes;
    let selected = selected
        .and_then(|resource| selected_node(topology, prepared, resource))
        .map(|node| topology.nodes[node].id.as_str());
    let graph = Graph::prepared(nodes, edges, &prepared.graph);
    let positions = &prepared.positions;
    let expansion = selected.filter(|id| !has_edges(topology, prepared, id));

    let standalone = if network {
        layout::Standalone {
            groups: Vec::new(),
            is_standalone: vec![false; graph.nodes.len()],
            member_positions: std::collections::HashMap::new(),
        }
    } else {
        layout::standalone_groups(
            &graph,
            positions,
            &prepared.sorted,
            expanded_kinds,
            expansion,
            &prepared.references,
        )
    };

    let mut flow: Vec<FlowNode> = standalone
        .groups
        .iter()
        .map(|group| FlowNode {
            shared: false,
            usage: None,
            item: FlowItem::Group {
                kind: group.kind.clone(),
                members: group.members.clone(),
                section_count: None,
                expanded: group.expanded,
            },
            x: group.x,
            y: group.y,
            width: group.width,
            height: group.height,
            selected: false,
            connected: false,
            dimmed: false,
        })
        .collect();
    let mut graph_nodes: Vec<Option<usize>> = vec![None; flow.len()];
    let mut flow_index = vec![None; graph.nodes.len()];
    let mut anchors = Vec::new();
    for &node in &prepared.sorted {
        let member = standalone.member_positions.get(&node);
        if standalone.is_standalone[node] && member.is_none() {
            continue;
        }
        let (x, y) = member
            .copied()
            .or(positions[node])
            .unwrap_or((CANVAS_PADDING, CANVAS_PADDING));
        if !network
            && member.is_none()
            && prepared
                .rows
                .branches
                .binary_search_by(|v| v.total_cmp(&y))
                .is_ok()
        {
            anchors.push(node);
        }
        let compact = graph.children[node].is_empty()
            && graph.parents[node].is_empty()
            && prepared
                .references
                .consumers
                .get(&node)
                .is_some_and(|users| users.len() == 1);
        flow_index[node] = Some(flow.len());
        graph_nodes.push(Some(node));
        flow.push(FlowNode {
            shared: graph.children[node].is_empty()
                && graph.parents[node].is_empty()
                && prepared.references.labels.contains_key(&node),
            usage: prepared.references.labels.get(&node).cloned(),
            item: FlowItem::Resource(prepared.graph.source_nodes[node]),
            x,
            y,
            width: if compact {
                layout::SUPPORT_WIDTH
            } else if member.is_some() {
                STANDALONE_NODE_WIDTH
            } else {
                NODE_WIDTH
            },
            height: if compact {
                layout::SUPPORT_HEIGHT
            } else {
                NODE_HEIGHT
            },
            selected: false,
            connected: false,
            dimmed: false,
        });
    }
    let mut flow_edges: Vec<(usize, FlowEdge)> = graph
        .endpoints
        .iter()
        .enumerate()
        .filter_map(|(edge, &(source, target))| {
            Some((
                edge,
                FlowEdge {
                    source: flow_index[source]?,
                    target: flow_index[target]?,
                    state: EdgeState::Idle,
                },
            ))
        })
        .collect();

    let selected = selected.and_then(|id| graph.index.get(id).copied());
    let mut consumers = Vec::new();
    let mut focused = false;
    if let Some(selected) = selected {
        if let Some(users) = prepared.references.consumers.get(&selected) {
            for (root, usage) in users {
                let label: std::sync::Arc<str> = usage.as_str().into();
                consumers.push((prepared.graph.source_nodes[*root], label.clone()));
                if let Some(i) = flow_index[*root] {
                    flow[i].usage = Some(label);
                }
            }
        }
        // Full map and rootless cycles retain the original graph and indices.
        if !full {
            let (subtree, subtree_edges) = root_subtree(&graph, selected, &prepared.references);
            if subtree.contains(&true) {
                let mut remap = vec![None; flow.len()];
                let mut next = 0;
                for (index, node) in flow.iter().enumerate() {
                    let keep = match &node.item {
                        FlowItem::Group { members, .. } => {
                            members.iter().any(|&member| subtree[member])
                        }
                        FlowItem::Resource(_) => graph_nodes[index].is_some_and(|id| subtree[id]),
                    };
                    if keep {
                        remap[index] = Some(next);
                        next += 1;
                    }
                }
                let mut indices = remap.iter();
                flow.retain(|_| indices.next().is_some_and(Option::is_some));
                let mut indices = remap.iter();
                graph_nodes.retain(|_| indices.next().is_some_and(Option::is_some));
                flow_edges.retain_mut(|(at, edge)| {
                    let (Some(source), Some(target)) = (remap[edge.source], remap[edge.target])
                    else {
                        return false;
                    };
                    edge.source = source;
                    edge.target = target;
                    subtree_edges[*at]
                });
            }
            prepared.references.compact(&mut flow);
            focused = flow.len() < topology_nodes;
        }

        let (mut path, path_edges) = selected_path(&graph, selected);
        prepared.references.extend_path(selected, &mut path);
        for (node, graph_node) in flow.iter_mut().zip(&graph_nodes) {
            match (&node.item, graph_node) {
                (FlowItem::Group { members, .. }, _) => {
                    node.dimmed = !members.iter().any(|&member| path[member]);
                }
                (FlowItem::Resource(_), Some(graph_node)) => {
                    node.selected = *graph_node == selected;
                    node.connected = path[*graph_node] && !node.selected;
                    node.dimmed = !path[*graph_node];
                }
                (FlowItem::Resource(_), None) => {}
            }
        }
        for (at, edge) in &mut flow_edges {
            edge.state = if path_edges[*at] {
                EdgeState::Active
            } else {
                EdgeState::Inactive
            };
        }
    }
    // The path of a selected support item contains exactly its workload roots
    // and itself. Preserve true ownership edges for resources that have owners.
    let mut reference_stops = Vec::new();
    if let Some(id) = selected
        && graph.parents[id].is_empty()
        && graph.children[id].is_empty()
        && prepared.references.consumers.contains_key(&id)
    {
        reference_stops.extend(
            flow.iter()
                .enumerate()
                .filter_map(|(i, n)| (n.connected || n.selected).then_some(i)),
        );
        reference_stops.sort_unstable_by(|&a, &b| flow[a].y.total_cmp(&flow[b].y));
    }
    let mut dividers = Vec::new();
    let mut divider_width = 0f32;
    if anchors.len() > 1 {
        anchors.sort_unstable();
        for (node, index) in flow.iter().zip(graph_nodes) {
            if let Some(index) = index
                && !standalone.is_standalone[index]
            {
                divider_width = divider_width.max(node.x + node.width - CANVAS_PADDING + 20.);
                if anchors.binary_search(&index).is_ok() {
                    dividers.push(node.y - 23.)
                }
            }
        }
        dividers.sort_unstable_by(f32::total_cmp);
        dividers.dedup();
        if !dividers.is_empty() {
            dividers.remove(0);
        }
    }
    let mut view = View {
        header_count: 0,
        consumers,
        reference_stops,
        dividers,
        divider_width,
        nodes: flow,
        edges: flow_edges.into_iter().map(|(_, edge)| edge).collect(),
        topology_nodes,
        focused,
        selected: None,
        on_path: false,
    };
    if !network {
        view.sections(&prepared.rows, expanded_kinds, selected.is_some() && !full);
    }
    if selected.is_some() {
        view.selected = view.nodes.iter().position(|node| node.selected);
        view.on_path = view.selected.is_some() || view.nodes.iter().any(|node| node.connected);
    }
    view
}

/// Match the web's initial fit. Keep a selected resource centered vertically
/// when its path is taller than the panel.
pub fn fit(nodes: &[FlowNode], width: f32, height: f32) -> Option<Viewport> {
    fit_nodes(nodes, width, height, false)
}

/// The explicit Fit control includes all displayed nodes, even on a selected path.
pub(crate) fn fit_all(nodes: &[FlowNode], width: f32, height: f32) -> Option<Viewport> {
    fit_nodes(nodes, width, height, true)
}

fn fit_nodes(nodes: &[FlowNode], width: f32, height: f32, all: bool) -> Option<Viewport> {
    if width <= 0. || height <= 0. {
        return None;
    }
    let selected = nodes.iter().find(|node| node.selected);
    let has_path = !all && (selected.is_some() || nodes.iter().any(|node| node.connected));
    let mut fit_references = false;
    let mut bounds: Option<(f32, f32, f32, f32)> = None;
    for node in nodes {
        if has_path && !node.selected && !node.connected {
            continue;
        }
        fit_references |= node.usage.is_some();
        bounds = Some(match bounds {
            None => (node.x, node.y, node.x + node.width, node.y + node.height),
            Some((left, top, right, bottom)) => (
                left.min(node.x),
                top.min(node.y),
                right.max(node.x + node.width),
                bottom.max(node.y + node.height),
            ),
        });
    }
    let (left, top, right, bottom) = bounds?;
    let width_zoom = width * (1. - FIT_PADDING * 2.) / (right - left).max(1.);
    let height_zoom = height * (1. - FIT_PADDING * 2.) / (bottom - top).max(1.);
    let zoom = Viewport::clamp_zoom(
        if !all && ((selected.is_some() && !fit_references) || height_zoom < MIN_ZOOM) {
            width_zoom
        } else {
            width_zoom.min(height_zoom)
        },
    )
    .min(1.);
    let center_y = selected
        .filter(|_| !all && zoom > height_zoom)
        .map_or((top + bottom) / 2., |node| node.y + node.height / 2.);
    Some(Viewport {
        x: width / 2. - (left + right) / 2. * zoom,
        y: height / 2. - center_y * zoom,
        zoom,
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Segment {
    Move(f32, f32),
    Line(f32, f32),
    /// A quadratic curve through the control point to the end point.
    Quad {
        control: (f32, f32),
        to: (f32, f32),
    },
}

const EDGE_RADIUS: f32 = 10.;
const EDGE_OFFSET: f32 = 22.;
const EDGE_STEP: f32 = 0.42;

/// `getSmoothStepPath` from a right-side source handle to a left-side target
/// handle, with `EDGE_PATH_OPTIONS`.
pub fn edge_path(source: (f32, f32), target: (f32, f32)) -> Vec<Segment> {
    let source_gapped = (source.0 + EDGE_OFFSET, source.1);
    let target_gapped = (target.0 - EDGE_OFFSET, target.1);
    let middle = if source_gapped.0 < target_gapped.0 {
        let x = source_gapped.0 + (target_gapped.0 - source_gapped.0) * EDGE_STEP;
        [(x, source_gapped.1), (x, target_gapped.1)]
    } else {
        let y = (source_gapped.1 + target_gapped.1) / 2.;
        [(source_gapped.0, y), (target_gapped.0, y)]
    };
    let points = [
        source,
        source_gapped,
        middle[0],
        middle[1],
        target_gapped,
        target,
    ];
    let distance =
        |a: (f32, f32), b: (f32, f32)| ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt();
    // The start, the end, and at most two segments per bend.
    let bend_count = points.len() - 2;
    let mut path = Vec::with_capacity(2 + 2 * bend_count);
    path.push(Segment::Move(source.0, source.1));
    for window in points.windows(3) {
        let [a, b, c] = [window[0], window[1], window[2]];
        let bend = (distance(a, b) / 2.)
            .min(distance(b, c) / 2.)
            .min(EDGE_RADIUS);
        let (x, y) = b;
        if (a.0 == x && x == c.0) || (a.1 == y && y == c.1) {
            path.push(Segment::Line(x, y));
        } else if a.1 == y {
            let x_dir = if a.0 < c.0 { -1. } else { 1. };
            let y_dir = if a.1 < c.1 { 1. } else { -1. };
            path.push(Segment::Line(x + bend * x_dir, y));
            path.push(Segment::Quad {
                control: (x, y),
                to: (x, y + bend * y_dir),
            });
        } else {
            let x_dir = if a.0 < c.0 { 1. } else { -1. };
            let y_dir = if a.1 < c.1 { -1. } else { 1. };
            path.push(Segment::Line(x, y + bend * y_dir));
            path.push(Segment::Quad {
                control: (x, y),
                to: (x + bend * x_dir, y),
            });
        }
    }
    path.push(Segment::Line(target.0, target.1));
    path
}
