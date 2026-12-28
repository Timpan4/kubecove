//! The map grouped by namespace and workload, and the table filter a group opens with.
//! Mirrors `resourceBrowserGroups.svelte.ts`. The counts come from `topology::groups`.

use super::{Inspector, TopologyLoad};
use crate::inspector::live_status::{
    STALE_NOTICE_DELAY, STALE_NOTICE_MIN_VISIBLE, waiting_for_watch,
};
use crate::inspector::watch_status::LiveStatus;
use crate::model::{PreparedRows, RowsId, SelectionIdentity, Visible};
use crate::topology::{
    Index,
    groups::{self, FailedRead, GROUP_ABOVE, Groups, NO_WORKLOAD_LABEL, WorkloadGroup},
};
use gpui_kit::{Context, UniformListScrollHandle};
use kubecove_lib::models::{NO_WORKLOAD, ResourceTopology};
use std::sync::Arc;

#[derive(Default)]
pub(in crate::inspector) struct GroupState {
    /// The user's choice. Without one, only large graphs open grouped.
    pub(super) choice: Option<bool>,
    /// The open namespace. `Some(None)` is the cluster-scoped group.
    pub(super) open: Option<Option<String>>,
    /// The node id of the workload the map draws.
    branch: Option<String>,
    /// The selected resource the branch already followed.
    followed: Option<SelectionIdentity>,
    table: Option<TableGroup>,
    /// The filtered rows without the table group, while one is set.
    base: Option<Visible>,
    row_nodes: Option<RowNodes>,
    pub(super) counted: Option<Counted>,
    pub(super) scroll: UniformListScrollHandle,
}

/// Each row's node. Patching rows in place keeps it.
struct RowNodes {
    index: Arc<Index>,
    rows: RowsId,
    nodes: Vec<u32>,
}

/// The counts and the rows of the group list.
pub(super) struct Counted {
    pub(super) groups: Groups,
    pub(super) rows: Vec<ListRow>,
    open: Option<Option<String>>,
}

#[derive(Clone, Copy)]
pub(super) struct ListRow {
    /// A position in `Groups::namespaces`.
    pub(super) namespace: usize,
    pub(super) workload: Option<WorkloadGroup>,
}

/// What the map draws of the graph.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Drawn {
    Everything,
    /// Grouped, with no workload chosen.
    Nothing,
    /// The workload this node heads.
    Branch(usize),
}

impl Drawn {
    /// The nodes to keep, or `None` for all of them.
    pub(super) fn mask(self, index: &Index) -> Option<Vec<bool>> {
        match self {
            Self::Everything => None,
            Self::Nothing => Some(vec![false; index.node_count()]),
            Self::Branch(head) => Some(index.branch(head)),
        }
    }
}

enum TableWorkload {
    /// The whole namespace.
    All,
    /// Everything outside the workloads.
    Other,
    /// The node id of the workload.
    Id(String),
}

/// One group as the table's filter. It ends when the context, the map mode or
/// the namespaces change.
struct TableGroup {
    scope: GroupScope,
    namespace: Option<String>,
    workload: TableWorkload,
    label: String,
}

#[derive(PartialEq, Eq)]
struct GroupScope {
    context: String,
    network: bool,
    namespaces: Vec<String>,
}

impl GroupState {
    pub(in crate::inspector) fn filters_table(&self) -> bool {
        self.table.is_some()
    }

    /// Lets go of the shared rows, which are patched in place while nothing else holds them.
    pub(in crate::inspector) fn release_source(&mut self) {
        if let Some(base) = &mut self.base {
            base.release_source();
        }
    }

    pub(in crate::inspector) fn clear_table(&mut self) {
        self.table = None;
        self.base = None;
    }

    pub(in crate::inspector) fn table_label(&self) -> Option<&str> {
        self.table.as_ref().map(|group| group.label.as_str())
    }

    /// The rows before the group filter, in a buffer to filter into.
    pub(in crate::inspector) fn take_base(&mut self) -> Visible {
        self.base.take().unwrap_or_default()
    }

    pub(in crate::inspector) fn set_base(&mut self, base: Option<Visible>) {
        self.base = base;
    }

