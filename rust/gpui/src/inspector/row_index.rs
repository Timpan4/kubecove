//! Resource data is projected once per read. Queries reuse flat index buffers.

use super::resource_filters::HealthFilter;
use super::{Inspector, Page};
use crate::model::{KindFilter, PreparedRows, RowsChange, RowsId};
use crate::resource_query::Query;
use gpui_kit::Context;
use kubecove_lib::models::ResourceSummary;
use std::rc::Rc;
use std::time::Duration;

/// How often an age filter checks the rows again without a new read.
const AGE_TICK: Duration = Duration::from_secs(15);

type Revision = (RowsId, u64);

struct Snapshot {
    scope: Revision,
    cluster: Revision,
    contexts: Vec<String>,
    data: Rc<PreparedRows>,
}

#[derive(Clone, Copy)]
pub(super) enum PatchSource {
    Scope,
    Cluster,
}

#[derive(Default)]
pub(super) struct RowIndex {
    combined: Option<Snapshot>,
    eligibility: Option<Eligibility>,
}

impl RowIndex {
    pub(super) fn invalidate(&mut self) {
        *self = Self::default();
    }

    /// Per source row, whether it was read for the shown scope, whatever the filters keep.
    pub(super) fn in_scope(&self) -> &[bool] {
        self.eligibility
            .as_ref()
            .map_or(&[], |eligibility| &eligibility.in_scope)
    }

    pub(super) fn invalidate_filters(&mut self) {
        self.eligibility = None;
    }

    fn source(
        &mut self,
        scope: &Rc<PreparedRows>,
        cluster: Option<&PreparedRows>,
        contexts: &[String],
    ) -> Rc<PreparedRows> {
        let _profile = crate::frame_profile::scope("rows", "source");
        let Some(cluster) = cluster.filter(|rows| !rows.is_empty()) else {
            self.combined = None;
            return scope.clone();
        };
        let versions = (scope.revision(), cluster.revision());
        if let Some(snapshot) = &self.combined
            && (snapshot.scope, snapshot.cluster) == versions
            && snapshot.contexts == contexts
        {
            return snapshot.data.clone();
        }
        // Both sources already have their inherited owners. Their indices in
        // the combined view are unchanged until either source rebuilds.
        let mut rows = Vec::with_capacity(scope.len() + cluster.len());
        rows.extend_from_slice(scope);
        rows.extend_from_slice(cluster);
        let data = Rc::new(PreparedRows::new(rows, contexts));
        self.combined = Some(Snapshot {
            scope: versions.0,
            cluster: versions.1,
            contexts: contexts.to_vec(),
            data: data.clone(),
        });
        data
    }

    pub(super) fn apply_patch(
        &mut self,
        target: PatchSource,
        change: &RowsChange,
        scope: &PreparedRows,
        cluster: &PreparedRows,
    ) {
        let RowsChange::Updated(indices) = change else {
            self.combined = None;
            return;
        };
        if indices.is_empty() {
            return;
        }
        let Some(snapshot) = &mut self.combined else {
            return;
        };
        let (source, offset, cached, other_matches) = match target {
            PatchSource::Scope => (
                scope,
                0,
                &mut snapshot.scope,
                snapshot.cluster == cluster.revision(),
            ),
            PatchSource::Cluster => (
                cluster,
                scope.len(),
                &mut snapshot.cluster,
                snapshot.scope == scope.revision(),
            ),
        };
        let next = source.revision();
        if !other_matches || cached.0 != next.0 || cached.1.checked_add(1) != Some(next.1) {
            return;
        }
        Rc::get_mut(&mut snapshot.data)
            .expect("visible source released before patching")
            .update_from(source, offset, indices);
        *cached = next;
    }
}

struct Eligibility {
    source: RowsId,
    page: Page,
    palette_kind: Option<&'static str>,
    application_scope: bool,
    in_scope: Vec<bool>,
    /// Scope and owner filtering are independent of the search text and health.
    included: Vec<bool>,
    preferred: Vec<bool>,
}

impl Eligibility {
    fn matches(&self, inspector: &Inspector, source: &PreparedRows) -> bool {
        self.source == source.identity()
            && self.page == inspector.page
            && self.palette_kind == inspector.palette.kind
            && self.application_scope == inspector.application_workspace_name().is_some()
    }

