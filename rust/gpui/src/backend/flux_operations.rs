//! Reviewed Flux operations. Each backend keeps its own review, so a review made on one runtime
//! cannot be confirmed on another.
macro_rules! defaults {
    () => {
        fn flux_operation_state(
            &self,
            _request: kubecove_lib::models::FluxOperationStateRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::FluxOperationState> {
            $crate::backend::settings_integrations::unavailable("Flux operations unavailable")
        }
        fn preview_flux_operation(
            &self,
            _request: kubecove_lib::models::FluxOperationRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::FluxOperationPreview> {
            $crate::backend::settings_integrations::unavailable("Flux operations unavailable")
        }
        fn execute_flux_operation(
            &self,
            _confirmation: kubecove_lib::models::FluxOperationConfirmation,
        ) -> $crate::backend::Read<kubecove_lib::models::FluxOperationResult> {
            $crate::backend::settings_integrations::unavailable("Flux operations unavailable")
        }
    };
}
macro_rules! native {
    () => {
        fn flux_operation_state(
            &self,
            request: kubecove_lib::models::FluxOperationStateRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::FluxOperationState> {
            self.read(kubecove_lib::commands::get_flux_operation_state(request))
        }
        fn preview_flux_operation(
            &self,
            request: kubecove_lib::models::FluxOperationRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::FluxOperationPreview> {
            let reviews = std::sync::Arc::clone(&self.flux_operation_reviews);
            let store = self.store.clone();
            let cancellations = self.cancellations.clone();
            self.read(async move {
                kubecove_lib::commands::preview_flux_operation(
                    request,
                    kubecove_lib::runtime::State::new(reviews.as_ref()),
                    kubecove_lib::runtime::State::new(&store),
                    kubecove_lib::runtime::State::new(&cancellations),
                )
                .await
            })
        }
        fn execute_flux_operation(
            &self,
            confirmation: kubecove_lib::models::FluxOperationConfirmation,
        ) -> $crate::backend::Read<kubecove_lib::models::FluxOperationResult> {
            let reviews = std::sync::Arc::clone(&self.flux_operation_reviews);
            self.read(async move {
                kubecove_lib::commands::execute_flux_operation(
                    confirmation,
                    kubecove_lib::runtime::State::new(reviews.as_ref()),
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
            flux_operation_state(request: kubecove_lib::models::FluxOperationStateRequest)
                -> kubecove_lib::models::FluxOperationState,
            "get_flux_operation_state",
            serde_json::json!({"request": request})
        );
        route!(
            preview_flux_operation(request: kubecove_lib::models::FluxOperationRequest)
                -> kubecove_lib::models::FluxOperationPreview,
            "preview_flux_operation",
            serde_json::json!({"request": request})
        );
        route!(
            execute_flux_operation(confirmation: kubecove_lib::models::FluxOperationConfirmation)
                -> kubecove_lib::models::FluxOperationResult,
            "execute_flux_operation",
            serde_json::json!({"confirmation": confirmation})
        );
    };
}
pub(super) use {defaults, native, remote};
