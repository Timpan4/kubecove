use super::*;
use crate::model::KindFilter;
use kubecove_lib::models::{TopologyEdge, TopologyNode};
use serde_json::json;
use std::collections::HashSet;

fn node(name: &str, kind: &str) -> TopologyNode {
    serde_json::from_value(json!({
        "id":name,"name":name,"kind":kind,"health":"healthy","selectable":true,
        "summary":{"name":name,"kind":kind,"cluster":"test","namespace":"ns","age":"1d"}
    }))
    .unwrap()
}

fn edge(id: &str, source: &str, target: &str) -> TopologyEdge {
    serde_json::from_value(json!({"id":id,"source":source,"target":target,"relation":"owns"}))
        .unwrap()
}

fn check_layout(topology: &ResourceTopology, source: &Source, rows: &Visible) {
    let (nodes, edges) = source.filter(rows, None, false);
    let graph = layout::Graph::ranked(
        nodes.iter().map(|&i| (i, &topology.nodes[i])),
        edges.iter().map(|&i| (i, &topology.edges[i])),
        source,
    );
    let expected_depth = layout::depths(&graph);
    let expected_order = layout::order_keys(
        &graph,
        &expected_depth,
        &graph.source_nodes,
        &source.locals,
        &mut layout::Scratch::default(),
    );
    let (depth, order) = source.depth_and_order(&graph, true);
    assert_eq!(depth, expected_depth);
    assert_eq!(
        source.sorted(&graph, &depth, &order, true),
        layout::sorted(&graph, &expected_depth, &expected_order)
    );
    for a in 0..graph.nodes.len() {
        for b in 0..graph.nodes.len() {
            assert_eq!(
                layout::compare(&graph, &depth, &order, a, b),
                layout::compare(&graph, &expected_depth, &expected_order, a, b),
            );
        }
    }
    assert_eq!(
        layout::positions(&graph, &depth, &order),
        layout::positions(&graph, &expected_depth, &expected_order)
    );
}

// Removing descendants and roots must preserve relative layout order, including
// multiple parents, Unicode and duplicate node IDs. Cycles and duplicate edge
// IDs can change parent resolution after filtering and must use the full algorithm.
#[test]
fn filtered_layout_matches_recomputation_for_every_subset() {
    let mut topology = ResourceTopology {
        nodes: vec![
            node("z-root", "Deployment"),
            node("a-root", "Service"),
            node("Étage", "ReplicaSet"),
            node("pod-2", "Pod"),
            node("pod-02", "Pod"),
            node("other", "Service"),
        ],
        edges: vec![
            edge("za", "z-root", "Étage"),
            edge("aa", "a-root", "Étage"),
            edge("p2", "Étage", "pod-2"),
            edge("p02", "other", "pod-02"),
            edge("unknown", "absent", "pod-2"),
        ],
        warnings: vec![],
        workloads: Vec::new(),
    };
    let mut duplicate = node("z-last", "Deployment");
    duplicate.id = "z-root".into();
    topology.nodes.push(duplicate);
    for variant in 0..3 {
        let mut topology = topology.clone();
        match variant {
            1 => topology.edges.push(edge("za", "a-root", "pod-02")),
            2 => topology.edges.push(edge("cycle", "pod-2", "z-root")),
            _ => {}
        }
        let mut rows: Visible = topology.nodes.iter().map(|n| n.summary.clone()).collect();
        let source = Source::new(&topology, &rows);
        let data = rows.source().clone();
        let kinds: Vec<_> = topology
            .nodes
            .iter()
            .map(|n| n.summary.kind.clone())
            .collect();
        for subset in 0..1usize << topology.nodes.len() {
            let wanted: HashSet<_> = topology
                .nodes
                .iter()
                .enumerate()
                .filter(|(i, _)| subset & (1 << i) != 0)
                .map(|(_, n)| n.summary.name.as_str())
                .collect();
            rows.refilter_with(
                data.clone(),
                KindFilter {
                    kinds: &kinds,
                    selected: |_: &str, _: Option<&str>| true,
                },
                "",
                |_, row, _| wanted.contains(row.name.as_str()),
                |_| false,
                &crate::preferences::KindLanes::default(),
            );
            check_layout(&topology, &source, &rows);
        }
    }
}

// Owner chains have no length limit in a cluster. One that is far longer than the stack
// allows recursion per link must still lay out, in memory that grows with its length.
#[test]
fn a_long_owner_chain_lays_out() {
    const LINKS: usize = 50_000;
    let name = |i: usize| format!("link-{i}");
    let topology = ResourceTopology {
        nodes: (0..=LINKS).map(|i| node(&name(i), "Pod")).collect(),
        edges: (0..LINKS)
            .map(|i| edge(&i.to_string(), &name(i), &name(i + 1)))
            .collect(),
        warnings: vec![],
        workloads: Vec::new(),
    };
    let rows: Visible = topology.nodes.iter().map(|n| n.summary.clone()).collect();
    let source = Source::new(&topology, &rows);
    let graph = layout::Graph::ranked(
        topology.nodes.iter().enumerate(),
        topology.edges.iter().enumerate(),
        &source,
    );
    let (depth, order) = source.depth_and_order(&graph, false);
    let links: Vec<usize> = (0..=LINKS).collect();
    assert_eq!(
        depth,
        links.iter().map(|&i| i as i32).collect::<Vec<_>>(),
        "each link is one column right of its owner"
    );
    assert_eq!(order, links, "each link sorts after its owner");
    let positions = layout::positions(&graph, &depth, &order);
    let first = positions[0].expect("the chain's root is placed");
    for pair in positions.windows(2) {
        let (owner, owned) = (pair[0].unwrap(), pair[1].unwrap());
        assert!(owner.0 < owned.0, "columns run left to right");
        assert_eq!(owned.1, first.1, "a chain stays on one row");
    }
}

