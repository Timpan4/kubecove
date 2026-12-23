//! Project prepared resource indices onto the visible page's group headers and rows.

#[cfg(test)]
use super::owner_ref;
use super::{PAGE_SIZE, Visible, identity_hash, ownership_group, type_label};
use crate::preferences::ResourceGrouping;
use crate::table_sort::{self, Sort};
use kubecove_lib::models::ResourceSummary;
use std::collections::{HashMap, HashSet};

#[derive(PartialEq, Eq)]
pub enum Entry {
    Group {
        key: String,
        label: String,
        count: usize,
        collapsed: bool,
    },
    Type {
        key: String,
        label: String,
        kind: String,
        count: usize,
        collapsed: bool,
    },
    Row(usize),
}

/// What the table shows besides its rows: the sort, the collapsed group keys
/// and the open detail's resource, whose groups stay expanded.
pub struct TableView<'a> {
    pub page: usize,
    pub sort: Sort,
    pub collapsed: &'a HashSet<String>,
    pub selected: Option<&'a ResourceSummary>,
}

/// The collapse key of an ownership group, as `resourceGroupCollapseKey` in `src/features/resources/helpers.ts`.
fn group_key(group: &str) -> String {
    format!("group:{group}")
}

/// The collapse key of a kind group, as `resourceTypeGroupCollapseKey` in `helpers.ts`.
/// Without GitOps grouping one kind group row spans every Helm release and
/// ownership group, so its key uses one empty group for all rows.
fn type_key(group: &str, type_label: &str, grouped_by_gitops: bool) -> String {
    let group = if grouped_by_gitops { group } else { "" };
    format!("group:{group}::type:{type_label}")
}

pub(crate) struct SelectionIdentity {
    cluster: String,
    kind: String,
    namespace: Option<String>,
    name: String,
    api_version: Option<String>,
}

impl From<&ResourceSummary> for SelectionIdentity {
    fn from(row: &ResourceSummary) -> Self {
        Self {
            cluster: row.cluster.clone(),
            kind: row.kind.clone(),
            namespace: row.namespace.clone(),
            name: row.name.clone(),
            api_version: row.api_version.clone(),
        }
    }
}

impl SelectionIdentity {
    pub(crate) fn matches(&self, row: &ResourceSummary) -> bool {
        self.cluster == row.cluster
            && self.kind == row.kind
            && self.namespace == row.namespace
            && self.name == row.name
            && self.api_version == row.api_version
    }
}

fn same_resource(left: &ResourceSummary, right: &ResourceSummary) -> bool {
    left.kind == right.kind
        && left.namespace == right.namespace
        && left.name == right.name
        && left.cluster == right.cluster
}

pub struct TablePage<Row = ResourceSummary> {
    pub entries: Vec<Entry>,
    pub selected_row: Option<usize>,
    pub rows: Vec<Row>,
    pub total: usize,
    pub page_count: usize,
}

/// Rows already in the table's sort order, grouped by ownership, then kind
/// lane, as `buildResourceTableDisplay` and `buildResourceTableEntries` do.
/// The tests compare the prepared order with this direct form of the web's.
#[cfg(test)]
pub(super) fn grouped_page(
    mut sorted: Vec<&ResourceSummary>,
    view: &TableView<'_>,
    preferred: impl Fn(&ResourceSummary) -> bool,
    lanes: &crate::preferences::KindLanes,
    multi_context: bool,
) -> TablePage {
    let grouped_by_gitops = sorted.iter().any(|row| owner_ref(row).is_some());
    if grouped_by_gitops {
        sorted.sort_by_key(|row| !preferred(row));
    }
    let mut groups: Vec<(String, u8, Vec<&ResourceSummary>)> = Vec::new();
    for row in sorted {
        let (label, rank) = if grouped_by_gitops {
            ownership_group(row, multi_context)
        } else {
            (String::new(), 0)
        };
        match groups.iter_mut().find(|group| group.0 == label) {
            Some(group) => group.2.push(row),
            None => groups.push((label, if preferred(row) { 0 } else { rank + 1 }, vec![row])),
        }
    }
    groups.sort_by_key(|group| group.1);
    let mut display = Vec::new();
    for (_, _, members) in groups {
        let mut kinds: Vec<(&str, Vec<&ResourceSummary>)> = Vec::new();
        for row in members {
            match kinds.iter_mut().find(|kind| kind.0 == row.kind) {
                Some(kind) => kind.1.push(row),
                None => kinds.push((&row.kind, vec![row])),
            }
        }
        kinds.sort_by_key(|kind| {
            if grouped_by_gitops && preferred(kind.1[0]) {
                0
            } else {
                lanes.order(kind.0) + 1
            }
        });
        display.extend(kinds.into_iter().flat_map(|kind| kind.1));
    }
    page_from_order(display, grouped_by_gitops, multi_context, view)
}

