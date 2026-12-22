//! Immutable resource rows and prepared search/group keys. Filter changes only
//! select and order indices; resource strings stay with their source snapshot.

use super::{HealthSummary, OwnerRef};
mod free;
mod live;
mod order;
mod patch;
mod search;
mod sort;
use crate::collate::Key;
pub(crate) use free::{free_later, release_later};
use kubecove_lib::models::{GitOpsOwnerSummary, ResourceSummary};
#[cfg(test)]
pub(crate) use patch::reconcile;
pub(crate) use patch::{Added, ObservedNames, RowsChange, watch_lists};
pub(crate) use search::SearchMatches;
use std::{
    cell::RefCell,
    collections::HashMap,
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
};

#[cfg(test)]
mod patch_tests;
#[cfg(test)]
mod tests;

pub(crate) struct KindFilter<'a, F> {
    pub kinds: &'a [String],
    pub selected: F,
}

pub(crate) struct RowKey {
    /// The row's GitOps owner in `PreparedRows::owners`.
    owner: Option<u32>,
    group: usize,
    lane: usize,
    kind: usize,
    pub(crate) variant: usize,
}

impl RowKey {
    /// The row's GitOps owner as an index into `PreparedRows::owner_at`.
    pub(crate) fn owner_index(&self) -> Option<usize> {
        self.owner.map(|owner| owner as usize)
    }
}

/// A distinct GitOps owner of the prepared rows.
struct Owner {
    /// The owner filter's `filterKey`.
    key: String,
    label: String,
    group: usize,
    /// The owner filter list's order: collated label, then key.
    rank: u32,
    /// The same for owners that share `key`, which the list shows once.
    key_id: u32,
}

/// Which prepared rows a derived view was built from. Each preparation takes a
/// new one; patching rows in place keeps it.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct RowsId(u64);

static ROWS_ID: AtomicU64 = AtomicU64::new(1);

impl Default for RowsId {
    fn default() -> Self {
        Self(ROWS_ID.fetch_add(1, Ordering::Relaxed))
    }
}

#[derive(Default)]
pub(crate) struct PreparedRows {
    rows: Vec<ResourceSummary>,
    /// The contexts in rank order: the caller's list, which keeps a context's
    /// rank while it has no rows, then any other row cluster in first-seen order.
    contexts: Vec<String>,
    /// Each row's index in `contexts`, which is its context rank.
    context: Vec<u32>,
    /// Each row's `identity_hash`. Patches in place keep identities, so a
    /// rebuild is the only change.
    identities: Vec<u64>,
    identity: RowsId,
    revision: u64,
    live: live::LiveColumns,
    keys: Vec<RowKey>,
    search: search::SearchText,
    groups: Vec<u8>,
    kinds: Vec<(String, usize)>,
    custom_kinds: Vec<usize>,
    by_kind: Vec<Vec<usize>>,
    variants: Vec<usize>,
    lanes: Vec<Lane>,
    by_name: Vec<usize>,
    sort: sort::SortColumns,
    owners: Vec<Owner>,
    /// The number of distinct owner filter keys.
    owner_keys: usize,
    /// Set by `with_inherited_owners`: each row whose GitOps owner it inherited,
    /// with the owner the backend sent. `swap_owners` exchanges the two, so a
    /// watch patch compares and replaces backend rows.
    inherited: Vec<(usize, Option<GitOpsOwnerSummary>)>,
    /// Row indices sorted by a hash of kind, namespace and name, built by the
    /// first named watch patch. Patches in place keep every row's index.
    slots: Option<Vec<(u64, u32)>>,
}

struct Lane {
    group: usize,
    kind: usize,
}

impl std::ops::Deref for PreparedRows {
    type Target = [ResourceSummary];
    fn deref(&self) -> &Self::Target {
        &self.rows
    }
}

impl PreparedRows {
    pub(crate) fn fill_kind_mask(
        &self,
        kinds: &KindFilter<'_, impl Fn(&str, Option<&str>) -> bool>,
        allowed: &mut Vec<bool>,
    ) {
        allowed.clear();
        allowed.extend(self.variants.iter().map(|&index| {
            let row = &self.rows[index];
            kinds.kinds.contains(&row.kind)
                && (kinds.selected)(&row.kind, row.api_version.as_deref())
        }));
    }