    fn prepare(inspector: &Inspector, source: &PreparedRows) -> (Self, Vec<(String, String)>) {
        let kinds = inspector.scope_kinds();
        let contexts = inspector.context_selection();
        let mut allowed = Vec::new();
        source.fill_kind_mask(
            &KindFilter {
                kinds: &kinds,
                selected: |kind: &str, api: Option<&str>| inspector.selected_kind(kind, api),
            },
            &mut allowed,
        );
        // Keep the choices from all rows in scope, before search, owner and health filters.
        let mut first_row = vec![usize::MAX; source.owner_count()];
        let mut scoped = Vec::with_capacity(source.len());
        let mut included = Vec::with_capacity(source.len());
        let mut preferred = Vec::with_capacity(source.len());
        for (index, (row, key)) in source.keyed_rows().enumerate() {
            let in_scope = allowed[key.variant]
                && inspector.row_scope_visible(row)
                && contexts.as_ref().is_none_or(|c| c.contains(&row.cluster))
                && inspector.filters.in_namespace(row);
            scoped.push(in_scope);
            let owner = key.owner_index();
            if let Some(owner) = owner.filter(|_| in_scope) {
                first_row[owner] = first_row[owner].min(index);
            }
            let included_row = in_scope
                && inspector
                    .filters
                    .in_owner(owner.map(|owner| source.owner_at(owner).0));
            included.push(included_row);
            preferred.push(included_row && inspector.application_manages(row));
        }
        // Owners sharing a key take the label of their first row in scope.
        let mut by_key: Vec<Option<(usize, usize)>> = vec![None; source.owner_key_count()];
        for (owner, row) in first_row.into_iter().enumerate() {
            let slot = &mut by_key[source.owner_key_id(owner)];
            if row != usize::MAX && slot.is_none_or(|(first, _)| row < first) {
                *slot = Some((row, owner));
            }
        }
        let mut listed: Vec<_> = by_key
            .into_iter()
            .flatten()
            .map(|(_, owner)| owner)
            .collect();
        listed.sort_unstable_by_key(|&owner| source.owner_rank(owner));
        let owners = listed
            .into_iter()
            .map(|owner| {
                let (key, label) = source.owner_at(owner);
                (key.to_owned(), label.to_owned())
            })
            .collect();
        (
            Self {
                source: source.identity(),
                page: inspector.page,
                palette_kind: inspector.palette.kind,
                application_scope: inspector.application_workspace_name().is_some(),
                in_scope: scoped,
                included,
                preferred,
            },
            owners,
        )
    }
}

impl Inspector {
    pub(super) fn filter_rows(&mut self, cx: &mut Context<Self>) {
        let _profile = crate::frame_profile::scope("rows", "filter");
        let query = Query::parse(&self.search.read(cx).value());
        let text = query.text.to_lowercase();
        let now = chrono::Utc::now();
        let cluster = self.wants_cluster_rows().then_some(&self.cluster.rows);
        let source = self.row_index.source(
            self.observation.rows(),
            cluster,
            self.observation.contexts(),
        );
        if self
            .row_index
            .eligibility
            .as_ref()
            .is_none_or(|cached| !cached.matches(self, &source))
        {
            let (eligibility, owners) = Eligibility::prepare(self, &source);
            self.row_index.eligibility = Some(eligibility);
            self.filters.owners = owners;
        }
        let group = self.table_group_rows(&source);
        let base = group.is_some().then(|| self.map.groups.take_base());
        let eligibility = self
            .row_index
            .eligibility
            .as_ref()
            .expect("scope eligibility prepared");
        let health = self.filters.health;
        let kept = |index: usize, row: &ResourceSummary| {
            eligibility.included[index] && health.matches(row) && query.matches(row, now)
        };
        let in_group = |index: usize| group.as_ref().is_none_or(|rows| rows[index]);
        let lanes = &self.persisted.preferences.resource_kind_lanes;
        self.visible.refilter_prepared(
            source.clone(),
            &text,
            |index, row| in_group(index) && kept(index, row),
            |index, _| eligibility.preferred[index],
            lanes,
        );
        // The map and its counts keep every group.
        let base = base.map(|mut base| {
            base.refilter_prepared(source.clone(), &text, kept, |_, _| false, lanes);
            base
        });
        self.map.groups.set_base(base);
        let _profile = crate::frame_profile::scope("rows", "summary");
        // Without a health filter the refilter has already summarized these rows.
        self.filters.summary = if health == HealthFilter::All {
            self.visible.health()
        } else {
            let matches = self.visible.search_matches();
            source.health_of((0..source.len()).filter(|&index| {
                eligibility.included[index]
                    && in_group(index)
                    && matches.contains(index)
                    && query.matches(&source[index], now)
            }))
        };
        self.filters.age_tick = query.filters_age().then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(AGE_TICK).await;
                let _ = this.update(cx, |this, cx| this.filter_search(cx));
            })
        });
        self.filters.query = query;
        let included = std::mem::take(&mut self.row_index.eligibility);
        if let Some(eligibility) = &included {
            let rows = source.iter().zip(&eligibility.included);
            self.check_view_sort(rows.filter_map(|(row, included)| included.then_some(row)));
        }
        self.row_index.eligibility = included;
        cx.notify();
    }
}