#[cfg(test)]
fn page_from_order(
    display: Vec<&ResourceSummary>,
    grouped_by_gitops: bool,
    multi_context: bool,
    view: &TableView<'_>,
) -> TablePage {
    let total = display.len();
    let page_count = total.div_ceil(PAGE_SIZE).max(1);
    let page = view.page.min(page_count - 1);
    let start = page * PAGE_SIZE;
    let page_rows = &display[start..(start + PAGE_SIZE).min(total)];
    let selected = view.selected.and_then(|selected| {
        resolve_position(display.iter().copied().enumerate(), selected).map(|pos| display[pos])
    });
    TablePage {
        selected_row: selected.and_then(|selected| {
            page_rows
                .iter()
                .position(|row| std::ptr::eq(*row, selected))
        }),
        entries: page_entries(
            page_rows,
            grouped_by_gitops,
            multi_context,
            selected,
            view.collapsed,
            ResourceGrouping::OwnerKind,
        ),
        rows: page_rows.iter().map(|row| (*row).clone()).collect(),
        total,
        page_count,
    }
}

// A versionless lookup must not arbitrarily pick one of two API groups.
// An exact match wins even if a versionless candidate appears first.
#[cfg(test)]
#[test]
fn ambiguous_selection_stays_unselected() {
    let row = |version: Option<&str>| -> ResourceSummary {
        serde_json::from_value(serde_json::json!({
            "name":"demo","kind":"Widget","cluster":"test","namespace":"ns","age":"1d","apiVersion":version
        })).unwrap()
    };
    let rows: Visible = [row(Some("a/v1")), row(Some("b/v1")), row(None)]
        .into_iter()
        .collect();
    assert_eq!(rows.selected_position(&[0, 1], &row(None)), None);
    assert_eq!(rows.selected_position(&[1], &row(None)), Some(0));
    assert_eq!(
        rows.selected_position(&[2, 0, 1], &row(Some("b/v1"))),
        Some(2)
    );
    assert_eq!(rows.selected_position(&[0, 1, 2], &row(None)), Some(2));
}

impl Visible {
    /// Resolve once over the entire display order, so pagination cannot hide
    /// an exact match or turn an ambiguous fallback into a unique match.
    pub(crate) fn selected_position(
        &self,
        order: &[usize],
        target: &ResourceSummary,
    ) -> Option<usize> {
        let hash = identity_hash(target);
        let identities = self.source().row_identities();
        resolve_position(
            order
                .iter()
                .copied()
                .enumerate()
                .filter(|&(_, index)| identities[index] == hash)
                .map(|(position, index)| (position, &self.all_rows()[index])),
            target,
        )
    }

    /// The resolved source index (even a miss) depends only on membership
    /// and identity. Sorting and paging only move that index within the order.
    pub(crate) fn selected_index(&self, target: &ResourceSummary) -> Option<usize> {
        let mut slot = self.resolved.borrow_mut();
        if let Some((identity, index)) = slot.as_ref()
            && identity.matches(target)
        {
            return *index;
        }
        let order = self.order(false);
        let index = self.selected_position(order, target).map(|pos| order[pos]);
        *slot = Some((SelectionIdentity::from(target), index));
        index
    }
}

fn resolve_position<'a>(
    candidates: impl Iterator<Item = (usize, &'a ResourceSummary)>,
    target: &ResourceSummary,
) -> Option<usize> {
    let mut fallback = None;
    let mut ambiguous = false;
    for (position, row) in candidates {
        if !same_resource(row, target) {
            continue;
        }
        if row.api_version == target.api_version {
            return Some(position);
        }
        if row.api_version.is_none() || target.api_version.is_none() {
            ambiguous |= fallback.replace(position).is_some();
        }
    }
    fallback.filter(|_| !ambiguous)
}

