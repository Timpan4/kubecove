pub mod client_cache;
pub(crate) mod client_cancellation;
pub(crate) mod credential_mode;
mod digest;
pub mod forwarded_bearer;
mod health;
pub mod http_activity;
pub(crate) mod impersonation;
mod metadata;
pub(crate) mod read_stall;
mod serialization;
pub mod session_scope;
mod stateful_set;
pub use stateful_set::StatefulSetTarget;
mod time;
mod validation;
pub mod write_outcome;
mod yaml_limit;
pub use digest::sha256_hex;
pub use validation::{validate_api_resource, validate_namespace, validate_path_segment};
pub use yaml_limit::{YamlBudget, YamlReadError, check_yaml, parse_yaml};

pub use health::{
    Readiness, SharedAssessments, assess_kubernetes_health, kubernetes_assessment,
    kubernetes_health, legacy_resource_health, pod_restarts,
};
pub use metadata::{
    FluxOwnershipIndex, GitOpsClaim, argo_app_name, base_resource_summary,
    base_resource_summary_from, enrich_resource_summaries_with_flux_inventory,
    extract_git_ops_owner, extract_helm_release, extract_owner_ref, extract_owner_ref_summary,
    fetch_flux_ownership_index, filter_flux_ownership_index, flux_operator_owner, git_ops_claims,
    is_ownership_key, parse_inventory_id, read_flux_ownership_index,
};
#[cfg(feature = "bench-support")]
pub use metadata::{
    MAX_FLUX_INVENTORY_ENTRIES, MAX_FLUX_OWNER_OBJECTS, flux_ownership_index_from_fetched_objects,
};
pub use serialization::{
    fetch_and_serialize, fetch_and_serialize_cluster, fetch_and_serialize_cluster_with_encoding,
    fetch_and_serialize_with_encoding, fetch_cluster_resource, fetch_resource,
    normalize_k8s_yaml_value, redact_secret, redact_secret_metadata, resource_json_value,
    serialize_json_value_document, serialize_resource_document, serialize_resource_value,
};
pub use time::{
    k8s_creation_timestamp_to_rfc3339, k8s_timestamp_to_datetime, resource_age, resource_age_at,
};

use crate::models::{AppError, AppErrorKind};
use credential_mode::{CredentialMode, credential_mode, impersonation_context};
use kube::api::ListParams;

/// Replaces or hardens the kubeconfig's credentials for the server's per-user modes.
pub(crate) fn apply_credential_mode(
    config: &mut kube::Config,
    cluster_context: &str,
) -> Result<(), AppError> {
    apply_credential_mode_for(credential_mode(), config, cluster_context)
}

pub(crate) fn apply_credential_mode_for(
    mode: CredentialMode,
    config: &mut kube::Config,
    cluster_context: &str,
) -> Result<(), AppError> {
    match mode {
        CredentialMode::Kubeconfig => Ok(()),
        CredentialMode::ForwardedBearer => {
            forwarded_bearer::configure_forwarding(config);
            Ok(())
        }
        CredentialMode::Impersonation => {
            if impersonation_context().is_some_and(|home| home != cluster_context) {
                return Err(AppError::new(
                    "this cluster is not registered with this KubeCove server",
                    AppErrorKind::Forbidden,
                ));
            }
            impersonation::configure_server_account(config)
        }
    }
}

pub fn list_params() -> ListParams {
    ListParams::default()
}
