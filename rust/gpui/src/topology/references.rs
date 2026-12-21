//! Support placement and lookup are independent of Kubernetes ownership edges.
use super::{FlowNode, layout::Graph};
use kubecove_lib::models::TopologyUsage;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[derive(Default)]
pub(super) struct References {
    pub(super) by_root: HashMap<usize, Vec<usize>>,
    pub(super) consumers: HashMap<usize, Vec<(usize, String)>>,
    pub(super) shared: Vec<usize>,
    pub(super) labels: HashMap<usize, Arc<str>>,
}

fn label(usage: TopologyUsage) -> &'static str {
    match usage {
        TopologyUsage::Environment => "Environment variables",
        TopologyUsage::Files => "Mounted files",
        TopologyUsage::Service => "Service selector",
        TopologyUsage::Storage => "Storage",
        TopologyUsage::ImagePull => "Image pull",
    }
}

impl References {
    pub(super) fn build(graph: &Graph) -> Self {
        let mut refs = Self::default();
        let mut seen = HashSet::new();
        let mut slots = HashMap::new();
        let mut order = Vec::new();
        for (index, node) in graph.nodes.iter().enumerate() {
            if node.references.is_empty() {
                continue;
            }
            let mut root = index;
            for _ in 0..graph.nodes.len() {
                let Some(&next) = graph.parents[root].first() else {
                    break;
                };
                root = next;
            }
            if !graph.parents[root].is_empty() {
                continue;
            }
            for reference in &node.references {
                let Some(&target) = graph.index.get(&reference.target) else {
                    continue;
                };
                if root == target || !seen.insert((root, target, label(reference.usage))) {
                    continue;
                }
                let users = refs.consumers.entry(target).or_insert_with(|| {
                    order.push(target);
                    Vec::new()
                });
                let at = *slots.entry((root, target)).or_insert_with(|| {
                    users.push((root, String::new()));
                    users.len() - 1
                });
                let text = &mut users[at].1;
                if !text.is_empty() {
                    text.push_str(", ")
                }
                text.push_str(label(reference.usage));
            }
        }
        for target in order {
            let users = &refs.consumers[&target];
            if users.len() > 1 {
                refs.labels
                    .insert(target, format!("Used by {}", users.len()).into());
            }
            if !graph.parents[target].is_empty() || !graph.children[target].is_empty() {
                continue;
            }
            if users.len() > 1 {
                refs.shared.push(target)
            }
            for &(root, _) in users {
                refs.by_root.entry(root).or_default().push(target);
            }
        }
        refs
    }

    pub(super) fn placed(&self, node: usize) -> bool {
        self.by_root.contains_key(&node) || self.consumers.contains_key(&node)
    }

    pub(super) fn extend_path(&self, selected: usize, path: &mut [bool]) {
        for (root, targets) in &self.by_root {
            if path[*root] {
                for &target in targets {
                    path[target] = true;
                }
            }
        }
        if let Some(users) = self.consumers.get(&selected) {
            for &(root, _) in users {
                path[root] = true
            }
        }
    }

    pub(super) fn compact(&self, flow: &mut [FlowNode]) {
        if self.by_root.is_empty() {
            return;
        }
        let mut rows: Vec<_> = flow.iter_mut().collect();
        rows.sort_unstable_by(|a, b| a.y.total_cmp(&b.y));
        let (mut previous, mut y) = (0., 0.);
        for node in rows {
            y += (node.y - previous).min(152.);
            previous = node.y;
            node.y = y;
        }
    }
}
