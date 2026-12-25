//! Fixture data of the areas that own their whole group of `Backend` methods.
use serde::Deserialize;

pub mod access_capacity;
#[allow(dead_code)] // Each test program uses a part of it.
pub mod external_metrics;
pub mod fleet;
pub mod resource_profiles;

/// `exportAreas` in `e2e/parity/visual/export-areas.ts`.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Areas {
    pub access_capacity: access_capacity::AccessCapacityFixture,
    pub external_metrics: external_metrics::ExternalMetricsFixture,
    pub fleet: fleet::FleetFixture,
    pub resource_profiles: resource_profiles::ResourceProfilesFixture,
}

macro_rules! fixture {
    () => {
        areas::access_capacity::fixture!();
        areas::external_metrics::fixture!();
        areas::fleet::fixture!();
        areas::resource_profiles::fixture!();
    };
}
pub(crate) use fixture;
