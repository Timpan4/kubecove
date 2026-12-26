pub mod address_secrets;
mod api_discovery;
pub mod builtin_kinds;
pub mod cancellation;
mod cluster_access;
mod contexts;
mod deployment_cap;
pub mod diagnostics;
#[cfg(feature = "test-support")]
pub mod discovery_fixture;
pub mod dynamic_projection;
pub mod field_path;
mod finite_read;
pub mod flux_catalog;
pub mod helpers;
pub mod identity;
pub mod kubeconfig;
mod kubeconfig_control;
pub mod kubecove_users;
pub mod list_projection;
pub mod live_store;
mod parallel_list;
pub mod plan;
pub mod printer_columns;
mod printer_path;
pub(crate) mod remote_clusters;
mod review_store;
pub mod secure_store;
mod shared_list;

pub use api_discovery::{DiscoveredResources, discover_resources};
pub use cancellation::{BackendCancellationRegistry, cancel_backend_requests};
pub use cluster_access::{
    ClientIntent, ClusterAccess, ConnectionFingerprint, REQUEST_READ_TIMEOUT,
};
#[cfg(feature = "test-support")]
pub use cluster_access::{FIXED_SOURCE_KEY, FixedClusterAccess};
pub use contexts::list_kube_contexts;
pub use deployment_cap::{CapAction, cap_refusal, read_only_cap, set_read_only_cap};
pub use diagnostics::{
    clear_backend_diagnostics, diagnostic_field, get_backend_cache_diagnostics,
    get_backend_diagnostics, record_backend_cancelled, record_backend_error,
    record_backend_success, set_backend_diagnostics_enabled,
};
pub use finite_read::FiniteRead;
pub use helpers::credential_mode::{enable_forwarded_bearer, enable_impersonation};
pub use helpers::{impersonation::impersonated_identity, session_scope::SessionScope};
pub use kubeconfig::{
    DEFAULT_KUBECONFIG_ENV_VAR, add_kubeconfig_paths, get_kubeconfig_sources,
    init_kubeconfig_settings_path, remove_kubeconfig_path, reorder_kubeconfig_paths,
    set_kubeconfig_env_var, set_show_kubeconfig_source_labels, settings_directory,
};
pub use live_store::{ClusterLiveStore, WatchOrigin};
pub use plan::{
    PlanReviewStore, PlanRunRegistry, get_plan_run, list_plan_runs, start_plan, stop_plan_run,
};
pub use remote_clusters::registered_cluster_id;
pub use review_store::{ReviewStore, ReviewedOperation};
pub use shared_list::ListClient;

/// The fewest resources worth handing to another thread.
pub const MIN_RESOURCES_PER_THREAD: usize = 128;
