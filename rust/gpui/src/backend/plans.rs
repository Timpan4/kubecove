//! Reviewed Plans (ADR 0045). The backend that started a run owns it, so a run is read again after
//! a reconnect and never started twice.
macro_rules! defaults {
    () => {
        fn preview_plan(
            &self,
            _request: kubecove_lib::models::PlanRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::PlanPreview> {
            $crate::backend::settings_integrations::unavailable("Plans unavailable")
        }
        fn start_plan(
            &self,
            _confirmation: kubecove_lib::models::PlanConfirmation,
        ) -> $crate::backend::Read<kubecove_lib::models::PlanRun> {
            $crate::backend::settings_integrations::unavailable("Plans unavailable")
        }
        fn plan_run(
            &self,
            _request: kubecove_lib::models::PlanRunRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::PlanRun> {
            $crate::backend::settings_integrations::unavailable("Plans unavailable")
        }
        fn plan_runs(&self) -> $crate::backend::Read<Vec<kubecove_lib::models::PlanRun>> {
            $crate::backend::settings_integrations::unavailable("Plans unavailable")
        }
        fn stop_plan_run(
            &self,
            _request: kubecove_lib::models::PlanRunRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::PlanRun> {
            $crate::backend::settings_integrations::unavailable("Plans unavailable")
        }
    };
}
macro_rules! native {
    () => {
        fn preview_plan(
            &self,
            request: kubecove_lib::models::PlanRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::PlanPreview> {
            let reviews = std::sync::Arc::clone(&self.plan_reviews);
            let cancellations = self.cancellations.clone();
            self.read(async move {
                kubecove_lib::commands::preview_plan(
                    request,
                    kubecove_lib::runtime::State::new(reviews.as_ref()),
                    kubecove_lib::runtime::State::new(&cancellations),
                )
                .await
            })
        }
        fn start_plan(
            &self,
            confirmation: kubecove_lib::models::PlanConfirmation,
        ) -> $crate::backend::Read<kubecove_lib::models::PlanRun> {
            let reviews = std::sync::Arc::clone(&self.plan_reviews);
            let runs = std::sync::Arc::clone(&self.plan_runs);
            self.read(async move {
                kubecove_lib::commands::start_plan(
                    confirmation,
                    kubecove_lib::runtime::State::new(reviews.as_ref()),
                    kubecove_lib::runtime::State::new(runs.as_ref()),
                )
                .await
            })
        }
        fn plan_run(
            &self,
            request: kubecove_lib::models::PlanRunRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::PlanRun> {
            let runs = std::sync::Arc::clone(&self.plan_runs);
            self.read(async move {
                kubecove_lib::commands::get_plan_run(
                    request,
                    kubecove_lib::runtime::State::new(runs.as_ref()),
                )
            })
        }
        fn plan_runs(&self) -> $crate::backend::Read<Vec<kubecove_lib::models::PlanRun>> {
            let runs = std::sync::Arc::clone(&self.plan_runs);
            self.read(async move {
                kubecove_lib::commands::list_plan_runs(kubecove_lib::runtime::State::new(
                    runs.as_ref(),
                ))
            })
        }
        fn stop_plan_run(
            &self,
            request: kubecove_lib::models::PlanRunRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::PlanRun> {
            let runs = std::sync::Arc::clone(&self.plan_runs);
            self.read(async move {
                kubecove_lib::commands::stop_plan_run(
                    request,
                    kubecove_lib::runtime::State::new(runs.as_ref()),
                )
            })
        }
    };
}
/// Expands where `remote.rs` defines `route!`.
macro_rules! remote {
    () => {
        route!(
            preview_plan(request: kubecove_lib::models::PlanRequest) -> kubecove_lib::models::PlanPreview,
            "preview_plan",
            serde_json::json!({"request": request})
        );
        route!(
            start_plan(confirmation: kubecove_lib::models::PlanConfirmation) -> kubecove_lib::models::PlanRun,
            "start_plan",
            serde_json::json!({"confirmation": confirmation})
        );
        route!(
            plan_run(request: kubecove_lib::models::PlanRunRequest) -> kubecove_lib::models::PlanRun,
            "get_plan_run",
            serde_json::json!({"request": request})
        );
        route!(
            plan_runs() -> Vec<kubecove_lib::models::PlanRun>,
            "list_plan_runs",
            serde_json::json!({})
        );
        route!(
            stop_plan_run(request: kubecove_lib::models::PlanRunRequest) -> kubecove_lib::models::PlanRun,
            "stop_plan_run",
            serde_json::json!({"request": request})
        );
    };
}
pub(super) use {defaults, native, remote};
