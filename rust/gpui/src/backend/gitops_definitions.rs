//! Drafts and reviewed changes of Argo CD and Flux definitions (ADR 0051). A review becomes a
//! Plan, so `start_plan` of the same backend runs it.
use kubecove_lib::models::{AppError, AppErrorKind, PlanInputFile};
use std::io::Write;
use std::path::{Component, Path};

macro_rules! defaults {
    () => {
        fn gitops_definition_templates(
            &self,
        ) -> $crate::backend::Read<Vec<kubecove_lib::models::DefinitionTemplate>> {
            $crate::backend::settings_integrations::unavailable("GitOps definitions unavailable")
        }
        fn gitops_definition(
            &self,
            _request: kubecove_lib::models::DefinitionStateRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::DefinitionState> {
            $crate::backend::settings_integrations::unavailable("GitOps definitions unavailable")
        }
        fn preview_gitops_definition(
            &self,
            _request: kubecove_lib::models::DefinitionRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::DefinitionPreview> {
            $crate::backend::settings_integrations::unavailable("GitOps definitions unavailable")
        }
        fn review_gitops_definition(
            &self,
            _request: kubecove_lib::models::DefinitionReviewRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::DefinitionReview> {
            $crate::backend::settings_integrations::unavailable("GitOps definitions unavailable")
        }
        /// Opens a file dialog on this computer. `false` when the user cancels it.
        fn export_gitops_definitions(
            &self,
            _files: Vec<kubecove_lib::models::PlanInputFile>,
        ) -> $crate::backend::Read<bool> {
            $crate::backend::settings_integrations::unavailable("File dialog unavailable")
        }
    };
}
macro_rules! native {
    () => {
        fn gitops_definition_templates(
            &self,
        ) -> $crate::backend::Read<Vec<kubecove_lib::models::DefinitionTemplate>> {
            self.read(async { kubecove_lib::commands::list_gitops_definition_templates() })
        }
        fn gitops_definition(
            &self,
            request: kubecove_lib::models::DefinitionStateRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::DefinitionState> {
            self.read(kubecove_lib::commands::get_gitops_definition(request))
        }
        fn preview_gitops_definition(
            &self,
            request: kubecove_lib::models::DefinitionRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::DefinitionPreview> {
            let connections = std::sync::Arc::clone(&self.argo_connections);
            let cancellations = self.cancellations.clone();
            self.read(async move {
                kubecove_lib::commands::preview_gitops_definition(
                    request,
                    None,
                    None,
                    kubecove_lib::runtime::State::new(connections.as_ref()),
                    kubecove_lib::runtime::State::new(&cancellations),
                )
                .await
            })
        }
        fn review_gitops_definition(
            &self,
            request: kubecove_lib::models::DefinitionReviewRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::DefinitionReview> {
            let reviews = std::sync::Arc::clone(&self.plan_reviews);
            let connections = std::sync::Arc::clone(&self.argo_connections);
            let cancellations = self.cancellations.clone();
            self.read(async move {
                kubecove_lib::commands::review_gitops_definition(
                    request,
                    None,
                    None,
                    kubecove_lib::runtime::State::new(reviews.as_ref()),
                    kubecove_lib::runtime::State::new(connections.as_ref()),
                    kubecove_lib::runtime::State::new(&cancellations),
                )
                .await
            })
        }
        fn export_gitops_definitions(
            &self,
            files: Vec<kubecove_lib::models::PlanInputFile>,
        ) -> $crate::backend::Read<bool> {
            self.read($crate::backend::gitops_definitions::export(files))
        }
    };
}
/// Expands where `remote.rs` defines `route!`.
macro_rules! remote {
    () => {
        route!(
            gitops_definition_templates() -> Vec<kubecove_lib::models::DefinitionTemplate>,
            "list_gitops_definition_templates",
            serde_json::json!({})
        );
        route!(
            gitops_definition(request: kubecove_lib::models::DefinitionStateRequest)
                -> kubecove_lib::models::DefinitionState,
            "get_gitops_definition",
            serde_json::json!({"request": request})
        );
        route!(
            preview_gitops_definition(request: kubecove_lib::models::DefinitionRequest)
                -> kubecove_lib::models::DefinitionPreview,
            "preview_gitops_definition",
            serde_json::json!({"request": request})
        );
        route!(
            review_gitops_definition(request: kubecove_lib::models::DefinitionReviewRequest)
                -> kubecove_lib::models::DefinitionReview,
            "review_gitops_definition",
            serde_json::json!({"request": request})
        );
        fn export_gitops_definitions(
            &self,
            files: Vec<kubecove_lib::models::PlanInputFile>,
        ) -> $crate::backend::Read<bool> {
            self.local.export_gitops_definitions(files)
        }
    };
}
pub(super) use {defaults, native, remote};

/// Writes new files into a folder the user picks. An existing file is never replaced.
pub(super) async fn export(files: Vec<PlanInputFile>) -> Result<bool, AppError> {
    // The files can come from a remote server, so their paths are not trusted.
    if files.is_empty() || !files.iter().all(|file| plain_path(&file.path)) {
        return Err(AppError::new(
            "The definitions have no usable file names.",
            AppErrorKind::Validation,
        ));
    }
    let Some(folder) = rfd::AsyncFileDialog::new()
        .set_title("Export definitions")
        .pick_folder()
        .await
    else {
        return Ok(false);
    };
    write_new(folder.path(), &files)?;
    Ok(true)
}

/// One file name without a folder, so the export stays in the picked folder on every platform.
fn plain_path(path: &str) -> bool {
    let mut parts = Path::new(path).components();
    matches!(
        (parts.next(), parts.next()),
        (Some(Component::Normal(_)), None)
    ) && !path.contains(['/', '\\', ':'])
}

fn write_new(folder: &Path, files: &[PlanInputFile]) -> Result<(), AppError> {
    if let Some(existing) = files.iter().find(|file| folder.join(&file.path).exists()) {
        return Err(AppError::new(
            format!(
                "{} already exists in that folder. Nothing was exported.",
                existing.path
            ),
            AppErrorKind::Validation,
        ));
    }
    for file in files {
        std::fs::File::options()
            .write(true)
            .create_new(true)
            .open(folder.join(&file.path))
            .and_then(|mut target| target.write_all(file.content.as_bytes()))
            .map_err(|error| {
                AppError::new(
                    format!("{} could not be written.", file.path),
                    AppErrorKind::Io,
                )
                .with_source(error)
            })?;
    }
    Ok(())
}
