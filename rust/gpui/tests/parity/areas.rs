//! The drivers of the areas that own their whole group of steps.
use super::*;

#[path = "access_capacity.rs"]
mod access_capacity;
#[path = "container_files.rs"]
mod container_files;
#[path = "debug_containers.rs"]
mod debug_containers;
#[path = "external_metrics.rs"]
mod external_metrics;
#[path = "fleet.rs"]
mod fleet;
#[path = "gitops_admin.rs"]
mod gitops_admin;
#[path = "gitops_definitions.rs"]
mod gitops_definitions;
#[path = "helm_operations.rs"]
mod helm_operations;
#[path = "manifest_projects.rs"]
mod manifest_projects;
#[path = "navigation_areas.rs"]
mod navigation_areas;
#[path = "plans.rs"]
mod plans;

pub(super) fn prepare(backend: &Fixture, step: &Value) {
    access_capacity::prepare(backend, step);
    container_files::prepare(backend, step);
    debug_containers::prepare(backend, step);
    external_metrics::prepare(backend, step);
    fleet::prepare(backend, step);
    gitops_admin::prepare(backend, step);
    gitops_definitions::prepare(backend, step);
    helm_operations::prepare(backend, step);
    manifest_projects::prepare(backend, step);
    plans::prepare(backend, step);
    resource_profile::prepare(backend, step);
}

/// Whether the step expects something that the client reads on its own clock.
pub(super) fn follows_run(step: &Value) -> bool {
    plans::follows_run(step)
}

pub(super) fn act(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) -> bool {
    access_capacity::act(window, cx, step)
        || container_files::act(window, cx, step)
        || debug_containers::act(window, cx, step)
        || external_metrics::act(window, cx, step)
        || fleet::act(window, cx, step)
        || gitops_admin::act(window, cx, step)
        || gitops_definitions::act(window, cx, step)
        || helm_operations::act(window, cx, step)
        || manifest_projects::act(window, cx, step)
        || navigation_areas::act(window, cx, step)
        || plans::act(window, cx, step)
}

pub(super) fn finish(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) {
    manifest_projects::finish(window, cx, step);
    helm_operations::finish(window, cx, step);
    navigation_areas::finish(window, cx, step);
    gitops_admin::finish(window, cx, step);
    gitops_definitions::finish(window, cx, step);
    plans::finish(window, step);
}
