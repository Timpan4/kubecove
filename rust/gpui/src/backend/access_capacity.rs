//! Access explanation, the capacity chain and grouped topology.
macro_rules! defaults {
    () => {
        fn access_explanation(
            &self,
            _request: kubecove_lib::models::AccessExplanationRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::AccessExplanation> {
            $crate::backend::settings_integrations::unavailable("Access explanation unavailable")
        }
        fn capacity_chain(
            &self,
            _request: kubecove_lib::models::CapacityChainRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::CapacityChain> {
            $crate::backend::settings_integrations::unavailable("Capacity explanation unavailable")
        }
    };
}
macro_rules! native {
    () => {
        fn access_explanation(
            &self,
            request: kubecove_lib::models::AccessExplanationRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::AccessExplanation> {
            let cancellations = self.cancellations.clone();
            self.read(async move {
                kubecove_lib::commands::get_access_explanation(
                    request,
                    None,
                    None,
                    kubecove_lib::runtime::State::new(&cancellations),
                )
                .await
            })
        }
        fn capacity_chain(
            &self,
            request: kubecove_lib::models::CapacityChainRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::CapacityChain> {
            let cancellations = self.cancellations.clone();
            self.read(async move {
                kubecove_lib::commands::get_capacity_chain(
                    request,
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
            access_explanation(request: kubecove_lib::models::AccessExplanationRequest)
                -> kubecove_lib::models::AccessExplanation,
            "get_access_explanation",
            serde_json::json!({"request": request})
        );
        route!(
            capacity_chain(request: kubecove_lib::models::CapacityChainRequest)
                -> kubecove_lib::models::CapacityChain,
            "get_capacity_chain",
            serde_json::json!({"request": request})
        );
    };
}
pub(super) use {defaults, native, remote};
