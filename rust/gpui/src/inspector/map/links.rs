//! Which topology nodes join the map as links of a narrowed kind selection,
//! as `topologyLinkKinds` and `filterTopologyByTableRows` decide on the web.

use super::super::Inspector;
use crate::topology::Index;
use kubecove_lib::models::{ResourceSummary, ResourceTopology};

impl Inspector {
    /// Per `Index::variant_nodes`, whether that kind is outside the kind selection,
    /// when the selection leaves out a workspace default kind. The map then also
    /// keeps nodes one edge from a matching resource, so its edges still read.
    /// `None` keeps the map to matching resources and their owners.
    pub(super) fn map_links(
        &self,
        topology: &ResourceTopology,
        index: &Index,
    ) -> Option<Vec<bool>> {
        let narrowed = self.live.selected.is_some()
            || self.palette.kind.is_some()
            || self
                .base_kinds()
                .iter()
                .any(|kind| !self.kind_selected(kind));
        narrowed.then(|| {
            index
                .variant_nodes()
                .iter()
                .map(|&node| !self.kind_shows(&topology.nodes[node].summary))
                .collect()
        })
    }

    /// Whether the live kind, the palette's kind and the kind selection all let the
    /// kind of `summary` through.
    fn kind_shows(&self, summary: &ResourceSummary) -> bool {
        self.live.selected.as_ref().is_none_or(|kind| {
            summary.kind == kind.kind && summary.api_version.as_ref() == Some(&kind.api_version)
        }) && self.palette.kind.is_none_or(|kind| summary.kind == kind)
            && self.selected_kind(&summary.kind, summary.api_version.as_deref())
    }
}
