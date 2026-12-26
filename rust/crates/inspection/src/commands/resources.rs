mod apply;
mod budget_inventory;
#[cfg(test)]
mod budget_inventory_tests;
#[cfg(test)]
mod builtin_kind_read_tests;
mod builtin_summary;
#[cfg(feature = "bench-support")]
pub use builtin_summary::{BuiltinSummary, KindStatus, builtin_summary, metadata_summary};
mod compare;
mod details;
mod dynamic;
mod gateway;
mod ingress_status;
mod kubeconform;
mod printer;
mod request_path;
pub use request_path::get_request_path;
mod revisions;
mod scope;
mod stateful_revisions;
pub use stateful_revisions::list_stateful_set_revisions;
mod storage_diagnosis;
pub use storage_diagnosis::get_storage_diagnosis;
mod summary;
mod summary_cluster;
mod summary_core;
mod summary_projection;
#[cfg(feature = "bench-support")]
pub use summary_projection::{decode_pod_list_summaries, decode_summary_projection};
mod summary_watch;
pub use summary_watch::watched_resource_summary;
mod summary_workloads;
pub(crate) mod topology;
#[cfg(feature = "bench-support")]
pub use topology::{TopologyInputResource, build_resource_topology};
mod topology_collection;
mod topology_dynamic;
mod topology_network;
mod topology_reader;
mod topology_references;
#[cfg(test)]
mod topology_references_tests;
mod topology_rows;
#[cfg(test)]
mod topology_tests;
pub(crate) mod workload_diagnosis;
mod yaml;

pub use apply::linting::lint_kubernetes_yaml;
#[cfg(feature = "bench-support")]
pub use apply::linting::lint_kubernetes_yaml_request;
#[cfg(feature = "bench-support")]
pub use apply::validation::validate_yaml_apply;
pub use apply::{apply_yaml, prepare_yaml_apply};
pub use compare::get_resource_compare_side;
pub use details::{
    PreparedResourceDetails, get_resource_details, resource_details_document_from,
    resource_details_from,
};
#[cfg(feature = "bench-support")]
pub use details::{details_from_fetched, secret_details_from_fetched};
pub(crate) use dynamic::api_resource_from_discovered;
#[cfg(feature = "bench-support")]
pub use dynamic::dynamic_resource_summaries_at;
#[cfg(feature = "bench-support")]
pub use dynamic::serialize_dynamic_resource_document;
#[cfg(feature = "bench-support")]
pub use dynamic::{dynamic_details_from_fetched, dynamic_resource_details_from_object};
pub use dynamic::{
    dynamic_resource_details_document_from, dynamic_resource_details_from,
    dynamic_resources_summary_with_labels_from, get_dynamic_resource_details,
    list_dynamic_resource_snapshot, list_dynamic_resources,
};
pub use gateway::get_gateway_inspection;
#[cfg(feature = "bench-support")]
pub use kubeconform::collect_kubeconform_bytes;
#[cfg(feature = "bench-support")]
pub use revisions::deployment_revisions_from_replica_sets;
pub use revisions::{deployment_revisions_from, list_deployment_revisions};
#[cfg(feature = "bench-support")]
pub use scope::resource_scope_fetch_plan;
#[cfg(feature = "bench-support")]
pub use scope::resource_scope_post_fetch;
pub use scope::{
    ResourceScopeResponse, list_resource_scope, resource_scope_from, resource_scope_shared_from,
};
#[cfg(feature = "bench-support")]
pub use scope::{benchmark_shared_scope_response, encode_shared_scope_rows};
pub use summary::{
    list_resource_snapshot, list_resources, resources_summary_from,
    resources_summary_with_labels_from,
};
pub use topology::{list_resource_topology, resource_topology_from};
#[cfg(feature = "bench-support")]
pub use topology_collection::network_topology_from_objects_at;
#[cfg(feature = "bench-support")]
pub use topology_collection::topology_inputs_with_flux_ownership;
#[cfg(feature = "bench-support")]
pub use topology_collection::{builtin_input, builtin_inputs, pod_input};
#[cfg(feature = "bench-support")]
pub use topology_dynamic::dynamic_topology_input_at;
pub use workload_diagnosis::get_workload_diagnosis;
#[cfg(feature = "bench-support")]
pub use yaml::serialize_secret_resource_document;
pub use yaml::{get_resource_yaml, resource_yaml_from, reveal_secret_data_value};
