//! The map's view of the shown graph, rebuilt only when an input that decides
//! it changed.

use super::groups::Drawn;
use super::{Inspector, TopologyLoad};
use crate::model::SelectionIdentity;
use crate::topology::{self, Index};
use kubecove_lib::models::{ResourceSummary, ResourceTopology};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

/// The layout of the shown graph's index. A new index clears it.
pub(super) struct PreparedMap {
    rows: u64,
    /// The "Hide historical ReplicaSets" toggle the layout was filtered with.
    hide_historical: bool,
    drawn: Drawn,
    links: Option<Vec<bool>>,
    source: topology::Source,
    data: Rc<topology::Prepared>,
}

/// Every input to the derived view is compared before reusing it.
pub(super) struct ViewInputs {
    full: bool,
    expanded: HashSet<String>,
    network: bool,
    data: Rc<topology::Prepared>,
    selected: Option<SelectionIdentity>,
}

impl ViewInputs {
    fn matches(
        &self,
        data: &Rc<topology::Prepared>,
        selected: Option<&ResourceSummary>,
        full: bool,
        expanded: &HashSet<String>,
        network: bool,
    ) -> bool {
        Rc::ptr_eq(&self.data, data)
            && self.full == full
            && self.expanded == *expanded
            && self.network == network
            && match (&self.selected, selected) {
                (None, None) => true,
                (Some(identity), Some(resource)) => identity.matches(resource),
                _ => false,
            }
    }
}

impl Inspector {
    pub(in crate::inspector) fn rebuild_map(&mut self) {
        let links_stale = std::mem::take(&mut self.map.links_stale);
        // The same changes that can move a link can move a count.
        self.sync_groups(links_stale);
        let view = match (&self.map.topology, &self.map.index) {
            (TopologyLoad::Ready(topology), Some(index)) => {
                let _span = crate::frame_profile::scope("map", "prepare_view");
                let data = self.prepared_map(topology, index, links_stale);
                Some(self.derived_view(topology, &data))
            }
            _ => None,
        };

        if view.is_none() {
            self.map.built.take();
            self.map.unselected_built.take();
            self.map.prepared.take();
        }
        self.map.cache = view;
    }

    fn prepared_map(
        &self,
        topology: &ResourceTopology,
        index: &Arc<Index>,
        links_stale: bool,
    ) -> Rc<topology::Prepared> {
        let mut slot = self.map.prepared.borrow_mut();
        if let Some(prepared) = slot.as_mut() {
            self.update_prepared_map(prepared, topology, index, links_stale);
            return prepared.data.clone();
        }

        let prepared = self.new_prepared_map(topology, index);
        let data = prepared.data.clone();
        *slot = Some(prepared);
        data
    }

    fn new_prepared_map(&self, topology: &ResourceTopology, index: &Arc<Index>) -> PreparedMap {
        let hide_historical = self.filters.hide_historical_replicasets;
        let links = self.map_links(topology, index);
        let mut source = topology::Source::join(index.clone(), topology, self.map_rows());
        let drawn = self.drawn(index);
        source.set_branch(drawn.mask(index));
        let data = topology::prepare(
            topology,
            self.map_rows(),
            &source,
            links.as_deref(),
            hide_historical,
        );

        PreparedMap {
            rows: self.map_rows().generation(),
            hide_historical,
            drawn,
            links,
            source,
            data: Rc::new(data),
        }
    }

    fn update_prepared_map(
        &self,
        prepared: &mut PreparedMap,
        topology: &ResourceTopology,
        index: &Index,
        links_stale: bool,
    ) {
        let rows = self.map_rows().generation();
        let hide_historical = self.filters.hide_historical_replicasets;
        let joined = prepared.source.matches(self.map_rows());
        let drawn = self.drawn(index);
        let same_filter = joined
            && prepared.rows == rows
            && prepared.hide_historical == hide_historical
            && prepared.drawn == drawn;
        if same_filter && !links_stale {
            return;
        }

        // The link mask follows the kind selection, so it is recomputed only
        // when the rows, the graph, the toggle or the selection change, not every frame.
        let links = self.map_links(topology, index);
        if same_filter && prepared.links == links {
            return;
        }

        if !joined {
            prepared.source.rejoin(topology, self.map_rows());
        }
        if prepared.drawn != drawn {
            prepared.source.set_branch(drawn.mask(index));
            prepared.drawn = drawn;
        }
        let changed = topology::prepare_changed(
            topology,
            self.map_rows(),
            &prepared.source,
            links.as_deref(),
            hide_historical,
            &prepared.data,
        );
        if let Some(data) = changed {
            prepared.data = Rc::new(data);
        }
        prepared.rows = rows;
        prepared.links = links;
        prepared.hide_historical = hide_historical;
    }

    fn derived_view(
        &self,
        topology: &ResourceTopology,
        data: &Rc<topology::Prepared>,
    ) -> Rc<topology::View> {
        let selected = self.detail.resource();
        let full = selected.is_some() && self.persisted.preferences.show_full_topology_on_selection;

        // Selection changes preserve the full graph for closing the detail pane.
        let cache = if selected.is_none() {
            &self.map.unselected_built
        } else {
            &self.map.built
        };
        let mut built = cache.borrow_mut();
        if let Some((inputs, view)) = &*built
            && inputs.matches(data, selected, full, &self.map.expanded, self.map.network)
        {
            return view.clone();
        }

        let view = Rc::new(topology::view(
            topology,
            data,
            selected,
            &self.map.expanded,
            self.map.network,
            full,
        ));
        let inputs = ViewInputs {
            full,
            expanded: self.map.expanded.clone(),
            network: self.map.network,
            data: data.clone(),
            selected: selected.map(SelectionIdentity::from),
        };
        *built = Some((inputs, view.clone()));
        view
    }
}
