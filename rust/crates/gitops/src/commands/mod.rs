mod admin;
pub mod argo;
mod controllers;
mod definitions;
pub mod delivery;
pub mod flux;
mod gitops_crd;
pub mod helm;
mod json;
mod recovery;

pub(crate) use kubecove_kube::commands::{
    BackendCancellationRegistry, ClusterAccess, ConnectionFingerprint, FiniteRead,
    diagnostic_field, helpers,
};
#[cfg(test)]
pub(crate) use kubecove_kube::commands::{FIXED_SOURCE_KEY, FixedClusterAccess};
pub(crate) use kubecove_live::commands::sessions;

pub use admin::{
    export_flux_administration, get_argo_admin_inventory, get_flux_admin_inventory,
    get_gitops_shared_failures, preview_gitops_administration,
};
pub use argo::argocd_applications_from;
pub use argo::{
    ArgoConnectionStore, connect_argo_server, detect_argocd, disconnect_argo_server,
    discover_argo_servers, forget_argo_credential, get_argo_application_inspector,
    get_argo_connection_status, get_argo_resource_comparison, get_argocd_application_details,
    get_argocd_appproject_details, get_argocd_appset_details, list_argocd_applications,
    list_argocd_appprojects, list_argocd_appsets, preflight_argo_operation,
    preview_argo_tunnel_target, run_argo_operation,
};
pub use argo::{
    CredentialStoreDescription, active_credential_store_description,
    initialize_server_credential_store,
};
pub use controllers::get_gitops_controller_health;
pub use definitions::{
    get_gitops_definition, list_gitops_definition_templates, preview_gitops_definition,
    review_gitops_definition,
};
pub use delivery::{get_delivery_trace, get_flux_automation_trace, get_source_consumers};
pub use flux::{
    FluxOperationReviewStore, detect_flux, execute_flux_operation, get_flux_operation_state,
    get_flux_resource_details, list_flux_resources, preview_flux_operation,
};
pub use helm::{
    HelmChartStore, HelmOperationReviewStore, HelmRunRegistry, approve_helm_chart_source,
    fetch_helm_chart, get_helm_operation_run, get_helm_operation_state, list_helm_chart_sources,
    list_helm_chart_versions, list_helm_operation_runs, load_helm_chart_file,
    preview_helm_operation, remove_helm_chart_source, search_helm_charts, start_helm_operation,
    stop_helm_operation_run,
};
pub use helm::{
    get_helm_release_details, get_helm_release_reconciliation, helm_release_details_from,
    helm_release_from, helm_release_reconciliation_from, helm_releases_from, list_helm_releases,
};
pub use recovery::{get_recovery_report, get_recovery_snapshot};
