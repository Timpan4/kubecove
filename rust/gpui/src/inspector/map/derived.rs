//! The map's view of the shown graph, rebuilt only when an input that decides
//! it changed.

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
        let rows = self.visible.generation();
        let hide_historical = self.filters.hide_historical_replicasets;
        let mut slot = self.map.prepared.borrow_mut();
        if let Some(prepared) = slot.as_mut() {
            let joined = prepared.source.matches(&self.visible);
            let current =
                joined && prepared.rows == rows && prepared.hide_historical == hide_historical;
            if current && !links_stale {
                return prepared.data.clone();
            }
            // The link mask follows the kind selection, so it is recomputed only
            // when the rows, the graph, the toggle or the selection change, not every frame.
            let links = self.map_links(topology, index);
            if current && prepared.links == links {
                return prepared.data.clone();
            }
            if !joined {
                prepared.source.rejoin(topology, &self.visible);
            }
            let changed = topology::prepare_changed(
                topology,
                &self.visible,
                &prepared.source,
                links.as_deref(),
                hide_historical,
                Some(prepared.data.as_ref()),
            );
            if let Some(data) = changed {
                prepared.data = Rc::new(data);
            }
            prepared.rows = rows;
            prepared.links = links;
            prepared.hide_historical = hide_historical;
            return prepared.data.clone();
        }
        let links = self.map_links(topology, index);
        let source = topology::Source::join(index.clone(), topology, &self.visible);
        let data = Rc::new(
            topology::prepare_changed(
                topology,
                &self.visible,
                &source,
                links.as_deref(),
                hide_historical,
                None,
            )
            .expect("no previous layout to keep"),
        );
        *slot = Some(PreparedMap {
            rows,
            hide_historical,
            links,
            source,
            data: data.clone(),
        });
        data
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