// Root prefixes use a minimum width of four in order.rs. Crossing that width
// reverses string order for 9999 and 10000; removing roots then reverses it again.
#[test]
fn root_prefix_width_change_preserves_filtered_positions() {
    let topology = ResourceTopology {
        nodes: (0..=10_000)
            .map(|i| node(&format!("root-{i}"), "Pod"))
            .collect(),
        edges: vec![],
        warnings: vec![],
        workloads: Vec::new(),
    };
    let mut rows: Visible = topology.nodes.iter().map(|n| n.summary.clone()).collect();
    let source = Source::new(&topology, &rows);
    let data = rows.source().clone();
    rows.refilter_with(
        data,
        KindFilter {
            kinds: &["Pod".into()],
            selected: |_: &str, _: Option<&str>| true,
        },
        "",
        |_, row, _| matches!(row.name.as_str(), "root-9999" | "root-10000"),
        |_| false,
        &crate::preferences::KindLanes::default(),
    );
    check_layout(&topology, &source, &rows);
}

// `NAME_COLLATOR` in topology-layout.ts uses numeric collation, which ignores
// leading zeros, so `pod2` and `pod02` share a rank. Failure mode: the case and
// byte tie-breaks rank `pod2` first and the map orders them unlike the web.
#[test]
fn leading_zero_names_share_a_rank() {
    let ranks = layout::node_ranks(&[
        node("pod02", "Pod"),
        node("pod2", "Pod"),
        node("pod3", "Pod"),
    ]);
    assert_eq!(ranks, [0, 0, 1]);
}

// Section headers are controls. A collapsed group represents its members.
fn represented_resources(view: &crate::topology::View) -> Vec<usize> {
    use crate::topology::FlowItem;
    let mut ids = Vec::new();
    for node in &view.nodes {
        match &node.item {
            FlowItem::Resource(id) => ids.push(*id),
            FlowItem::Group {
                expanded: false,
                members,
                ..
            } => ids.extend_from_slice(members),
            FlowItem::Group { .. } => {}
        }
    }
    ids.sort_unstable();
    ids
}

// Full map used to drop the anchor as well as disabling subtree filtering.
#[test]
fn full_map_keeps_the_selected_end_of_a_tall_graph_in_view() {
    let mut topology = ResourceTopology {
        nodes: vec![node("owner", "Deployment"), node("other", "Service")],
        edges: Vec::new(),
        warnings: vec![],
        workloads: Vec::new(),
    };
    for index in 0..50 {
        let name = format!("pod-{index:02}");
        topology.nodes.push(node(&name, "Pod"));
        topology
            .edges
            .push(edge(&format!("edge-{index}"), "owner", &name));
    }
    let rows: Visible = topology.nodes.iter().map(|n| n.summary.clone()).collect();
    let source = Source::new(&topology, &rows);
    let prepared = crate::topology::prepare(&topology, &rows, &source, None, false);
    let view = crate::topology::view(
        &topology,
        &prepared,
        Some(&topology.nodes[2].summary),
        &HashSet::new(),
        false,
        true,
    );
    assert!(!view.focused);
    assert_eq!(
        represented_resources(&view),
        (0..topology.nodes.len()).collect::<Vec<_>>()
    );
    let selected = view.nodes.iter().find(|node| node.selected).unwrap();
    let fit = crate::topology::fit(&view.nodes, 640., 160.).unwrap();
    let center = fit.y + (selected.y + selected.height / 2.) * fit.zoom;
    assert!((center - 80.).abs() < 1.);
}

