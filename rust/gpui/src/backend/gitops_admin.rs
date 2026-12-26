//! Argo CD and Flux administration (ADR 0054). A previewed change is confirmed with `start_plan`.
//! Only the desktop writes files, and only new ones below a folder the user picks.
use kubecove_lib::models::{AppError, AppErrorKind, FluxExportFile};
use std::io::Write;
use std::path::{Path, PathBuf};

macro_rules! defaults {
    () => {
        fn gitops_shared_failures(
            &self,
            _context: String,
            _namespaces: Vec<String>,
        ) -> $crate::backend::Read<kubecove_lib::models::GitOpsSharedFailures> {
            $crate::backend::settings_integrations::unavailable("GitOps administration unavailable")
        }
        fn argo_admin_inventory(
            &self,
            _context: String,
            _namespaces: Vec<String>,
        ) -> $crate::backend::Read<kubecove_lib::models::ArgoAdminInventory> {
            $crate::backend::settings_integrations::unavailable("GitOps administration unavailable")
        }
        fn flux_admin_inventory(
            &self,
            _context: String,
            _namespaces: Vec<String>,
        ) -> $crate::backend::Read<kubecove_lib::models::FluxAdminInventory> {
            $crate::backend::settings_integrations::unavailable("GitOps administration unavailable")
        }
        fn preview_gitops_administration(
            &self,
            _request: kubecove_lib::models::GitOpsAdminRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::PlanPreview> {
            $crate::backend::settings_integrations::unavailable("GitOps administration unavailable")
        }
        fn export_flux_administration(
            &self,
            _request: kubecove_lib::models::FluxAdminExportRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::FluxAdminExport> {
            $crate::backend::settings_integrations::unavailable("GitOps administration unavailable")
        }
        /// Writes the files below a folder the user picks and returns it, or `None` when the user
        /// closes the dialog. It never replaces a file.
        fn save_flux_administration(
            &self,
            _files: Vec<kubecove_lib::models::FluxExportFile>,
        ) -> $crate::backend::Read<Option<String>> {
            $crate::backend::settings_integrations::unavailable("File dialog unavailable")
        }
    };
}
macro_rules! native {
    () => {
        fn gitops_shared_failures(
            &self,
            context: String,
            namespaces: Vec<String>,
        ) -> $crate::backend::Read<kubecove_lib::models::GitOpsSharedFailures> {
            let cancellations = self.cancellations.clone();
            self.read(async move {
                kubecove_lib::commands::get_gitops_shared_failures(
                    context,
                    namespaces,
                    None,
                    None,
                    None,
                    kubecove_lib::runtime::State::new(&cancellations),
                )
                .await
            })
        }
        fn argo_admin_inventory(
            &self,
            context: String,
            namespaces: Vec<String>,
        ) -> $crate::backend::Read<kubecove_lib::models::ArgoAdminInventory> {
            let cancellations = self.cancellations.clone();
            self.read(async move {
                kubecove_lib::commands::get_argo_admin_inventory(
                    context,
                    namespaces,
                    None,
                    None,
                    None,
                    kubecove_lib::runtime::State::new(&cancellations),
                )
                .await
            })
        }
        fn flux_admin_inventory(
            &self,
            context: String,
            namespaces: Vec<String>,
        ) -> $crate::backend::Read<kubecove_lib::models::FluxAdminInventory> {
            let cancellations = self.cancellations.clone();
            self.read(async move {
                kubecove_lib::commands::get_flux_admin_inventory(
                    context,
                    namespaces,
                    None,
                    None,
                    None,
                    kubecove_lib::runtime::State::new(&cancellations),
                )
                .await
            })
        }
        fn preview_gitops_administration(
            &self,
            request: kubecove_lib::models::GitOpsAdminRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::PlanPreview> {
            let reviews = std::sync::Arc::clone(&self.plan_reviews);
            let cancellations = self.cancellations.clone();
            self.read(async move {
                kubecove_lib::commands::preview_gitops_administration(
                    request,
                    kubecove_lib::runtime::State::new(reviews.as_ref()),
                    kubecove_lib::runtime::State::new(&cancellations),
                )
                .await
            })
        }
        fn export_flux_administration(
            &self,
            request: kubecove_lib::models::FluxAdminExportRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::FluxAdminExport> {
            let cancellations = self.cancellations.clone();
            self.read(async move {
                kubecove_lib::commands::export_flux_administration(
                    request,
                    kubecove_lib::runtime::State::new(&cancellations),
                )
                .await
            })
        }
        fn save_flux_administration(
            &self,
            files: Vec<kubecove_lib::models::FluxExportFile>,
        ) -> $crate::backend::Read<Option<String>> {
            self.read($crate::backend::gitops_admin::save(files))
        }
    };
}
/// Expands where `remote.rs` defines `route!`.
macro_rules! remote {
    () => {
        route!(
            gitops_shared_failures(context: String, namespaces: Vec<String>)
                -> kubecove_lib::models::GitOpsSharedFailures,
            "get_gitops_shared_failures",
            serde_json::json!({"clusterContext": context, "namespaces": namespaces})
        );
        route!(
            argo_admin_inventory(context: String, namespaces: Vec<String>)
                -> kubecove_lib::models::ArgoAdminInventory,
            "get_argo_admin_inventory",
            serde_json::json!({"clusterContext": context, "namespaces": namespaces})
        );
        route!(
            flux_admin_inventory(context: String, namespaces: Vec<String>)
                -> kubecove_lib::models::FluxAdminInventory,
            "get_flux_admin_inventory",
            serde_json::json!({"clusterContext": context, "namespaces": namespaces})
        );
        route!(
            preview_gitops_administration(request: kubecove_lib::models::GitOpsAdminRequest)
                -> kubecove_lib::models::PlanPreview,
            "preview_gitops_administration",
            serde_json::json!({"request": request})
        );
        route!(
            export_flux_administration(request: kubecove_lib::models::FluxAdminExportRequest)
                -> kubecove_lib::models::FluxAdminExport,
            "export_flux_administration",
            serde_json::json!({"request": request})
        );
        fn save_flux_administration(
            &self,
            files: Vec<kubecove_lib::models::FluxExportFile>,
        ) -> $crate::backend::Read<Option<String>> {
            self.local.save_flux_administration(files)
        }
    };
}
pub(super) use {defaults, native, remote};

/// Opens the native dialog, then writes the files below the picked folder.
pub(super) async fn save(files: Vec<FluxExportFile>) -> Result<Option<String>, AppError> {
    let Some(picked) = rfd::AsyncFileDialog::new()
        .set_title("Save Flux files")
        .pick_folder()
        .await
    else {
        return Ok(None);
    };
    let root = picked.path().to_path_buf();
    tokio::task::spawn_blocking(move || {
        write_new(&root, &files)?;
        Ok(Some(root.display().to_string()))
    })
    .await
    .map_err(|error| {
        AppError::new("Saving the files stopped", AppErrorKind::Io).with_source(error)
    })?
}

fn refused(message: String) -> AppError {
    AppError::new(message, AppErrorKind::Validation)
}

/// The parts of a `/` separated path that stays below its root on every platform.
fn components(path: &str) -> Result<Vec<&str>, AppError> {
    let parts: Vec<_> = path.split('/').collect();
    let plain =
        |part: &&str| !matches!(*part, "" | "." | "..") && !part.contains(['\\', ':', '\0']);
    if parts.iter().all(plain) {
        Ok(parts)
    } else {
        Err(refused(format!(
            "{path} is not a path inside the folder. Nothing was written."
        )))
    }
}

/// Checks every path before the first write, so a file that exists stops the whole export. The
/// folders it uses must be real ones: a link could lead out of the picked folder.
fn write_new(root: &Path, files: &[FluxExportFile]) -> Result<(), AppError> {
    let mut targets: Vec<(PathBuf, PathBuf, &FluxExportFile)> = Vec::new();
    for file in files {
        let mut folder = root.to_path_buf();
        let mut parts = components(&file.path)?;
        let name = parts.pop().unwrap_or_default();
        for part in parts {
            folder.push(part);
            if folder
                .symlink_metadata()
                .is_ok_and(|found| !found.file_type().is_dir())
            {
                return Err(refused(format!(
                    "{} is not a folder. Nothing was written.",
                    folder.display()
                )));
            }
        }
        let target = folder.join(name);
        if target.symlink_metadata().is_ok() {
            return Err(refused(format!(
                "{} already exists. Nothing was written.",
                file.path
            )));
        }
        targets.push((folder, target, file));
    }
    let mut written: Vec<&str> = Vec::new();
    for (folder, target, file) in targets {
        let result = std::fs::create_dir_all(&folder).and_then(|()| {
            // `create_new` also refuses a file that appeared after the check.
            std::fs::File::options()
                .write(true)
                .create_new(true)
                .open(&target)?
                .write_all(file.content.as_bytes())
        });
        if let Err(error) = result {
            let before = if written.is_empty() {
                String::new()
            } else {
                format!(" Already written: {}.", written.join(", "))
            };
            return Err(AppError::new(
                format!("{} could not be written.{before}", file.path),
                AppErrorKind::Io,
            )
            .with_source(error));
        }
        written.push(&file.path);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "kubecove-flux-export-{name}-{}",
                std::process::id()
            ));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn file(path: &str) -> FluxExportFile {
        FluxExportFile {
            path: path.into(),
            content: "new".into(),
        }
    }

    #[test]
    fn an_existing_file_stops_the_export_before_the_first_write() {
        let root = Folder::new("existing");
        std::fs::write(root.0.join("b.yaml"), "kept").unwrap();
        let error = write_new(&root.0, &[file("clusters/a.yaml"), file("b.yaml")]).unwrap_err();
        assert_eq!(error.message, "b.yaml already exists. Nothing was written.");
        assert_eq!(std::fs::read(root.0.join("b.yaml")).unwrap(), b"kept");
        assert!(!root.0.join("clusters").exists());

        write_new(&root.0, &[file("clusters/a.yaml")]).unwrap();
        assert_eq!(
            std::fs::read(root.0.join("clusters/a.yaml")).unwrap(),
            b"new"
        );
    }

    #[test]
    fn a_path_that_leaves_the_folder_is_refused() {
        let root = Folder::new("outside");
        for path in ["../a", "/a", "a//b", "a/../../b", "C:/a", "a\\b", ""] {
            assert!(write_new(&root.0, &[file(path)]).is_err(), "{path:?}");
        }
        assert_eq!(std::fs::read_dir(&root.0).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_folder_is_refused() {
        let root = Folder::new("link");
        let outside = Folder::new("target");
        std::os::unix::fs::symlink(&outside.0, root.0.join("clusters")).unwrap();
        assert!(write_new(&root.0, &[file("clusters/a.yaml")]).is_err());
        assert_eq!(std::fs::read_dir(&outside.0).unwrap().count(), 0);
    }
}
