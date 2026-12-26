//! One line per area that owns its whole group of `Backend` methods.
macro_rules! defaults {
    () => {
        $crate::backend::access_capacity::defaults!();
        $crate::backend::container_files::defaults!();
        $crate::backend::debug_containers::defaults!();
        $crate::backend::external_metrics::defaults!();
        $crate::backend::fleet::defaults!();
        $crate::backend::gitops_admin::defaults!();
        $crate::backend::gitops_definitions::defaults!();
        $crate::backend::helm_operations::defaults!();
        $crate::backend::manifest_projects::defaults!();
        $crate::backend::plans::defaults!();
        $crate::backend::resource_profiles::defaults!();
    };
}
macro_rules! native {
    () => {
        $crate::backend::access_capacity::native!();
        $crate::backend::container_files::native!();
        $crate::backend::debug_containers::native!();
        $crate::backend::external_metrics::native!();
        $crate::backend::fleet::native!();
        $crate::backend::gitops_admin::native!();
        $crate::backend::gitops_definitions::native!();
        $crate::backend::helm_operations::native!();
        $crate::backend::manifest_projects::native!();
        $crate::backend::plans::native!();
        $crate::backend::resource_profiles::native!();
    };
}
/// Expands where `remote.rs` defines `route!`.
macro_rules! remote {
    () => {
        $crate::backend::access_capacity::remote!();
        $crate::backend::container_files::remote!();
        $crate::backend::debug_containers::remote!();
        $crate::backend::external_metrics::remote!();
        $crate::backend::fleet::remote!();
        $crate::backend::gitops_admin::remote!();
        $crate::backend::gitops_definitions::remote!();
        $crate::backend::helm_operations::remote!();
        $crate::backend::manifest_projects::remote!();
        $crate::backend::plans::remote!();
        $crate::backend::resource_profiles::remote!();
    };
}
pub(super) use {defaults, native, remote};
