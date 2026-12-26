//! Section headers are display controls. Hiding a section never changes the
//! Kubernetes graph, selection index, or the resource table.
use super::{CANVAS_PADDING, FlowItem, FlowNode, View};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(super) struct Rows {
    pub branches: Vec<f32>,
    pub sections: Vec<Section>,
}

#[derive(Clone)]
pub(super) struct Section {
    pub label: String,
    pub top: f32,
    pub count: usize,
}

pub(super) fn by_kind<'a>(
    nodes: impl Iterator<Item = usize>,
    kind: impl Fn(usize) -> &'a str,
) -> Vec<(&'a str, Vec<usize>)> {
    let mut groups: Vec<(&str, Vec<usize>)> = Vec::new();
    let mut slots = HashMap::new();
    for index in nodes {
        let name = kind(index);
        let slot = *slots.entry(name).or_insert_with(|| {
            groups.push((name, Vec::new()));
            groups.len() - 1
        });
        groups[slot].1.push(index);
    }
    groups
}

const HEADER: f32 = 56.;
const PREFIX: &str = "section:";

impl View {
    pub(super) fn sections(&mut self, rows: &Rows, toggles: &HashSet<String>, focus: bool) {
        let sections = if focus {
            let mut shared = self.nodes.iter().filter(|n| n.shared);
            let Some(first) = shared.next() else { return };
            let mut section = Section {
                label: "Shared with other workloads".into(),
                top: first.y,
                count: 1,
            };
            for n in shared {
                section.top = section.top.min(n.y);
                section.count += 1;
            }
            vec![section]
        } else {
            let mut entries = rows.sections.clone();
            let mut unlinked = Section {
                label: "Unlinked resources".into(),
                top: f32::MAX,
                count: 0,
            };
            for n in &self.nodes {
                if let FlowItem::Group { members, .. } = &n.item {
                    unlinked.top = unlinked.top.min(n.y);
                    unlinked.count += members.len();
                }
            }
            if unlinked.count > 0 {
                entries.push(unlinked);
            }
            entries
        };
        if sections.is_empty() || (!focus && sections.len() == 1 && sections[0].count == 1) {
            return;
        }
        let mut width = crate::design::tokens::NODE_WIDTH;
        let mut selected = None;
        for node in &self.nodes {
            width = width.max(node.x + node.width - CANVAS_PADDING);
            if node.selected {
                selected = Some(node.y)
            }
        }
        let mut shift = 0.;
        let mut offsets = Vec::with_capacity(sections.len());
        let mut headers = Vec::with_capacity(sections.len());
        for (i, s) in sections.iter().enumerate() {
            let next = sections.get(i + 1).map_or(f32::MAX, |r| r.top);
            let kind = format!("{PREFIX}{}", s.label);
            let expanded =
                !toggles.contains(&kind) || selected.is_some_and(|y| y >= s.top && y < next);
            headers.push(FlowNode {
                item: FlowItem::Group {
                    kind,
                    expanded,
                    members: Vec::new(),
                    section_count: Some(s.count),
                },
                x: CANVAS_PADDING,
                y: s.top + shift,
                width,
                height: 40.,
                selected: false,
                connected: false,
                dimmed: false,
                usage: None,
                shared: false,
            });
            shift += HEADER;
            offsets.push(expanded.then_some(shift));
            if !expanded {
                shift -= next - s.top;
            }
        }
        let offset = |y: f32| {
            sections
                .partition_point(|s| s.top <= y)
                .checked_sub(1)
                .map_or(Some(0.), |i| offsets[i])
        };
        let mut remap = Vec::new();
        let hidden = offsets.iter().any(Option::is_none);
        let mut next = 0;
        self.nodes.retain_mut(|node| {
            let shift = offset(node.y);
            if hidden {
                remap.push(shift.map(|_| next));
            }
            if let Some(shift) = shift {
                node.y += shift;
                next += 1;
                true
            } else {
                false
            }
        });
        if hidden {
            self.edges.retain_mut(|edge| {
                let (Some(a), Some(b)) = (remap[edge.source], remap[edge.target]) else {
                    return false;
                };
                edge.source = a;
                edge.target = b;
                true
            });
            self.reference_stops.retain_mut(|i| {
                if let Some(to) = remap[*i] {
                    *i = to;
                    true
                } else {
                    false
                }
            });
        }
        self.dividers.retain_mut(|y| {
            let top = *y + 23.;
            if sections.binary_search_by(|s| s.top.total_cmp(&top)).is_ok() {
                return false;
            }
            if let Some(shift) = offset(top) {
                *y += shift;
                true
            } else {
                false
            }
        });
        // Tab through section controls before resources, leaving the final
        // resource adjacent to the zoom controls in keyboard order.
        let count = headers.len();
        self.nodes.append(&mut headers);
        self.nodes.rotate_right(count);
        for edge in &mut self.edges {
            edge.source += count;
            edge.target += count;
        }
        for stop in &mut self.reference_stops {
            *stop += count;
        }
        self.header_count = count;
    }
}
