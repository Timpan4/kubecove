mod actions;
mod argo_app;
pub mod assets;
#[cfg(feature = "e2e")]
pub mod automation;
pub mod backend;
mod collate;
pub mod control_motion;
pub mod crash_log;
pub mod deliveries;
pub mod design;
mod focus_reveal;
pub mod frame_profile;
pub mod gitops;
mod gitops_surface;
mod helm;
mod incident;
mod incident_timeline;
mod incidents;
pub mod inspector;
mod interactions;
mod live_sessions;
mod log_buffer;
mod log_sources;
mod logs;
pub mod malloc;
mod metrics;
pub mod model;
mod motion;
mod palette;
mod plans;
pub mod preferences;
mod rbac;
mod read_retry;
mod resource_query;
mod settings;
mod table_sort;
mod targets;
pub mod theme;
mod topology;
mod ui;
mod unified_diff;
pub mod workspaces;

#[doc(hidden)]
pub use focus_reveal::focused_control;
pub use inspector::Inspector;

/// Loads fonts and applies the KubeCove theme. Call after `gpui_kit::init`.
pub fn init(cx: &mut gpui_kit::App) -> gpui_kit::Result<()> {
    assets::load_fonts(cx)?;
    theme::apply(cx);
    Ok(())
}
pub mod diagnostics;