fn page_entries(
    rows: &[&ResourceSummary],
    grouped_by_gitops: bool,
    multi_context: bool,
    selected: Option<&ResourceSummary>,
    collapsed: &HashSet<String>,
    grouping: ResourceGrouping,
) -> Vec<Entry> {
    if grouping == ResourceGrouping::Flat
        || (grouping == ResourceGrouping::Owner && !grouped_by_gitops)
    {
        return (0..rows.len()).map(Entry::Row).collect();
    }
    let show_kinds = grouping == ResourceGrouping::OwnerKind;
    // The selected resource's groups stay open even when collapsed, as on the web.
    let selected = selected.map(|row| {
        let group = ownership_group(row, multi_context).0;
        (
            group_key(&group),
            show_kinds.then(|| type_key(&group, &type_label(row), grouped_by_gitops)),
        )
    });
    let labels: Vec<_> = rows
        .iter()
        .map(|row| {
            (
                ownership_group(row, multi_context).0,
                show_kinds.then(|| type_label(row)),
            )
        })
        .collect();
    let mut group_counts = HashMap::new();
    let mut type_counts = HashMap::new();
    for (group, kind) in &labels {
        *group_counts.entry(group.as_str()).or_insert(0) += 1;
        if let Some(kind) = kind {
            *type_counts
                .entry((grouped_by_gitops.then_some(group.as_str()), kind.as_str()))
                .or_insert(0) += 1;
        }
    }
    let mut entries = Vec::new();
    let mut previous: Option<(&str, Option<&str>)> = None;
    for (index, (row, (group, kind))) in rows.iter().zip(&labels).enumerate() {
        let group_changed = previous.is_none_or(|(g, _)| g != group);
        let row_group_key = group_key(group);
        let group_collapsed = grouped_by_gitops
            && selected
                .as_ref()
                .is_none_or(|(key, _)| *key != row_group_key)
            && collapsed.contains(&row_group_key);
        if grouped_by_gitops && group_changed {
            entries.push(Entry::Group {
                key: row_group_key,
                label: group.clone(),
                count: group_counts[group.as_str()],
                collapsed: group_collapsed,
            });
        }
        let mut type_collapsed = false;
        if let Some(kind) = kind {
            let row_type_key = type_key(group, kind, grouped_by_gitops);
            type_collapsed = selected.as_ref().and_then(|(_, key)| key.as_ref())
                != Some(&row_type_key)
                && collapsed.contains(&row_type_key);
            let type_changed = previous
                .is_none_or(|(g, t)| (grouped_by_gitops && g != group) || t != Some(kind.as_str()));
            if type_changed && !group_collapsed {
                entries.push(Entry::Type {
                    key: row_type_key,
                    label: kind.clone(),
                    kind: row.kind.clone(),
                    count: type_counts
                        [&(grouped_by_gitops.then_some(group.as_str()), kind.as_str())],
                    collapsed: type_collapsed,
                });
            }
        }
        if !group_collapsed && !type_collapsed {
            entries.push(Entry::Row(index));
        }
        previous = Some((group, kind.as_deref()));
    }
    entries
}

/// The table page in display order: the prepared order for the default sort,
/// and a sort of the visible rows' packed keys for any other sort.
pub fn indexed_table_page(
    visible: &Visible,
    view: &TableView<'_>,
    usage: impl Fn(&ResourceSummary) -> table_sort::Usage,
) -> TablePage {
    let alternate;
    let order = if view.sort == Sort::default() {
        visible.order(false)
    } else {
        alternate = visible.sorted_order(&view.sort, ResourceGrouping::OwnerKind, usage);
        &alternate
    };
    let page = project_table_page(visible, view, order, ResourceGrouping::OwnerKind);
    TablePage {
        entries: page.entries,
        selected_row: page.selected_row,
        rows: page
            .rows
            .into_iter()
            .map(|index| visible.all_rows()[index].clone())
            .collect(),
        total: page.total,
        page_count: page.page_count,
    }
}

pub(crate) fn project_table_page(
    visible: &Visible,
    view: &TableView<'_>,
    order: &[usize],
    grouping: ResourceGrouping,
) -> TablePage<usize> {
    let _profile = crate::frame_profile::scope("table", "project");
    let total = order.len();
    let page_count = total.div_ceil(PAGE_SIZE).max(1);
    let start = view.page.min(page_count - 1) * PAGE_SIZE;
    let indices = &order[start..(start + PAGE_SIZE).min(total)];
    let rows = visible.all_rows();
    let projected: Vec<_> = indices.iter().map(|&index| &rows[index]).collect();
    let selected_index = view
        .selected
        .and_then(|target| visible.selected_index(target));
    let selected = selected_index.map(|index| &rows[index]);
    TablePage {
        selected_row: selected_index.and_then(|index| indices.iter().position(|&i| i == index)),
        entries: page_entries(
            &projected,
            visible.grouped_by_gitops,
            visible.source().multi_context(),
            selected,
            view.collapsed,
            grouping,
        ),
        rows: indices.to_vec(),
        total,
        page_count,
    }
}

/// The reference display order of `rows` from `contexts`, the context list
/// their prepared rows were built with.
#[cfg(test)]
pub(super) fn display_order(rows: &[ResourceSummary], contexts: &[String]) -> (Vec<usize>, bool) {
    let grouped = rows.iter().any(|row| owner_ref(row).is_some());
    let collapsed = HashSet::new();
    let mut indices = Vec::new();
    for page in 0..rows.len().div_ceil(PAGE_SIZE) {
        let view = TableView {
            page,
            sort: Sort::default(),
            collapsed: &collapsed,
            selected: None,
        };
        let refs: Vec<&ResourceSummary> = rows.iter().collect();
        let order =
            table_sort::reference::order(&refs, contexts, &view.sort, |_| Default::default());
        let output = grouped_page(
            order.into_iter().map(|index| refs[index]).collect(),
            &view,
            |_| false,
            &crate::preferences::KindLanes::default(),
            contexts.len() > 1,
        );
        indices.extend(output.rows.iter().map(|row| {
            rows.iter()
                .position(|candidate| same_resource(candidate, row))
                .unwrap()
        }));
    }
    (indices, grouped)
}