    fn prepare_row_nodes(
        &mut self,
        index: &Arc<Index>,
        topology: &ResourceTopology,
        source: &PreparedRows,
    ) {
        let known = self
            .row_nodes
            .take()
            .filter(|known| known.rows == source.identity() && Arc::ptr_eq(&known.index, index));
        self.row_nodes = Some(known.unwrap_or_else(|| RowNodes {
            index: index.clone(),
            rows: source.identity(),
            nodes: groups::row_nodes(index, topology, source, source.row_identities()),
        }));
    }
}

impl Inspector {
    /// The rows the map draws and counts: the table's, before its group filter.
    pub(super) fn map_rows(&self) -> &Visible {
        self.map.groups.base.as_ref().unwrap_or(&self.visible)
    }

    pub(super) fn groups_available(&self) -> bool {
        !self.map.network
            && matches!(&self.map.topology, TopologyLoad::Ready(topology) if !topology.nodes.is_empty())
    }

    pub(super) fn map_grouped(&self) -> bool {
        let TopologyLoad::Ready(topology) = &self.map.topology else {
            return false;
        };
        let is_large = topology.nodes.len() > GROUP_ABOVE;
        self.groups_available() && self.map.groups.choice.unwrap_or(is_large)
    }

    pub(super) fn drawn(&self, index: &Index) -> Drawn {
        if !self.map_grouped() {
            return Drawn::Everything;
        }
        let head = self.map.groups.branch.as_deref();
        head.and_then(|id| index.position(id))
            .map_or(Drawn::Nothing, Drawn::Branch)
    }

    /// Whether the map shows the last observed state, as `mapStaleShown` does on the web.
    pub(super) fn map_is_stale(&self) -> bool {
        let freshness = self.notice_freshness();
        let failed = freshness.map == Some(LiveStatus::RefreshFailed)
            || self.notice_read_errors(&freshness).1.is_some();
        let waiting = self.loading.phase_after(
            "map-groups-stale",
            waiting_for_watch(freshness.map),
            STALE_NOTICE_DELAY,
            STALE_NOTICE_MIN_VISIBLE,
        );
        failed || waiting.shown()
    }

    /// Brings the counts and the branch up to date. `changed` says the rows or
    /// the graph may have changed since the last call.
    pub(super) fn sync_groups(&mut self, changed: bool) {
        if !self.map_grouped() || !self.map_is_open() {
            self.map.groups.counted = None;
            return;
        }
        self.follow_selection();
        if changed || self.map.groups.counted.is_none() {
            self.count_groups();
        }

        let TopologyLoad::Ready(topology) = &self.map.topology else {
            return;
        };
        let GroupState { counted, open, .. } = &mut self.map.groups;
        if let Some(counted) = counted
            && (counted.rows.is_empty() || counted.open != *open)
        {
            counted.open.clone_from(open);
            counted.rows = list_rows(&counted.groups, topology, open.as_ref());
        }
    }

    fn count_groups(&mut self) {
        let (TopologyLoad::Ready(topology), Some(index)) = (&self.map.topology, &self.map.index)
        else {
            return;
        };
        let (topology, index) = (topology.clone(), index.clone());
        let _span = crate::frame_profile::scope("map", "count_groups");

        let source = self.map_rows().source().clone();
        self.map
            .groups
            .prepare_row_nodes(&index, &topology, &source);
        let nodes = self.map.groups.row_nodes.as_ref();
        let nodes = nodes.map_or(&[][..], |known| &known.nodes);

        let context = self.map_context();
        let position = source
            .context_names()
            .iter()
            .position(|name| name == context);
        let in_context = |row: usize| Some(source.row_contexts()[row] as usize) == position;
        let in_scope = self.row_index.in_scope();
        let rows = self.map_rows();
        let failed = self.observation.failed_lists(context);
        let groups = groups::count(
            &index,
            &source,
            nodes,
            |row| in_context(row) && in_scope.get(row).copied().unwrap_or(false),
            |row| rows.contains_index(row),
            failed.iter().map(|list| FailedRead {
                namespace: list.namespace.as_deref(),
                denied: list.denied,
            }),
        );
        self.map.groups.counted = Some(Counted {
            groups,
            rows: Vec::new(),
            open: None,
        });
    }

