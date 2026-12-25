//! One line per area that owns its whole group of `Backend` methods.
macro_rules! defaults {
    () => {
        $crate::backend::access_capacity::defaults!();
        $crate::backend::external_metrics::defaults!();
        $crate::backend::fleet::defaults!();
        $crate::backend::resource_profiles::defaults!();
    };
}
macro_rules! native {
    () => {
        $crate::backend::access_capacity::native!();
        $crate::backend::external_metrics::native!();
        $crate::backend::fleet::native!();
        $crate::backend::resource_profiles::native!();
    };
}
/// Expands where `remote.rs` defines `route!`.
macro_rules! remote {
    () => {
        $crate::backend::access_capacity::remote!();
        $crate::backend::external_metrics::remote!();
        $crate::backend::fleet::remote!();
        $crate::backend::resource_profiles::remote!();
    };
}
pub(super) use {defaults, native, remote};