    /// Whether any row has this kind and API version. Reads one row per distinct
    /// pair, not every row.
    pub(crate) fn has_kind(&self, kind: &str, api_version: &str) -> bool {
        self.variants.iter().any(|&index| {
            let row = &self.rows[index];
            row.kind == kind && row.api_version.as_deref() == Some(api_version)
        })
    }

    pub(crate) fn keyed_rows(&self) -> impl Iterator<Item = (&ResourceSummary, &RowKey)> {
        self.rows.iter().zip(&self.keys)
    }

    /// The owner filter's `filterKey` and label of a row's GitOps owner.
    pub(crate) fn owner(&self, key: &RowKey) -> Option<(&str, &str)> {
        Some(self.owner_at(key.owner_index()?))
    }

    /// The rows' contexts in rank order, which `row_contexts` indexes.
    pub(crate) fn context_names(&self) -> &[String] {
        &self.contexts
    }

    /// Each row's context as an index into `context_names`.
    pub(crate) fn row_contexts(&self) -> &[u32] {
        &self.context
    }

    /// Each row's `identity_hash`, prepared with the rows off the UI thread.
    pub(crate) fn row_identities(&self) -> &[u64] {
        &self.identities
    }

    /// The number of distinct GitOps owners, which `RowKey::owner_index` indexes.
    pub(crate) fn owner_count(&self) -> usize {
        self.owners.len()
    }

    /// The number of distinct owner filter keys, which `owner_key_id` indexes.
    pub(crate) fn owner_key_count(&self) -> usize {
        self.owner_keys
    }

    /// The owner's filter key as an index below `owner_key_count`.
    pub(crate) fn owner_key_id(&self, index: usize) -> usize {
        self.owners[index].key_id as usize
    }

    /// The owner's position in the filter list: collated label, then key.
    pub(crate) fn owner_rank(&self, index: usize) -> u32 {
        self.owners[index].rank
    }

    /// The `filterKey` and label of the owner at an index below `owner_count`.
    pub(crate) fn owner_at(&self, index: usize) -> (&str, &str) {
        let owner = &self.owners[index];
        (&owner.key, &owner.label)
    }

    pub(crate) fn identity(&self) -> RowsId {
        self.identity
    }

    pub(crate) fn custom_kinds(&self) -> impl Iterator<Item = &str> {
        self.custom_kinds
            .iter()
            .map(|&kind| self.kinds[kind].0.as_str())
    }

    pub(crate) fn revision(&self) -> (RowsId, u64) {
        (self.identity, self.revision)
    }

    /// Whether the view lists several contexts, which adds the context to
    /// owner and Helm group labels, owner filter keys and search.
    pub(crate) fn multi_context(&self) -> bool {
        self.contexts.len() > 1
    }

    /// The resource view's rows, with GitOps owners inherited in place as the
    /// filter, table and detail pane show them.
    pub(crate) fn with_inherited_owners(
        mut rows: Vec<ResourceSummary>,
        contexts: &[String],
    ) -> Self {
        let inherited = {
            let _profile = crate::frame_profile::scope("rows", "inherit_owners");
            super::inherit_gitops_owners(&mut rows)
        };
        let mut prepared = Self::new(rows, contexts);
        prepared.inherited = inherited;
        prepared
    }

    /// The rows with the GitOps owners the backend sent.
    pub(crate) fn backend_rows(&self) -> Vec<ResourceSummary> {
        let mut rows = self.rows.clone();
        for (index, owner) in &self.inherited {
            rows[*index].git_ops_owner = owner.clone();
        }
        rows
    }

    fn backend_owner(&self, index: usize) -> &Option<GitOpsOwnerSummary> {
        match self.inherited.binary_search_by_key(&index, |(row, _)| *row) {
            Ok(position) => &self.inherited[position].1,
            Err(_) => &self.rows[index].git_ops_owner,
        }
    }