    /// Opens the branch of a resource opened elsewhere, once per resource, so the
    /// reader can still look at another workload while its details stay open.
    fn follow_selection(&mut self) {
        let Some(selected) = self.detail.resource() else {
            self.map.groups.followed = None;
            return;
        };
        let followed = self.map.groups.followed.as_ref();
        if followed.is_some_and(|identity| identity.matches(selected)) {
            return;
        }
        let (TopologyLoad::Ready(topology), Some(index)) = (&self.map.topology, &self.map.index)
        else {
            return;
        };
        let Some(node) = index.node_of(topology, selected) else {
            return;
        };

        let followed = SelectionIdentity::from(selected);
        let is_drawn = match self.drawn(index) {
            Drawn::Branch(head) => index.branch(head)[node],
            _ => false,
        };
        let head = index
            .head_of(node)
            .filter(|_| !is_drawn)
            .map(|head| &topology.nodes[head]);
        let target = head.map(|head| (head.id.clone(), head.namespace.clone()));

        let groups = &mut self.map.groups;
        groups.followed = Some(followed);
        if let Some((branch, namespace)) = target {
            groups.branch = Some(branch);
            groups.open = Some(namespace);
        }
    }

    pub(super) fn toggle_grouping(&mut self, cx: &mut Context<Self>) {
        self.map.groups.choice = Some(!self.map_grouped());
        cx.notify();
    }

    pub(super) fn toggle_map_namespace(
        &mut self,
        namespace: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let groups = &mut self.map.groups;
        let is_open = groups.open.as_ref() == Some(&namespace);
        groups.open = (!is_open).then_some(namespace);
        groups.branch = None;
        cx.notify();
    }

    /// Draws the workload `head` leads, or stops drawing it.
    pub(super) fn toggle_branch(&mut self, head: usize, cx: &mut Context<Self>) {
        let TopologyLoad::Ready(topology) = &self.map.topology else {
            return;
        };
        let Some(node) = topology.nodes.get(head) else {
            return;
        };
        let branch = &mut self.map.groups.branch;
        *branch = (branch.as_deref() != Some(node.id.as_str())).then(|| node.id.clone());
        cx.notify();
    }

    /// Shows only this group's rows in the table. The other filters stay as they are.
    pub(super) fn open_group_in_table(&mut self, row: ListRow, cx: &mut Context<Self>) {
        let (Some(counted), TopologyLoad::Ready(topology)) =
            (&self.map.groups.counted, &self.map.topology)
        else {
            return;
        };
        let Some(group) = counted.groups.namespaces.get(row.namespace) else {
            return;
        };
        let (workload, label) = match row.workload {
            None => (TableWorkload::All, group.label().to_owned()),
            Some(workload) => {
                let node = workload.node().map(|head| &topology.nodes[head]);
                let name = workload_name(topology, workload);
                (
                    node.map_or(TableWorkload::Other, |node| {
                        TableWorkload::Id(node.id.clone())
                    }),
                    format!("{} / {name}", group.label()),
                )
            }
        };
        let namespace = group.namespace.clone();
        self.map.groups.table = Some(TableGroup {
            scope: self.group_scope(),
            namespace,
            workload,
            label,
        });
        self.table_open = true;
        self.table_page = 0;
        self.filter_search(cx);
    }

    pub(in crate::inspector) fn clear_table_group(&mut self, cx: &mut Context<Self>) {
        self.map.groups.clear_table();
        self.table_page = 0;
        self.filter_search(cx);
    }

    /// Drops the table's group after a change of context or mode ended it.
    pub(in crate::inspector) fn end_table_group(&mut self, cx: &mut Context<Self>) {
        if self.map.groups.filters_table() {
            self.clear_table_group(cx);
        }
    }

    pub(super) fn draws_branch(&self, head: usize) -> bool {
        let index = self.map.index.as_ref();
        index.is_some_and(|index| self.drawn(index) == Drawn::Branch(head))
    }

