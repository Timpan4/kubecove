//! Fixture data of the areas that own their whole group of `Backend` methods.
use serde::Deserialize;

pub mod access_capacity;
pub mod container_files;
pub mod debug_containers;
#[allow(dead_code)] // Each test program uses a part of it.
pub mod external_metrics;
pub mod fleet;
#[allow(dead_code)] // Each test program uses a part of it.
pub mod manifest_projects;
pub mod plans;
pub mod resource_profiles;

/// `exportAreas` in `e2e/parity/visual/export-areas.ts`.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Areas {
    pub access_capacity: access_capacity::AccessCapacityFixture,
    pub container_files: container_files::ContainerFilesFixture,
    pub debug_containers: debug_containers::DebugContainersFixture,
    pub external_metrics: external_metrics::ExternalMetricsFixture,
    pub fleet: fleet::FleetFixture,
    pub manifest_projects: manifest_projects::ManifestProjectsFixture,
    pub plans: plans::PlansFixture,
    pub resource_profiles: resource_profiles::ResourceProfilesFixture,
}

macro_rules! fixture {
    () => {
        areas::access_capacity::fixture!();
        areas::container_files::fixture!();
        areas::debug_containers::fixture!();
        areas::external_metrics::fixture!();
        areas::fleet::fixture!();
        areas::manifest_projects::fixture!();
        areas::plans::fixture!();
        areas::resource_profiles::fixture!();
    };
}
pub(crate) use fixture;