// A selection inside a rootless cycle has no root subtree. Filtering by that
// empty subtree removed every node, so selecting the resource emptied the map.
#[test]
fn selecting_inside_a_rootless_cycle_keeps_the_graph() {
    let topology = ResourceTopology {
        nodes: vec![node("a", "Pod"), node("b", "Pod"), node("loop", "Pod")],
        edges: vec![
            edge("ab", "a", "b"),
            edge("ba", "b", "a"),
            edge("self", "loop", "loop"),
        ],
        warnings: vec![],
        workloads: Vec::new(),
    };
    let rows: Visible = topology.nodes.iter().map(|n| n.summary.clone()).collect();
    let source = Source::new(&topology, &rows);
    let prepared = crate::topology::prepare(&topology, &rows, &source, None, false);
    let select = |selected: Option<usize>| {
        crate::topology::view(
            &topology,
            &prepared,
            selected.map(|index| &topology.nodes[index].summary),
            &HashSet::new(),
            false,
            false,
        )
    };
    let whole = select(None);
    assert_eq!(represented_resources(&whole), [0, 1, 2]);
    for selected in [0, 2] {
        let view = select(Some(selected));
        assert_eq!(
            represented_resources(&view),
            represented_resources(&whole),
            "selection {selected} kept every node"
        );
        assert_eq!(
            view.edges.len(),
            whole.edges.len(),
            "selection {selected} kept every edge"
        );
        assert_eq!(
            view.nodes.iter().filter(|node| node.selected).count(),
            1,
            "selection {selected} is still highlighted"
        );
    }
}

// A refresh keeps the index, ids and views while `same_structure` holds. It breaks
// the map by calling two topologies the same although a field that places, groups,
// ranks, filters or selects a node differs, and it saves nothing if a health or
// status change counts as a new structure.
#[test]
fn only_layout_inputs_change_the_structure() {
    use crate::topology::same_structure;
    use kubecove_lib::models::{ResourceHealth, TopologyReference, TopologyUsage};
    let mut topology = ResourceTopology {
        nodes: vec![node("owner", "ReplicaSet"), node("pod", "Pod")],
        edges: vec![edge("owns", "owner", "pod")],
        warnings: vec![],
        workloads: Vec::new(),
    };
    topology.nodes[1].references.push(TopologyReference {
        target: "owner".into(),
        usage: TopologyUsage::Files,
    });
    let changed = |change: fn(&mut ResourceTopology)| {
        let mut next = topology.clone();
        change(&mut next);
        !same_structure(&topology, &next)
    };
    let structural: [fn(&mut ResourceTopology); 20] = [
        |t| t.nodes[1].id = "x".into(),
        |t| t.nodes[1].kind = "Job".into(),
        |t| t.nodes[1].name = "x".into(),
        |t| t.nodes[1].namespace = Some("x".into()),
        |t| t.nodes[1].deployment_revision = Some(1),
        |t| t.nodes[1].summary.cluster = "x".into(),
        |t| t.nodes[1].summary.kind = "Job".into(),
        |t| t.nodes[1].summary.namespace = None,
        |t| t.nodes[1].summary.name = "x".into(),
        |t| t.nodes[1].summary.api_version = Some("v2".into()),
        |t| t.nodes[1].summary.dynamic = Some(true),
        |t| t.nodes[1].summary.created_at = Some("2026-01-01T00:00:00Z".into()),
        |t| t.nodes[1].references[0].target = "pod".into(),
        |t| t.nodes[1].references[0].usage = TopologyUsage::Storage,
        |t| t.nodes[1].references.clear(),
        |t| t.edges[0].id = "x".into(),
        |t| t.edges[0].source = "pod".into(),
        |t| t.edges[0].target = "owner".into(),
        |t| t.nodes.swap(0, 1),
        |t| t.edges.clear(),
    ];
    for (at, change) in structural.into_iter().enumerate() {
        assert!(changed(change), "structural change {at}");
    }
    assert!(!changed(|t| {
        t.nodes[1].status = Some("Terminating".into());
        t.nodes[1].health = ResourceHealth::Degraded;
        t.nodes[1].summary.age = "2d".into();
        t.warnings.push("x".into());
    }));
}

// Two shortcuts can lay out the wrong nodes: the stable order applied to a graph that
// lost an owner, and the previous layout kept although other nodes are now visible.
#[test]
fn shortcuts_apply_only_to_graphs_they_fit() {
    let topology = ResourceTopology {
        nodes: vec![
            node("deployment", "Deployment"),
            node("set", "ReplicaSet"),
            node("pod", "Pod"),
        ],
        edges: vec![edge("ds", "deployment", "set"), edge("sp", "set", "pod")],
        warnings: vec![],
        workloads: Vec::new(),
    };
    let mut rows: Visible = topology.nodes.iter().map(|n| n.summary.clone()).collect();
    let source = Source::new(&topology, &rows);
    let data = rows.source().clone();
    let all = crate::topology::prepare(&topology, &rows, &source, None, false);
    let again = |rows: &Visible, links: Option<&[bool]>| {
        crate::topology::prepare_changed(&topology, rows, &source, links, false, &all)
    };
    assert!(again(&rows, None).is_none(), "nothing changed");

    rows.refilter(data, &["Pod".into()], "");
    // The owners of the only visible kind stay, so the graph does too.
    assert!(again(&rows, None).is_none());
    // As links, only nodes one edge away stay: the set loses its owner.
    let links: Vec<bool> = source
        .variant_nodes()
        .iter()
        .map(|&node| topology.nodes[node].kind != "Pod")
        .collect();
    assert!(again(&rows, Some(&links)).is_some());
    let kept_graph = source.kept_graph();
    assert_eq!(kept_graph.kept, [false, true, true]);
    assert!(!kept_graph.ancestor_closed);
}