    pub(super) fn map_draws_nothing(&self) -> bool {
        let index = self.map.index.as_ref();
        index.is_some_and(|index| self.drawn(index) == Drawn::Nothing)
    }

    fn group_scope(&self) -> GroupScope {
        GroupScope {
            context: self.map_context().to_owned(),
            network: self.map.network,
            namespaces: self.filters.namespaces.clone(),
        }
    }

    /// Which rows of `source` the table's group keeps, or `None` without a group.
    /// While the graph is read again nobody knows, so it keeps none.
    pub(in crate::inspector) fn table_group_rows(
        &mut self,
        source: &PreparedRows,
    ) -> Option<Vec<bool>> {
        let scope = self.group_scope();
        if self.map.groups.table.as_ref()?.scope != scope {
            self.map.groups.clear_table();
            return None;
        }
        let nothing = vec![false; source.len()];
        let (TopologyLoad::Ready(topology), Some(index)) = (&self.map.topology, &self.map.index)
        else {
            return Some(nothing);
        };

        let (topology, index) = (topology.clone(), index.clone());
        self.map.groups.prepare_row_nodes(&index, &topology, source);
        let groups = &self.map.groups;
        let (Some(group), Some(known)) = (&groups.table, &groups.row_nodes) else {
            return Some(nothing);
        };
        let head = match &group.workload {
            TableWorkload::All => None,
            TableWorkload::Other => Some(NO_WORKLOAD),
            // A workload that is gone keeps nothing, rather than everything outside workloads.
            TableWorkload::Id(id) => match index.position(id).map(i32::try_from) {
                Some(Ok(head)) => Some(head),
                _ => return Some(nothing),
            },
        };
        let contexts = source.context_names();
        let context = contexts.iter().position(|name| *name == scope.context);
        let kept = source.iter().enumerate().map(|(row, summary)| {
            Some(source.row_contexts()[row] as usize) == context
                && summary.namespace == group.namespace
                && head.is_none_or(|head| index.row_head(known.nodes[row]) == head)
        });
        Some(kept.collect())
    }
}

pub(super) fn workload_name(topology: &ResourceTopology, workload: WorkloadGroup) -> &str {
    workload
        .node()
        .map_or(NO_WORKLOAD_LABEL, |head| &topology.nodes[head].name)
}

/// The list's row key, the same as `data-topology-group` on the web.
pub(super) fn row_key(groups: &Groups, topology: &ResourceTopology, row: ListRow) -> String {
    let namespace = groups.namespaces[row.namespace].namespace.as_deref();
    let namespace = namespace.unwrap_or_default();
    let Some(workload) = row.workload else {
        return namespace.to_owned();
    };
    let kind = workload
        .node()
        .map_or("", |head| topology.nodes[head].kind.as_str());
    format!("{namespace}/{kind}/{}", workload_name(topology, workload))
}

/// Every namespace, with the workloads of the open one below it.
fn list_rows(
    groups: &Groups,
    topology: &ResourceTopology,
    open: Option<&Option<String>>,
) -> Vec<ListRow> {
    let mut rows = Vec::with_capacity(groups.namespaces.len());
    for (namespace, group) in groups.namespaces.iter().enumerate() {
        rows.push(ListRow {
            namespace,
            workload: None,
        });
        if open == Some(&group.namespace) {
            let workloads = groups.workloads(topology, group.namespace.as_deref());
            rows.extend(workloads.into_iter().map(|workload| ListRow {
                namespace,
                workload: Some(workload),
            }));
        }
    }
    rows
}

/// The line above the list.
pub(super) fn summary(groups: &Groups, is_stale: bool) -> String {
    let plural = |count: u32, word: &str| {
        let end = if count == 1 { "" } else { "s" };
        format!("{count} {word}{end}")
    };
    let mut parts = vec![plural(groups.total_objects, "object")];
    if groups.total_hidden > 0 {
        parts.push(format!("{} hidden by filters", groups.total_hidden));
    }
    if groups.denied > 0 {
        parts.push(format!(
            "{} denied in every namespace",
            plural(groups.denied, "kind")
        ));
    }
    if is_stale {
        parts.push("last observed state".to_owned());
    }
    parts.join(" · ")
}
