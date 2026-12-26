//! Fleet comparison, API compatibility and certificate expiry (ADR 0055). Each read covers one
//! context, so the caller starts one per context and a slow context holds no other.
macro_rules! defaults {
    () => {
        /// `namespaces` are searched when the user may not list in the whole context. Pass
        /// `include_tls_secrets` only after the user asked for it.
        fn fleet_context(
            &self,
            _context: String,
            _namespaces: Vec<String>,
            _include_tls_secrets: bool,
        ) -> $crate::backend::Read<kubecove_lib::models::FleetContextReport> {
            $crate::backend::settings_integrations::unavailable("Fleet comparison unavailable")
        }
        /// Without `target_version`, the minor version after the context's own.
        fn fleet_api_compatibility(
            &self,
            _context: String,
            _namespaces: Vec<String>,
            _target_version: Option<String>,
        ) -> $crate::backend::Read<kubecove_lib::models::FleetApiReport> {
            $crate::backend::settings_integrations::unavailable("Fleet comparison unavailable")
        }
    };
}
macro_rules! native {
    () => {
        fn fleet_context(
            &self,
            context: String,
            namespaces: Vec<String>,
            include_tls_secrets: bool,
        ) -> $crate::backend::Read<kubecove_lib::models::FleetContextReport> {
            let cancellations = self.cancellations.clone();
            self.read(async move {
                kubecove_lib::commands::get_fleet_context(
                    context,
                    namespaces,
                    include_tls_secrets,
                    None,
                    None,
                    None,
                    kubecove_lib::runtime::State::new(&cancellations),
                )
                .await
            })
        }
        fn fleet_api_compatibility(
            &self,
            context: String,
            namespaces: Vec<String>,
            target_version: Option<String>,
        ) -> $crate::backend::Read<kubecove_lib::models::FleetApiReport> {
            let cancellations = self.cancellations.clone();
            self.read(async move {
                kubecove_lib::commands::get_fleet_api_compatibility(
                    context,
                    namespaces,
                    target_version,
                    None,
                    None,
                    None,
                    kubecove_lib::runtime::State::new(&cancellations),
                )
                .await
            })
        }
    };
}
/// Expands where `remote.rs` defines `route!`.
macro_rules! remote {
    () => {
        route!(
            fleet_context(context: String, namespaces: Vec<String>, include_tls_secrets: bool)
                -> kubecove_lib::models::FleetContextReport,
            "get_fleet_context",
            serde_json::json!({
                "clusterContext": context,
                "namespaces": namespaces,
                "includeTlsSecrets": include_tls_secrets,
            })
        );
        route!(
            fleet_api_compatibility(
                context: String,
                namespaces: Vec<String>,
                target_version: Option<String>
            ) -> kubecove_lib::models::FleetApiReport,
            "get_fleet_api_compatibility",
            serde_json::json!({
                "clusterContext": context,
                "namespaces": namespaces,
                "targetVersion": target_version,
            })
        );
    };
}
pub(super) use {defaults, native, remote};
