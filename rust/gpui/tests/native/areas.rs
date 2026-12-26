//! Tests of the areas that own their whole group of `Backend` methods.
#[path = "access_capacity.rs"]
pub(super) mod access_capacity;
#[path = "container_files.rs"]
pub(super) mod container_files;
#[path = "debug_containers.rs"]
pub(super) mod debug_containers;
#[path = "external_metrics.rs"]
pub(super) mod external_metrics;
#[path = "fleet.rs"]
pub(super) mod fleet;
#[path = "gitops_admin.rs"]
pub(super) mod gitops_admin;
#[path = "gitops_definitions.rs"]
pub(super) mod gitops_definitions;
#[path = "helm_operations.rs"]
pub(super) mod helm_operations;
#[path = "manifest_projects.rs"]
pub(super) mod manifest_projects;
#[path = "navigation_areas.rs"]
mod navigation_areas;
#[path = "plans.rs"]
pub(super) mod plans;