    pub(crate) fn backend_row(&self, index: usize) -> ResourceSummary {
        let mut row = self.rows[index].clone();
        row.git_ops_owner.clone_from(self.backend_owner(index));
        row
    }

    /// Copies the changed payloads into a combined view with the same static keys.
    pub(crate) fn update_from(&mut self, source: &Self, offset: usize, indices: &[usize]) {
        for &index in indices {
            self.rows[offset + index].clone_from(&source.rows[index]);
        }
        self.note_replaced(offset, indices);
    }

    fn swap_owners(&mut self) {
        for (index, owner) in &mut self.inherited {
            std::mem::swap(&mut self.rows[*index].git_ops_owner, owner);
        }
    }

    /// Prepares patched rows again. Only the resource view's rows are patched.
    fn rebuild(&mut self) {
        let contexts = std::mem::take(&mut self.contexts);
        *self = Self::with_inherited_owners(std::mem::take(&mut self.rows), &contexts);
    }

    /// Prepares the rows of a view whose contexts, in rank order, are `contexts`.
    pub(crate) fn new(rows: Vec<ResourceSummary>, contexts: &[String]) -> Self {
        let _span = crate::frame_profile::scope("rows", "prepare");
        let (contexts, context) = context_ranks(&rows, contexts);
        let identities = rows.iter().map(identity_hash).collect();
        let multi_context = contexts.len() > 1;
        let names: Vec<Key<'_>> = rows.iter().map(|row| Key::new(&row.name, true)).collect();
        let mut sorted: Vec<_> = (0..rows.len()).collect();
        sorted.sort_by(|&a, &b| {
            names[a]
                .cmp(&names[b])
                .then_with(|| context[a].cmp(&context[b]))
        });
        let mut groups = Vec::new();
        // Group labels, owner strings and owner groups are built once per
        // distinct owner or Helm release, not once per row.
        let mut group_ids: HashMap<String, usize> = HashMap::new();
        let mut group = |label: String, rank: u8| {
            let next = groups.len();
            *group_ids.entry(label).or_insert_with(|| {
                groups.push(rank);
                next
            })
        };
        // Owners and Helm releases are distinct per context.
        let mut owner_ids: HashMap<(u32, OwnerRef<'_>), u32> = HashMap::new();
        let mut owners: Vec<Owner> = Vec::new();
        let mut helm_groups: HashMap<(u32, &str), usize> = HashMap::new();
        let mut kinds: Vec<(String, usize)> = Vec::new();
        let mut custom_kinds = Vec::new();
        let mut custom_seen = Vec::new();
        let mut by_kind: Vec<Vec<usize>> = Vec::new();
        let mut lane_ids = HashMap::new();
        let mut lanes = Vec::new();
        let mut variants = Vec::new();
        let mut variant_ids = HashMap::new();
        let mut search = search::SearchText::with_capacity(rows.len());
        let keys = rows
            .iter()
            .enumerate()
            .map(|(index, row)| {
                let row_context = context[index];
                let owner_ref = super::owner_ref(row);
                let owner = owner_ref.map(|owner_ref| {
                    *owner_ids
                        .entry((row_context, owner_ref))
                        .or_insert_with(|| {
                            let label =
                                super::in_context(owner_ref.label(), &row.cluster, multi_context);
                            owners.push(Owner {
                                key: owner_ref.filter_key(&row.cluster, multi_context),
                                group: group(label.clone(), 0),
                                label,
                                rank: 0,
                                key_id: 0,
                            });
                            u32::try_from(owners.len() - 1).expect("owner count fits u32")
                        })
                });
                let group = match (owner, row.helm_release.as_deref()) {
                    (Some(owner), _) => owners[owner as usize].group,
                    (None, Some(release)) => *helm_groups
                        .entry((row_context, release))
                        .or_insert_with(|| {
                            let label = super::helm_group(release);
                            group(super::in_context(label, &row.cluster, multi_context), 1)
                        }),
                    (None, None) => group(super::no_owner_group(row).to_owned(), 2),
                };
                let kind = kinds
                    .iter()
                    .position(|(kind, _)| *kind == row.kind)
                    .unwrap_or_else(|| {
                        by_kind.push(Vec::new());
                        custom_seen.push(false);
                        kinds.push((
                            row.kind.clone(),
                            crate::preferences::KindLanes::default().order(&row.kind),
                        ));
                        kinds.len() - 1
                    });
                by_kind[kind].push(index);
                if row.dynamic == Some(true) && !custom_seen[kind] {
                    custom_seen[kind] = true;
                    custom_kinds.push(kind);
                }
                let variant = *variant_ids
                    .entry((row.kind.as_str(), row.api_version.as_deref()))
                    .or_insert_with(|| {
                        let id = variants.len();
                        variants.push(index);
                        id
                    });
                let next_lane = lanes.len();
                let lane = *lane_ids.entry((group, kind)).or_insert_with(|| {
                    lanes.push(Lane { group, kind });
                    next_lane
                });
                search.push(
                    row,
                    owner_ref,
                    multi_context.then_some(row.cluster.as_str()),
                );
                RowKey {
                    owner,
                    group,
                    lane,
                    kind,
                    variant,
                }
            })
            .collect();
        drop(variant_ids);
        drop(owner_ids);
        let owner_keys = rank_owners(&mut owners);
        let sort = sort::SortColumns::new(&rows, &names, &sorted, &kinds, &context, &contexts);
        drop(names);
        Self {
            live: live::LiveColumns::new(&rows),
            rows,
            contexts,
            context,
            identities,
            identity: RowsId::default(),
            revision: 0,
            keys,
            search,
            groups,
            kinds,
            custom_kinds,
            by_kind,
            variants,
            lanes,
            by_name: sorted,
            sort,
            owners,
            owner_keys,
            inherited: Vec::new(),
            slots: None,
        }
    }
}

/// A hash of a resource's cluster, kind, namespace and name, which the
/// ownership map matches its nodes to rows by. Equal hashes still compare the
/// fields.
pub(crate) fn identity_hash(row: &ResourceSummary) -> u64 {
    identity_hash_of(&row.cluster, &row.kind, &row.namespace, &row.name)
}

/// `identity_hash` of the row with these names.
pub(crate) fn identity_hash_of(
    cluster: &str,
    kind: &str,
    namespace: &Option<String>,
    name: &str,
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::hash::DefaultHasher::new();
    (cluster, kind, namespace, name).hash(&mut hasher);
    hasher.finish()
}

/// Sets each owner's filter list rank and key id, and returns the number of
/// distinct keys. Collating here, where the rows are prepared, leaves each
/// filter pass an integer sort.
fn rank_owners(owners: &mut [Owner]) -> usize {
    let index = |value: usize| u32::try_from(value).expect("owner count fits u32");
    let mut order: Vec<usize> = (0..owners.len()).collect();
    order.sort_by(|&a, &b| {
        crate::collate::collate(&owners[a].label, &owners[b].label, false)
            .then_with(|| owners[a].key.cmp(&owners[b].key))
    });
    let mut ids: HashMap<&str, u32> = HashMap::with_capacity(owners.len());
    let key_ids: Vec<u32> = owners
        .iter()
        .map(|owner| {
            let next = index(ids.len());
            *ids.entry(owner.key.as_str()).or_insert(next)
        })
        .collect();
    let keys = ids.len();
    for (rank, &owner) in order.iter().enumerate() {
        owners[owner].rank = index(rank);
    }
    for (owner, key_id) in owners.iter_mut().zip(key_ids) {
        owner.key_id = key_id;
    }
    keys
}

/// The contexts in rank order and each row's rank. `listed` comes first, so
/// a listed context keeps its rank while it has no rows. A row of a context
/// outside `listed` appends that context, in first-seen order, so every row
/// has a rank.
fn context_ranks(rows: &[ResourceSummary], listed: &[String]) -> (Vec<String>, Vec<u32>) {
    let rank = |count: usize| u32::try_from(count).expect("context count fits u32");
    let mut contexts: Vec<String> = Vec::with_capacity(listed.len());
    let mut ids: HashMap<&str, u32> = HashMap::with_capacity(listed.len());
    for context in listed {
        if let std::collections::hash_map::Entry::Vacant(entry) = ids.entry(context.as_str()) {
            entry.insert(rank(contexts.len()));
            contexts.push(context.clone());
        }
    }
    let ranks = rows
        .iter()
        .map(|row| {
            let next = rank(contexts.len());
            *ids.entry(row.cluster.as_str()).or_insert_with(|| {
                contexts.push(row.cluster.clone());
                next
            })
        })
        .collect();
    (contexts, ranks)
}

#[derive(Default)]
pub struct Visible {
    // The key identity survives releasing the row owner for watch reconciliation.
    identity: RowsId,
    source: Rc<PreparedRows>,
    indices: Vec<usize>,
    previous: Vec<usize>,
    /// Display order under the default sort.
    order: Vec<usize>,
    alternate_order: RefCell<Option<sort::AlternateOrder>>,
    /// Source indices survive sorting, but a membership change can resolve an ambiguity.
    pub(super) resolved: RefCell<Option<(super::SelectionIdentity, Option<usize>)>>,
    /// Visible rows in name order, the default sort's sequence.
    by_name: Vec<usize>,
    grouping: order::Grouping,
    preferred: Vec<bool>,
    lane_order: Vec<usize>,
    selected: Vec<bool>,
    matches: SearchMatches,
    pub(super) grouped_by_gitops: bool,
    generation: u64,
    /// Changes when `order` or `by_name` does, also under one `generation`.
    order_generation: u64,
    health: HealthSummary,
}

static GENERATION: AtomicU64 = AtomicU64::new(1);

impl Visible {
    pub(crate) fn release_source(&mut self) {
        self.source = Rc::default();
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }
    /// Changes with each new display order.
    pub(crate) fn order_generation(&self) -> u64 {
        self.order_generation
    }
    pub fn len(&self) -> usize {
        self.indices.len()
    }
    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }
    pub fn iter(&self) -> Rows<'_> {
        Rows {
            rows: &self.source.rows,
            indices: self.indices.iter(),
        }
    }
    pub fn health(&self) -> HealthSummary {
        self.health
    }
    pub(crate) fn source(&self) -> &Rc<PreparedRows> {
        &self.source
    }
    pub(crate) fn all_rows(&self) -> &[ResourceSummary] {
        &self.source.rows
    }
    pub(crate) fn contains_index(&self, index: usize) -> bool {
        self.selected[index]
    }
    /// The source rows the last refilter's query matched, before the other filters.
    pub(crate) fn search_matches(&self) -> &SearchMatches {
        &self.matches
    }
    pub(crate) fn order(&self, flat: bool) -> &[usize] {
        if flat { &self.by_name } else { &self.order }
    }

    #[cfg(test)]
    pub(super) fn ordered(&self) -> impl Iterator<Item = &ResourceSummary> {
        self.order.iter().map(|&index| &self.source.rows[index])
    }

    #[cfg(test)]
    pub(crate) fn refilter(&mut self, source: Rc<PreparedRows>, kinds: &[String], query: &str) {
        self.refilter_with(
            source,
            KindFilter {
                kinds,
                selected: |_: &str, _: Option<&str>| true,
            },
            query,
            |_, _, _| true,
            |_| false,
            &crate::preferences::KindLanes::default(),
        );
    }

    pub(crate) fn refilter_with(
        &mut self,
        source: Rc<PreparedRows>,
        kinds: KindFilter<'_, impl Fn(&str, Option<&str>) -> bool>,
        query: &str,
        // The row's index in `source`, the row and its owner filter key.
        included: impl Fn(usize, &ResourceSummary, Option<&str>) -> bool,
        preferred: impl Fn(&ResourceSummary) -> bool,
        lanes: &crate::preferences::KindLanes,
    ) {
        let mut allowed = Vec::new();
        source.fill_kind_mask(&kinds, &mut allowed);
        let keys = &source;
        self.refilter_prepared(
            source.clone(),
            query,
            |index, row| {
                let key = &keys.keys[index];
                allowed[key.variant] && included(index, row, keys.owner(key).map(|(key, _)| key))
            },
            |_, row| preferred(row),
            lanes,
        );
    }

    pub(crate) fn refilter_prepared(
        &mut self,
        source: Rc<PreparedRows>,
        query: &str,
        included: impl Fn(usize, &ResourceSummary) -> bool,
        preferred: impl Fn(usize, &ResourceSummary) -> bool,
        lanes: &crate::preferences::KindLanes,
    ) {
        let _span = crate::frame_profile::scope("rows", "refilter");
        source.search.matches(query, &mut self.matches);
        std::mem::swap(&mut self.previous, &mut self.indices);
        self.indices.clear();
        self.selected.resize(source.rows.len(), false);
        self.selected.fill(false);
        for (index, row) in source.rows.iter().enumerate() {
            if self.matches.contains(index) && included(index, row) {
                self.indices.push(index);
                self.selected[index] = true;
            }
        }
        let changed = self.identity != source.identity() || self.indices != self.previous;
        self.identity = source.identity();
        self.source = source;
        if changed {
            self.resolved.get_mut().take();
            self.generation = GENERATION.fetch_add(1, Ordering::Relaxed);
        }
        let order_span = crate::frame_profile::scope("rows", "order");
        let mut same_order = !changed && self.lane_order.len() == self.source.kinds.len();
        self.lane_order.resize(self.source.kinds.len(), 0);
        for (index, (kind, _)) in self.source.kinds.iter().enumerate() {
            let order = lanes.order(kind);
            same_order &= self.lane_order[index] == order;
            self.lane_order[index] = order;
        }
        self.preferred.resize(self.source.rows.len(), false);
        for &index in &self.indices {
            let value = preferred(index, &self.source.rows[index]);
            same_order &= self.preferred[index] == value;
            self.preferred[index] = value;
        }
        if same_order {
            self.health = self.source.health_of(self.indices.iter().copied());
            return;
        }
        self.order_generation = GENERATION.fetch_add(1, Ordering::Relaxed);
        self.alternate_order.get_mut().take();
        self.grouped_by_gitops = self
            .indices
            .iter()
            .any(|&index| self.source.keys[index].owner.is_some());
        // Name order is immutable; only the preferred partition and the order
        // of lanes can change.
        self.by_name.clear();
        let selected = &self.selected;
        self.by_name.extend(
            self.source
                .by_name
                .iter()
                .copied()
                .filter(|&index| selected[index]),
        );
        self.grouping.order(
            &order::Lanes {
                source: &self.source,
                grouped: self.grouped_by_gitops,
                owner_only: false,
                preferred: &self.preferred,
                lane_order: &self.lane_order,
            },
            &self.by_name,
            &mut self.order,
        );
        drop(order_span);
        self.health = self.source.health_of(self.indices.iter().copied());
    }
}

impl FromIterator<ResourceSummary> for Visible {
    fn from_iter<I: IntoIterator<Item = ResourceSummary>>(rows: I) -> Self {
        let source = Rc::new(PreparedRows::new(rows.into_iter().collect(), &[]));
        let kinds: Vec<_> = source.kinds.iter().map(|(kind, _)| kind.clone()).collect();
        let mut visible = Self::default();
        visible.refilter_with(
            source,
            KindFilter {
                kinds: &kinds,
                selected: |_: &str, _: Option<&str>| true,
            },
            "",
            |_, _, _| true,
            |_| false,
            &crate::preferences::KindLanes::default(),
        );
        visible
    }
}

pub struct Rows<'a> {
    rows: &'a [ResourceSummary],
    indices: std::slice::Iter<'a, usize>,
}

impl<'a> Iterator for Rows<'a> {
    type Item = &'a ResourceSummary;
    fn next(&mut self) -> Option<Self::Item> {
        self.indices.next().map(|&index| &self.rows[index])
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.indices.size_hint()
    }
}

impl ExactSizeIterator for Rows<'_> {}

impl<'a> IntoIterator for &'a Visible {
    type Item = &'a ResourceSummary;
    type IntoIter = Rows<'a>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}
