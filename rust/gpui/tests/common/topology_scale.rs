//! The scale phases and the denied namespaces of the topology groups, as
//! `tauri-dev-mock-shell.ts` scripts them on the web.

use super::*;
use kubecove_gpui::backend::{FailedList, INSPECTION_KINDS};
use kubecove_lib::models;
use std::sync::{Arc, OnceLock};

#[path = "../../../test-fixtures/topology_scale.rs"]
#[allow(dead_code, reason = "Each test target uses its own part")]
pub mod fixture;

/// The scale graph, built once per process.
pub fn graph() -> Arc<ResourceTopology> {
    static GRAPH: OnceLock<Arc<ResourceTopology>> = OnceLock::new();
    GRAPH
        .get_or_init(|| Arc::new(fixture::scale_topology("mock-dev", fixture::WORKLOADS)))
        .clone()
}

/// The namespace whose lists `phase` refuses for a read of `namespaces`.
pub(super) fn denied_namespace(phase: &str, namespaces: &[String]) -> Option<&'static str> {
    match phase {
        "payments-lists-forbidden" if namespaces.iter().any(|name| name == "payments") => {
            Some("payments")
        }
        "topology-scale-denied" => Some(fixture::DENIED_NAMESPACE),
        _ => None,
    }
}

pub(super) fn is_refused(denied: Option<&str>, kind: &str, namespace: Option<&str>) -> bool {
    denied.is_some() && denied == namespace && INSPECTION_KINDS.contains(&kind)
}

/// One refused list for each kind that both clients always read.
pub(super) fn refused_lists(denied: Option<&str>) -> Vec<FailedList> {
    let Some(namespace) = denied else {
        return Vec::new();
    };
    INSPECTION_KINDS
        .iter()
        .map(|kind| FailedList {
            kind: (*kind).to_owned(),
            namespace: Some(namespace.to_owned()),
            denied: true,
        })
        .collect()
}

impl Fixture {
    /// The scale graph while a scale phase replaces the fixture's own.
    pub(super) fn scale_graph(&self) -> Option<Arc<ResourceTopology>> {
        let phase = self.shell_read_phase.lock().unwrap();
        matches!(&**phase, "topology-scale" | "topology-scale-denied").then(graph)
    }
}
