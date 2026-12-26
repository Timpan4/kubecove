//! Reviewed Helm release operations and chart sources (ADR 0050). The backend that started a run
//! owns it, and a chart is held by the backend that reviews it.
macro_rules! defaults {
    () => {
        fn helm_operation_state(
            &self,
            _request: kubecove_lib::models::HelmOperationStateRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::HelmOperationState> {
            $crate::backend::settings_integrations::unavailable("Helm operations unavailable")
        }
        fn preview_helm_operation(
            &self,
            _request: kubecove_lib::models::HelmOperationRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::HelmOperationPreview> {
            $crate::backend::settings_integrations::unavailable("Helm operations unavailable")
        }
        fn start_helm_operation(
            &self,
            _confirmation: kubecove_lib::models::HelmOperationConfirmation,
        ) -> $crate::backend::Read<kubecove_lib::models::HelmOperationRun> {
            $crate::backend::settings_integrations::unavailable("Helm operations unavailable")
        }
        fn helm_operation_run(
            &self,
            _request: kubecove_lib::models::HelmOperationRunRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::HelmOperationRun> {
            $crate::backend::settings_integrations::unavailable("Helm operations unavailable")
        }
        fn helm_operation_runs(
            &self,
        ) -> $crate::backend::Read<Vec<kubecove_lib::models::HelmOperationRun>> {
            $crate::backend::settings_integrations::unavailable("Helm operations unavailable")
        }
        fn stop_helm_operation_run(
            &self,
            _request: kubecove_lib::models::HelmOperationRunRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::HelmOperationRun> {
            $crate::backend::settings_integrations::unavailable("Helm operations unavailable")
        }
        fn helm_chart_sources(
            &self,
        ) -> $crate::backend::Read<Vec<kubecove_lib::models::HelmChartSource>> {
            $crate::backend::settings_integrations::unavailable("Helm operations unavailable")
        }
        fn approve_helm_chart_source(
            &self,
            _request: kubecove_lib::models::HelmChartSourceApproval,
        ) -> $crate::backend::Read<kubecove_lib::models::HelmChartSource> {
            $crate::backend::settings_integrations::unavailable("Helm operations unavailable")
        }
        fn remove_helm_chart_source(
            &self,
            _request: kubecove_lib::models::HelmChartSourceRequest,
        ) -> $crate::backend::Read<Vec<kubecove_lib::models::HelmChartSource>> {
            $crate::backend::settings_integrations::unavailable("Helm operations unavailable")
        }
        fn search_helm_charts(
            &self,
            _request: kubecove_lib::models::HelmChartSearchRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::HelmChartSearchResult> {
            $crate::backend::settings_integrations::unavailable("Helm operations unavailable")
        }
        fn helm_chart_versions(
            &self,
            _request: kubecove_lib::models::HelmChartVersionsRequest,
        ) -> $crate::backend::Read<Vec<kubecove_lib::models::HelmChartVersion>> {
            $crate::backend::settings_integrations::unavailable("Helm operations unavailable")
        }
        fn fetch_helm_chart(
            &self,
            _request: kubecove_lib::models::HelmChartFetchRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::HelmChartDetails> {
            $crate::backend::settings_integrations::unavailable("Helm operations unavailable")
        }
        fn load_helm_chart_file(
            &self,
            _request: kubecove_lib::models::HelmChartFile,
        ) -> $crate::backend::Read<kubecove_lib::models::HelmChartDetails> {
            $crate::backend::settings_integrations::unavailable("Helm operations unavailable")
        }
        /// `None` when the user closes the dialog.
        fn pick_helm_chart(
            &self,
        ) -> $crate::backend::Read<Option<kubecove_lib::models::HelmChartFile>> {
            $crate::backend::settings_integrations::unavailable("Helm operations unavailable")
        }
    };
}
macro_rules! native {
    () => {
        fn pick_helm_chart(
            &self,
        ) -> $crate::backend::Read<Option<kubecove_lib::models::HelmChartFile>> {
            self.read($crate::backend::helm_operations::pick())
        }
        fn helm_operation_state(
            &self,
            request: kubecove_lib::models::HelmOperationStateRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::HelmOperationState> {
            let helm_runs = std::sync::Arc::clone(&self.helm_runs);
            self.read(async move {
                kubecove_lib::commands::get_helm_operation_state(
                    request,
                    kubecove_lib::runtime::State::new(helm_runs.as_ref()),
                )
                .await
            })
        }
        fn preview_helm_operation(
            &self,
            request: kubecove_lib::models::HelmOperationRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::HelmOperationPreview> {
            let helm_operation_reviews = std::sync::Arc::clone(&self.helm_operation_reviews);
            let helm_charts = std::sync::Arc::clone(&self.helm_charts);
            let helm_runs = std::sync::Arc::clone(&self.helm_runs);
            self.read(async move {
                kubecove_lib::commands::preview_helm_operation(
                    request,
                    kubecove_lib::runtime::State::new(helm_operation_reviews.as_ref()),
                    kubecove_lib::runtime::State::new(helm_charts.as_ref()),
                    kubecove_lib::runtime::State::new(helm_runs.as_ref()),
                )
                .await
            })
        }
        fn start_helm_operation(
            &self,
            confirmation: kubecove_lib::models::HelmOperationConfirmation,
        ) -> $crate::backend::Read<kubecove_lib::models::HelmOperationRun> {
            let helm_operation_reviews = std::sync::Arc::clone(&self.helm_operation_reviews);
            let helm_runs = std::sync::Arc::clone(&self.helm_runs);
            self.read(async move {
                kubecove_lib::commands::start_helm_operation(
                    confirmation,
                    kubecove_lib::runtime::State::new(helm_operation_reviews.as_ref()),
                    kubecove_lib::runtime::State::new(helm_runs.as_ref()),
                )
                .await
            })
        }
        fn helm_operation_run(
            &self,
            request: kubecove_lib::models::HelmOperationRunRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::HelmOperationRun> {
            let helm_runs = std::sync::Arc::clone(&self.helm_runs);
            self.read(async move {
                kubecove_lib::commands::get_helm_operation_run(
                    request,
                    kubecove_lib::runtime::State::new(helm_runs.as_ref()),
                )
            })
        }
        fn helm_operation_runs(
            &self,
        ) -> $crate::backend::Read<Vec<kubecove_lib::models::HelmOperationRun>> {
            let helm_runs = std::sync::Arc::clone(&self.helm_runs);
            self.read(async move {
                kubecove_lib::commands::list_helm_operation_runs(kubecove_lib::runtime::State::new(
                    helm_runs.as_ref(),
                ))
            })
        }
        fn stop_helm_operation_run(
            &self,
            request: kubecove_lib::models::HelmOperationRunRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::HelmOperationRun> {
            let helm_runs = std::sync::Arc::clone(&self.helm_runs);
            self.read(async move {
                kubecove_lib::commands::stop_helm_operation_run(
                    request,
                    kubecove_lib::runtime::State::new(helm_runs.as_ref()),
                )
            })
        }
        fn helm_chart_sources(
            &self,
        ) -> $crate::backend::Read<Vec<kubecove_lib::models::HelmChartSource>> {
            let helm_charts = std::sync::Arc::clone(&self.helm_charts);
            self.read(async move {
                kubecove_lib::commands::list_helm_chart_sources(kubecove_lib::runtime::State::new(
                    helm_charts.as_ref(),
                ))
            })
        }
        fn approve_helm_chart_source(
            &self,
            request: kubecove_lib::models::HelmChartSourceApproval,
        ) -> $crate::backend::Read<kubecove_lib::models::HelmChartSource> {
            let helm_charts = std::sync::Arc::clone(&self.helm_charts);
            self.read(async move {
                kubecove_lib::commands::approve_helm_chart_source(
                    request,
                    kubecove_lib::runtime::State::new(helm_charts.as_ref()),
                )
                .await
            })
        }
        fn remove_helm_chart_source(
            &self,
            request: kubecove_lib::models::HelmChartSourceRequest,
        ) -> $crate::backend::Read<Vec<kubecove_lib::models::HelmChartSource>> {
            let helm_charts = std::sync::Arc::clone(&self.helm_charts);
            self.read(async move {
                kubecove_lib::commands::remove_helm_chart_source(
                    request,
                    kubecove_lib::runtime::State::new(helm_charts.as_ref()),
                )
            })
        }
        fn search_helm_charts(
            &self,
            request: kubecove_lib::models::HelmChartSearchRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::HelmChartSearchResult> {
            let helm_charts = std::sync::Arc::clone(&self.helm_charts);
            self.read(async move {
                kubecove_lib::commands::search_helm_charts(
                    request,
                    kubecove_lib::runtime::State::new(helm_charts.as_ref()),
                )
                .await
            })
        }
        fn helm_chart_versions(
            &self,
            request: kubecove_lib::models::HelmChartVersionsRequest,
        ) -> $crate::backend::Read<Vec<kubecove_lib::models::HelmChartVersion>> {
            let helm_charts = std::sync::Arc::clone(&self.helm_charts);
            self.read(async move {
                kubecove_lib::commands::list_helm_chart_versions(
                    request,
                    kubecove_lib::runtime::State::new(helm_charts.as_ref()),
                )
                .await
            })
        }
        fn fetch_helm_chart(
            &self,
            request: kubecove_lib::models::HelmChartFetchRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::HelmChartDetails> {
            let helm_charts = std::sync::Arc::clone(&self.helm_charts);
            self.read(async move {
                kubecove_lib::commands::fetch_helm_chart(
                    request,
                    kubecove_lib::runtime::State::new(helm_charts.as_ref()),
                )
                .await
            })
        }
        fn load_helm_chart_file(
            &self,
            request: kubecove_lib::models::HelmChartFile,
        ) -> $crate::backend::Read<kubecove_lib::models::HelmChartDetails> {
            let helm_charts = std::sync::Arc::clone(&self.helm_charts);
            self.read(async move {
                kubecove_lib::commands::load_helm_chart_file(
                    request,
                    kubecove_lib::runtime::State::new(helm_charts.as_ref()),
                )
                .await
            })
        }
    };
}
/// Expands where `remote.rs` defines `route!`.
macro_rules! remote {
    () => {
        fn pick_helm_chart(
            &self,
        ) -> $crate::backend::Read<Option<kubecove_lib::models::HelmChartFile>> {
            let file = self.local.pick_helm_chart();
            if !self.selected() {
                return file;
            }
            Box::pin(async move {
                let file = file.await?;
                if let Some(file) = &file {
                    $crate::backend::helm_operations::fits_request(file)?;
                }
                Ok(file)
            })
        }
        route!(
            helm_operation_state(request: kubecove_lib::models::HelmOperationStateRequest) -> kubecove_lib::models::HelmOperationState,
            "get_helm_operation_state",
            serde_json::json!({"request": request})
        );
        route!(
            preview_helm_operation(request: kubecove_lib::models::HelmOperationRequest) -> kubecove_lib::models::HelmOperationPreview,
            "preview_helm_operation",
            serde_json::json!({"request": request})
        );
        route!(
            start_helm_operation(confirmation: kubecove_lib::models::HelmOperationConfirmation) -> kubecove_lib::models::HelmOperationRun,
            "start_helm_operation",
            serde_json::json!({"confirmation": confirmation})
        );
        route!(
            helm_operation_run(request: kubecove_lib::models::HelmOperationRunRequest) -> kubecove_lib::models::HelmOperationRun,
            "get_helm_operation_run",
            serde_json::json!({"request": request})
        );
        route!(
            helm_operation_runs() -> Vec<kubecove_lib::models::HelmOperationRun>,
            "list_helm_operation_runs",
            serde_json::json!({})
        );
        route!(
            stop_helm_operation_run(request: kubecove_lib::models::HelmOperationRunRequest) -> kubecove_lib::models::HelmOperationRun,
            "stop_helm_operation_run",
            serde_json::json!({"request": request})
        );
        route!(
            helm_chart_sources() -> Vec<kubecove_lib::models::HelmChartSource>,
            "list_helm_chart_sources",
            serde_json::json!({})
        );
        route!(
            approve_helm_chart_source(request: kubecove_lib::models::HelmChartSourceApproval) -> kubecove_lib::models::HelmChartSource,
            "approve_helm_chart_source",
            serde_json::json!({"request": request})
        );
        route!(
            remove_helm_chart_source(request: kubecove_lib::models::HelmChartSourceRequest) -> Vec<kubecove_lib::models::HelmChartSource>,
            "remove_helm_chart_source",
            serde_json::json!({"request": request})
        );
        route!(
            search_helm_charts(request: kubecove_lib::models::HelmChartSearchRequest) -> kubecove_lib::models::HelmChartSearchResult,
            "search_helm_charts",
            serde_json::json!({"request": request})
        );
        route!(
            helm_chart_versions(request: kubecove_lib::models::HelmChartVersionsRequest) -> Vec<kubecove_lib::models::HelmChartVersion>,
            "list_helm_chart_versions",
            serde_json::json!({"request": request})
        );
        route!(
            fetch_helm_chart(request: kubecove_lib::models::HelmChartFetchRequest) -> kubecove_lib::models::HelmChartDetails,
            "fetch_helm_chart",
            serde_json::json!({"request": request})
        );
        route!(
            load_helm_chart_file(request: kubecove_lib::models::HelmChartFile) -> kubecove_lib::models::HelmChartDetails,
            "load_helm_chart_file",
            serde_json::json!({"request": request})
        );
    };
}
pub(super) use {defaults, native, remote};

use kubecove_lib::models::{AppError, AppErrorKind, HelmChartFile};

/// As much as the backend accepts for one archive.
const CHART_FILE_MAX_BYTES: u64 = 20 * 1024 * 1024;
/// `MAX_FILE_ON_SERVER` of the backend, in base64. A much larger request would reach the server's
/// body limit first, which gives no reason.
const REMOTE_CONTENT_MAX_BYTES: usize = (1_400 * 1024_usize).div_ceil(3) * 4;

/// Opens the native dialog, then reads the packaged chart the user picked.
pub(super) async fn pick() -> Result<Option<HelmChartFile>, AppError> {
    let Some(picked) = rfd::AsyncFileDialog::new()
        .set_title("Choose chart file")
        .add_filter("Packaged chart", &["tgz"])
        .pick_file()
        .await
    else {
        return Ok(None);
    };
    let path = picked.path().to_path_buf();
    tokio::task::spawn_blocking(move || read_chart(&path))
        .await
        .map_err(|error| {
            AppError::new("Reading the chart file stopped", AppErrorKind::Io).with_source(error)
        })?
        .map(Some)
}

fn read_chart(path: &std::path::Path) -> Result<HelmChartFile, AppError> {
    use base64::Engine as _;
    use std::io::Read as _;
    let unreadable = |error: std::io::Error| {
        AppError::new("The chart file could not be read.", AppErrorKind::Io).with_source(error)
    };
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(unreadable)?
        .take(CHART_FILE_MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(unreadable)?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > CHART_FILE_MAX_BYTES {
        return Err(AppError::new(
            "A chart file must be 20 MiB or smaller.",
            AppErrorKind::Validation,
        ));
    }
    Ok(HelmChartFile {
        // Only the name. The backend may be another machine, and the path says who the user is.
        file_name: path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
        content: base64::engine::general_purpose::STANDARD.encode(bytes),
    })
}

/// Says why before the server refuses the body without a reason.
pub(super) fn fits_request(file: &HelmChartFile) -> Result<(), AppError> {
    if file.content.len() <= REMOTE_CONTENT_MAX_BYTES {
        return Ok(());
    }
    Err(AppError::new(
        "The server accepts chart files of at most 1.4 MB. Fetch a larger chart from a source.",
        AppErrorKind::Validation,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;

    #[test]
    fn a_server_gets_no_chart_file_that_it_refuses() {
        let file = |bytes: usize| HelmChartFile {
            file_name: "chart.tgz".into(),
            content: base64::engine::general_purpose::STANDARD.encode(vec![0; bytes]),
        };
        assert!(fits_request(&file(1_400 * 1024)).is_ok());
        assert!(fits_request(&file(1_400 * 1024 + 3)).is_err());
    }
}
