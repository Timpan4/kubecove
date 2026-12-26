mod access_explanation;
pub mod account;
mod capacity_chain;
mod debug_containers;
pub mod discovery;
mod event_projection;
pub mod events;
mod external_metrics;
mod fleet;
pub mod incidents;
pub mod manifest_projects;
pub mod metrics;
mod my_workspaces;
pub mod namespaces;
mod operations;
mod plan_targets;
pub mod profiles;
mod quantity;
pub mod rbac;
mod rbac_review;
mod resource_actions;
pub mod resources;
mod rollout_diagnosis;

// Reuse the topology list fan-out budget across inspection commands and the
// native client's scope reads.
pub const MAX_LIST_CONCURRENCY: usize = 16;

pub(crate) use kubecove_kube::commands::{
    BackendCancellationRegistry, ClusterAccess, ClusterLiveStore, ConnectionFingerprint,
    FiniteRead, ListClient, MIN_RESOURCES_PER_THREAD, ReviewStore, ReviewedOperation,
    builtin_kinds, diagnostic_field, helpers,
};
#[cfg(test)]
pub(crate) use kubecove_kube::commands::{ClientIntent, FIXED_SOURCE_KEY, FixedClusterAccess};

pub use access_explanation::get_access_explanation;
pub use account::{
    AccountFacts, AccountProvider, AccountStore, UsersLocation, WaitingSignIn, WorkspaceOwner,
    get_my_account, list_kubecove_users, update_kubecove_user,
};
pub use capacity_chain::get_capacity_chain;
pub use debug_containers::{
    DebugContainerReviewStore, execute_debug_container, get_debug_container_state,
    get_debug_container_status, preview_debug_container,
};
pub use discovery::{list_present_custom_resource_kinds, list_resource_kinds, resource_kinds_from};
pub use events::{list_resource_events, list_workspace_events, resource_events_from};
pub use external_metrics::{
    ExternalProviderStore, check_external_provider, get_cost_allocation, get_metric_history,
    list_external_providers, remove_external_provider, save_external_provider,
};
pub use fleet::{get_fleet_api_compatibility, get_fleet_context};
pub use incidents::{incident_cockpit_from, list_incident_cockpit};
pub use manifest_projects::{
    compare_manifest_entries, compare_manifest_with_live, inspect_manifest_project,
    read_manifest_project, resolve_manifest_owner,
};
pub use metrics::{list_resource_metrics, resource_metrics_from};
pub use my_workspaces::{delete_my_workspace, list_my_workspaces, save_my_workspace};
pub use namespaces::{list_namespaces, namespaces_summary_from};
pub use plan_targets::preview_plan;
pub use profiles::{get_resource_profile, list_resource_profiles, preview_resource_profile};
pub use rbac::{list_rbac_inspection, rbac_inspection_from};
pub use rbac_review::{review_rbac_access, review_rbac_access_from};
pub use resource_actions::{
    ResourceActionReviewStore, execute_resource_action, get_resource_action_state,
    preview_resource_action,
};
pub use resources::{
    apply_yaml, deployment_revisions_from, dynamic_resource_details_from,
    dynamic_resources_summary_with_labels_from, get_dynamic_resource_details,
    get_gateway_inspection, get_request_path, get_resource_compare_side, get_resource_details,
    get_resource_yaml, get_storage_diagnosis, get_workload_diagnosis, lint_kubernetes_yaml,
    list_deployment_revisions, list_dynamic_resource_snapshot, list_dynamic_resources,
    list_resource_scope, list_resource_snapshot, list_resource_topology, list_resources,
    list_stateful_set_revisions, prepare_yaml_apply, resource_details_from, resource_scope_from,
    resource_topology_from, resource_yaml_from, resources_summary_from,
    resources_summary_with_labels_from, reveal_secret_data_value, watched_resource_summary,
};
pub use rollout_diagnosis::{get_rollout_diagnosis, rollout_diagnosis_from};
