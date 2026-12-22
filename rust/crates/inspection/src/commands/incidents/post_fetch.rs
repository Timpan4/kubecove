use super::{incident_cockpit_summary_from_parts, recent_warning_events};
use crate::commands::incidents::restarts::restart_evidence_from_pods;
use crate::models::{IncidentCockpitSummary, ResourceListRequest, ResourceSummary};
use chrono::{DateTime, Utc};
use k8s_openapi::api::core::v1::{Event, Pod};
use std::collections::BTreeMap;

pub fn incident_cockpit_post_fetch(
    cluster_context: String,
    requests: Vec<ResourceListRequest>,
    resources: Vec<ResourceSummary>,
    warning_events: Vec<Event>,
    restarted_pods: Vec<(Vec<ResourceSummary>, Vec<Pod>)>,
    warnings: Vec<String>,
    generated_at: DateTime<Utc>,
) -> IncidentCockpitSummary {
    let mut restart_evidence = BTreeMap::new();
    for (resources, pods) in restarted_pods {
        restart_evidence_from_pods(&resources, pods, &mut restart_evidence);
    }
    let warning_events = recent_warning_events(&warning_events, generated_at);
    incident_cockpit_summary_from_parts(
        cluster_context,
        requests,
        resources,
        warning_events,
        restart_evidence,
        warnings,
        generated_at,
    )
}
