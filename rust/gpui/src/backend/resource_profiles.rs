//! The bundled resource profiles in Settings: their catalog, and what a context has of the reads
//! one needs. `resource_profile` reads the profile of an open object.
macro_rules! defaults {
    () => {
        fn resource_profile_catalog(
            &self,
        ) -> $crate::backend::Read<Vec<kubecove_lib::models::ProfileSummary>> {
            $crate::backend::settings_integrations::unavailable("Resource profiles unavailable")
        }
        /// Reads no object. No `namespaces` means all of them.
        fn preview_resource_profile(
            &self,
            _context: String,
            _id: String,
            _namespaces: Vec<String>,
        ) -> $crate::backend::Read<kubecove_lib::models::ProfileCompatibility> {
            $crate::backend::settings_integrations::unavailable("Resource profiles unavailable")
        }
    };
}
macro_rules! native {
    () => {
        fn resource_profile_catalog(
            &self,
        ) -> $crate::backend::Read<Vec<kubecove_lib::models::ProfileSummary>> {
            self.read(async move { kubecove_lib::commands::list_resource_profiles() })
        }
        fn preview_resource_profile(
            &self,
            context: String,
            id: String,
            namespaces: Vec<String>,
        ) -> $crate::backend::Read<kubecove_lib::models::ProfileCompatibility> {
            let cancellations = self.cancellations.clone();
            self.read(async move {
                kubecove_lib::commands::preview_resource_profile(
                    context,
                    id,
                    namespaces,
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
            resource_profile_catalog() -> Vec<kubecove_lib::models::ProfileSummary>,
            "list_resource_profiles",
            serde_json::json!({})
        );
        route!(
            preview_resource_profile(
                context: String,
                id: String,
                namespaces: Vec<String>,
            ) -> kubecove_lib::models::ProfileCompatibility,
            "preview_resource_profile",
            serde_json::json!({"clusterContext": context, "profileId": id, "namespaces": namespaces})
        );
    };
}
pub(super) use {defaults, native, remote};
