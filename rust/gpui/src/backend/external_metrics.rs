//! Historical metrics and cost from external providers (ADRs 0052 and 0053). The runtime that reads
//! a provider also stores its profile and credential, so a remote client never holds either.
macro_rules! defaults {
    () => {
        fn external_providers(
            &self,
            _request: kubecove_lib::models::ExternalProviderListRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::ExternalProviderList> {
            $crate::backend::settings_integrations::unavailable("Metrics providers unavailable")
        }
        fn save_external_provider(
            &self,
            _request: kubecove_lib::models::ExternalProviderSaveRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::ExternalProviderProfile> {
            $crate::backend::settings_integrations::unavailable("Metrics providers unavailable")
        }
        fn remove_external_provider(
            &self,
            _request: kubecove_lib::models::ExternalProviderRequest,
        ) -> $crate::backend::Read<()> {
            $crate::backend::settings_integrations::unavailable("Metrics providers unavailable")
        }
        fn check_external_provider(
            &self,
            _request: kubecove_lib::models::ExternalProviderRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::ExternalProviderCheck> {
            $crate::backend::settings_integrations::unavailable("Metrics providers unavailable")
        }
        fn metric_history(
            &self,
            _request: kubecove_lib::models::MetricHistoryRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::MetricHistory> {
            $crate::backend::settings_integrations::unavailable("Metrics providers unavailable")
        }
        fn cost_allocation(
            &self,
            _request: kubecove_lib::models::CostAllocationRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::CostAllocation> {
            $crate::backend::settings_integrations::unavailable("Metrics providers unavailable")
        }
    };
}
macro_rules! native {
    () => {
        fn external_providers(
            &self,
            request: kubecove_lib::models::ExternalProviderListRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::ExternalProviderList> {
            let providers = std::sync::Arc::clone(&self.external_providers);
            self.read(async move {
                kubecove_lib::commands::list_external_providers(
                    request,
                    kubecove_lib::runtime::State::new(providers.as_ref()),
                )
                .await
            })
        }
        fn save_external_provider(
            &self,
            request: kubecove_lib::models::ExternalProviderSaveRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::ExternalProviderProfile> {
            let providers = std::sync::Arc::clone(&self.external_providers);
            self.read(async move {
                kubecove_lib::commands::save_external_provider(
                    request,
                    kubecove_lib::runtime::State::new(providers.as_ref()),
                )
                .await
            })
        }
        fn remove_external_provider(
            &self,
            request: kubecove_lib::models::ExternalProviderRequest,
        ) -> $crate::backend::Read<()> {
            let providers = std::sync::Arc::clone(&self.external_providers);
            self.read(async move {
                kubecove_lib::commands::remove_external_provider(
                    request,
                    kubecove_lib::runtime::State::new(providers.as_ref()),
                )
                .await
            })
        }
        fn check_external_provider(
            &self,
            request: kubecove_lib::models::ExternalProviderRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::ExternalProviderCheck> {
            let providers = std::sync::Arc::clone(&self.external_providers);
            let cancellations = self.cancellations.clone();
            self.read(async move {
                kubecove_lib::commands::check_external_provider(
                    request,
                    None,
                    None,
                    kubecove_lib::runtime::State::new(providers.as_ref()),
                    kubecove_lib::runtime::State::new(&cancellations),
                )
                .await
            })
        }
        fn metric_history(
            &self,
            request: kubecove_lib::models::MetricHistoryRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::MetricHistory> {
            let providers = std::sync::Arc::clone(&self.external_providers);
            let cancellations = self.cancellations.clone();
            self.read(async move {
                kubecove_lib::commands::get_metric_history(
                    request,
                    None,
                    None,
                    kubecove_lib::runtime::State::new(providers.as_ref()),
                    kubecove_lib::runtime::State::new(&cancellations),
                )
                .await
            })
        }
        fn cost_allocation(
            &self,
            request: kubecove_lib::models::CostAllocationRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::CostAllocation> {
            let providers = std::sync::Arc::clone(&self.external_providers);
            let cancellations = self.cancellations.clone();
            self.read(async move {
                kubecove_lib::commands::get_cost_allocation(
                    request,
                    None,
                    None,
                    kubecove_lib::runtime::State::new(providers.as_ref()),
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
            external_providers(request: kubecove_lib::models::ExternalProviderListRequest) -> kubecove_lib::models::ExternalProviderList,
            "list_external_providers",
            serde_json::json!({"request": request})
        );
        route!(
            save_external_provider(request: kubecove_lib::models::ExternalProviderSaveRequest) -> kubecove_lib::models::ExternalProviderProfile,
            "save_external_provider",
            serde_json::json!({"request": request})
        );
        route!(
            remove_external_provider(request: kubecove_lib::models::ExternalProviderRequest) -> (),
            "remove_external_provider",
            serde_json::json!({"request": request})
        );
        route!(
            check_external_provider(request: kubecove_lib::models::ExternalProviderRequest) -> kubecove_lib::models::ExternalProviderCheck,
            "check_external_provider",
            serde_json::json!({"request": request})
        );
        route!(
            metric_history(request: kubecove_lib::models::MetricHistoryRequest) -> kubecove_lib::models::MetricHistory,
            "get_metric_history",
            serde_json::json!({"request": request})
        );
        route!(
            cost_allocation(request: kubecove_lib::models::CostAllocationRequest) -> kubecove_lib::models::CostAllocation,
            "get_cost_allocation",
            serde_json::json!({"request": request})
        );
    };
}
pub(super) use {defaults, native, remote};
