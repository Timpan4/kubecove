//! The drivers of the areas that own their whole group of steps.
use super::*;

#[path = "access_capacity.rs"]
mod access_capacity;
#[path = "external_metrics.rs"]
mod external_metrics;
#[path = "fleet.rs"]
mod fleet;
#[path = "navigation_areas.rs"]
mod navigation_areas;

pub(super) fn prepare(backend: &Fixture, step: &Value) {
    access_capacity::prepare(backend, step);
    external_metrics::prepare(backend, step);
    fleet::prepare(backend, step);
    resource_profile::prepare(backend, step);
}

pub(super) fn act(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) -> bool {
    access_capacity::act(window, cx, step)
        || external_metrics::act(window, cx, step)
        || fleet::act(window, cx, step)
        || navigation_areas::act(window, cx, step)
}

pub(super) fn finish(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) {
    navigation_areas::finish(window, cx, step);
}
