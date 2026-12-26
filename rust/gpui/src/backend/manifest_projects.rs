//! Offline manifest projects and Kustomize rendering (ADR 0047). Only the desktop reads files, and
//! only what the user picked in the native dialog. A remote server gets their bytes.
use kubecove_lib::models::{
    AppError, AppErrorKind, MANIFEST_PROJECT_MAX_BYTES, MANIFEST_PROJECT_MAX_FILE_BYTES,
    MANIFEST_PROJECT_MAX_FILES, ManifestProjectFiles, ManifestSkippedFile, PlanInputFile,
};
use std::io::Read as _;
use std::path::{Path, PathBuf};

macro_rules! defaults {
    () => {
        /// `None` when the user closes the dialog.
        fn pick_manifest_project(
            &self,
            _pick: $crate::backend::ManifestPick,
        ) -> $crate::backend::Read<Option<$crate::backend::PickedManifests>> {
            $crate::backend::settings_integrations::unavailable("Manifest projects unavailable")
        }
        /// Reads what the user picked again, without a dialog.
        fn read_manifest_source(
            &self,
            _source: $crate::backend::ManifestSource,
        ) -> $crate::backend::Read<kubecove_lib::models::ManifestProjectFiles> {
            $crate::backend::settings_integrations::unavailable("Manifest projects unavailable")
        }
        fn inspect_manifest_project(
            &self,
            _request: kubecove_lib::models::ManifestProjectRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::ManifestProjectInspection> {
            $crate::backend::settings_integrations::unavailable("Manifest projects unavailable")
        }
        fn compare_manifest_entries(
            &self,
            _request: kubecove_lib::models::ManifestCompareRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::ManifestComparison> {
            $crate::backend::settings_integrations::unavailable("Manifest projects unavailable")
        }
        fn resolve_manifest_owner(
            &self,
            _request: kubecove_lib::models::ManifestOwnerRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::ManifestOwnership> {
            $crate::backend::settings_integrations::unavailable("Manifest projects unavailable")
        }
        fn compare_manifest_with_live(
            &self,
            _request: kubecove_lib::models::ManifestLiveComparisonRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::ManifestLiveComparison> {
            $crate::backend::settings_integrations::unavailable("Manifest projects unavailable")
        }
    };
}
macro_rules! native {
    () => {
        fn pick_manifest_project(
            &self,
            pick: $crate::backend::ManifestPick,
        ) -> $crate::backend::Read<Option<$crate::backend::PickedManifests>> {
            self.read($crate::backend::manifest_projects::pick(pick))
        }
        fn read_manifest_source(
            &self,
            source: $crate::backend::ManifestSource,
        ) -> $crate::backend::Read<kubecove_lib::models::ManifestProjectFiles> {
            self.read($crate::backend::manifest_projects::read(source))
        }
        fn inspect_manifest_project(
            &self,
            request: kubecove_lib::models::ManifestProjectRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::ManifestProjectInspection> {
            self.read(kubecove_lib::commands::inspect_manifest_project(request))
        }
        fn compare_manifest_entries(
            &self,
            request: kubecove_lib::models::ManifestCompareRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::ManifestComparison> {
            self.read(kubecove_lib::commands::compare_manifest_entries(request))
        }
        fn resolve_manifest_owner(
            &self,
            request: kubecove_lib::models::ManifestOwnerRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::ManifestOwnership> {
            self.read(kubecove_lib::commands::resolve_manifest_owner(request))
        }
        fn compare_manifest_with_live(
            &self,
            request: kubecove_lib::models::ManifestLiveComparisonRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::ManifestLiveComparison> {
            self.read(kubecove_lib::commands::compare_manifest_with_live(request))
        }
    };
}
/// Expands where `remote.rs` defines `route!`.
macro_rules! remote {
    () => {
        fn pick_manifest_project(
            &self,
            pick: $crate::backend::ManifestPick,
        ) -> $crate::backend::Read<Option<$crate::backend::PickedManifests>> {
            self.local.pick_manifest_project(pick)
        }
        fn read_manifest_source(
            &self,
            source: $crate::backend::ManifestSource,
        ) -> $crate::backend::Read<kubecove_lib::models::ManifestProjectFiles> {
            self.local.read_manifest_source(source)
        }
        route!(
            inspect_manifest_project(request: kubecove_lib::models::ManifestProjectRequest)
                -> kubecove_lib::models::ManifestProjectInspection,
            "inspect_manifest_project",
            serde_json::json!({"request": request})
        );
        route!(
            compare_manifest_entries(request: kubecove_lib::models::ManifestCompareRequest)
                -> kubecove_lib::models::ManifestComparison,
            "compare_manifest_entries",
            serde_json::json!({"request": request})
        );
        route!(
            resolve_manifest_owner(request: kubecove_lib::models::ManifestOwnerRequest)
                -> kubecove_lib::models::ManifestOwnership,
            "resolve_manifest_owner",
            serde_json::json!({"request": request})
        );
        route!(
            compare_manifest_with_live(request: kubecove_lib::models::ManifestLiveComparisonRequest)
                -> kubecove_lib::models::ManifestLiveComparison,
            "compare_manifest_with_live",
            serde_json::json!({"request": request})
        );
    };
}
pub(super) use {defaults, native, remote};

/// Which native dialog to open. No platform has one that takes both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManifestPick {
    Folder,
    Files,
}

/// What the user picked in the native dialog, so the same files can be read again. The paths stay
/// in this process: no request or log holds them. Only a refused read shows the user a picked path.
#[derive(Clone, PartialEq, Eq)]
pub struct ManifestSource {
    paths: Vec<PathBuf>,
    /// Where each path led when it was picked. `None` when it could not be resolved.
    resolved: Vec<Option<PathBuf>>,
}

impl ManifestSource {
    /// One folder, or files picked one by one.
    pub fn new(paths: Vec<PathBuf>) -> Self {
        let resolved = paths.iter().map(|path| path.canonicalize().ok()).collect();
        Self { paths, resolved }
    }

    /// Refuses a path that leads somewhere else than when it was picked, such as a folder that was
    /// replaced by a link. A path that is gone is left to the reader, which names it.
    fn check(&self) -> Result<(), AppError> {
        for (path, picked) in self.paths.iter().zip(&self.resolved) {
            if path
                .canonicalize()
                .is_ok_and(|now| Some(&now) != picked.as_ref())
            {
                return Err(AppError::new(
                    format!(
                        "{} now leads to another place than when you picked it. Open it again to use it.",
                        path.display()
                    ),
                    AppErrorKind::Validation,
                ));
            }
        }
        Ok(())
    }
}

#[derive(Clone)]
pub struct PickedManifests {
    pub source: ManifestSource,
    pub files: ManifestProjectFiles,
}

/// Opens the native dialog, then reads what was picked with the limits of ADR 0047.
pub(super) async fn pick(pick: ManifestPick) -> Result<Option<PickedManifests>, AppError> {
    let dialog = rfd::AsyncFileDialog::new();
    let paths = match pick {
        ManifestPick::Folder => {
            let folder = dialog.set_title("Open manifest folder").pick_folder().await;
            folder.map(|folder| vec![folder.path().to_path_buf()])
        }
        ManifestPick::Files => {
            let files = dialog.set_title("Open manifest files").pick_files().await;
            files.map(|files| files.iter().map(|file| file.path().to_path_buf()).collect())
        }
    };
    let Some(paths) = paths.filter(|paths: &Vec<PathBuf>| !paths.is_empty()) else {
        return Ok(None);
    };
    let source = ManifestSource::new(paths);
    let files = read(source.clone()).await?;
    Ok(Some(PickedManifests { source, files }))
}

pub(super) async fn read(source: ManifestSource) -> Result<ManifestProjectFiles, AppError> {
    tokio::task::spawn_blocking(move || read_source(&source))
        .await
        .map_err(|error| {
            AppError::new("Reading the manifest project stopped", AppErrorKind::Io)
                .with_source(error)
        })?
}

fn read_source(source: &ManifestSource) -> Result<ManifestProjectFiles, AppError> {
    source.check()?;
    match source.paths.as_slice() {
        [folder] if folder.is_dir() => kubecove_lib::commands::read_manifest_project(folder),
        files => read_files(files),
    }
}

fn too_large(text: String) -> AppError {
    AppError::new(text, AppErrorKind::Validation)
}

/// Files picked one by one form one project of their names. A file that does not fit is skipped
/// with its reason. A missing one fails the read, because the user named it.
fn read_files(paths: &[PathBuf]) -> Result<ManifestProjectFiles, AppError> {
    if paths.len() > MANIFEST_PROJECT_MAX_FILES {
        return Err(too_large(format!(
            "This selection has {} files. KubeCove opens at most {MANIFEST_PROJECT_MAX_FILES}.",
            paths.len()
        )));
    }
    let mut files: Vec<PlanInputFile> = Vec::with_capacity(paths.len());
    let mut skipped = Vec::new();
    let mut bytes = 0;
    for path in paths {
        let name = path.file_name().unwrap_or_default();
        let name = name.to_string_lossy().into_owned();
        let read = if files.iter().any(|file| file.path == name) {
            Err("Another file has the same name. Open the folder instead.")
        } else if !usable(&name) {
            Err("KubeCove cannot use this name.")
        } else {
            read_file(path).map_err(|error| {
                AppError::new(format!("{name} could not be read"), AppErrorKind::Io)
                    .with_source(error)
            })?
        };
        match read {
            Ok(content) => {
                bytes += name.len() + content.len();
                files.push(PlanInputFile {
                    path: name,
                    content,
                });
            }
            Err(reason) => skipped.push(ManifestSkippedFile {
                path: name,
                reason: reason.into(),
            }),
        }
        if bytes > MANIFEST_PROJECT_MAX_BYTES {
            return Err(too_large(format!(
                "This selection is larger than {} KiB in total.",
                MANIFEST_PROJECT_MAX_BYTES / 1024
            )));
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let label = match paths {
        [path] => path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into(),
        _ => format!("{} files", paths.len()),
    };
    Ok(ManifestProjectFiles {
        label,
        files,
        skipped,
    })
}

/// The names that the project commands accept. One other name would refuse the whole project.
fn usable(name: &str) -> bool {
    let drive = name.as_bytes().get(1) == Some(&b':');
    !name.is_empty() && !drive && !name.contains(['\\', '/', '\0', '\n', '\r'])
}

/// The text of one file, or why it is left out. It never reads past the limit.
fn read_file(path: &Path) -> std::io::Result<Result<String, &'static str>> {
    // Opening a pipe would wait for its writer.
    if !std::fs::metadata(path)?.is_file() {
        return Ok(Err("This is not a file."));
    }
    let mut content = Vec::new();
    std::fs::File::open(path)?
        .take(MANIFEST_PROJECT_MAX_FILE_BYTES as u64 + 1)
        .read_to_end(&mut content)?;
    if content.len() > MANIFEST_PROJECT_MAX_FILE_BYTES {
        return Ok(Err("Larger than 512 KiB."));
    }
    Ok(String::from_utf8(content).map_err(|_| "Not UTF-8 text."))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Failure mode: the same path leads to other files, and they are reviewed as the picked ones.
    #[cfg(unix)]
    #[test]
    fn a_picked_path_that_leads_elsewhere_is_refused_and_named() {
        use std::os::unix::fs::symlink;

        let root = std::env::temp_dir().join(format!("kubecove-replaced-{}", std::process::id()));
        for name in ["picked", "other"] {
            std::fs::create_dir_all(root.join(name)).unwrap();
            std::fs::write(root.join(name).join("a.yaml"), name).unwrap();
        }
        let link = root.join("link");
        symlink(root.join("picked"), &link).unwrap();
        let folder = ManifestSource::new(vec![root.join("picked")]);
        let linked = ManifestSource::new(vec![link.clone()]);
        let file = ManifestSource::new(vec![root.join("picked/a.yaml")]);
        // A link that was picked and an edited file are still the same selection.
        std::fs::write(root.join("picked/a.yaml"), "edited").unwrap();
        for source in [&folder, &linked, &file] {
            assert_eq!(read_source(source).unwrap().files[0].content, "edited");
        }

        std::fs::remove_file(&link).unwrap();
        symlink(root.join("other"), &link).unwrap();
        std::fs::rename(root.join("picked"), root.join("moved")).unwrap();
        symlink(root.join("other"), root.join("picked")).unwrap();
        for source in [&folder, &linked, &file] {
            let error = read_source(source).unwrap_err();
            let picked = source.paths[0].display().to_string();
            assert!(error.message.starts_with(&picked), "{}", error.message);
            assert!(error.message.contains("Open it again"), "{}", error.message);
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn picked_files_are_bounded_and_nothing_is_left_out_silently() {
        let folder = std::env::temp_dir().join(format!("kubecove-picked-{}", std::process::id()));
        let file = |name: &str, content: &[u8]| {
            let path = folder.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, content).unwrap();
            path
        };
        let large = "x".repeat(MANIFEST_PROJECT_MAX_FILE_BYTES + 1);
        let paths = [
            file("b.yaml", b"b"),
            file("a.yaml", b"a"),
            file("other/a.yaml", b"other"),
            file("large.yaml", large.as_bytes()),
            file("binary.yaml", &[0xff]),
        ];
        let project = read_files(&paths).unwrap();
        assert_eq!(project.label, "5 files");
        let read: Vec<_> = project
            .files
            .iter()
            .map(|file| file.content.as_str())
            .collect();
        assert_eq!(read, ["a", "b"]);
        let skipped: Vec<_> = project
            .skipped
            .iter()
            .map(|file| file.path.as_str())
            .collect();
        assert_eq!(skipped, ["a.yaml", "large.yaml", "binary.yaml"]);

        let full = "x".repeat(MANIFEST_PROJECT_MAX_FILE_BYTES);
        let many = ["1", "2", "3", "4"].map(|name| file(name, full.as_bytes()));
        assert!(read_files(&many).is_err());

        std::fs::remove_file(&paths[0]).unwrap();
        let error = read_files(&paths).unwrap_err();
        assert_eq!(error.message, "b.yaml could not be read");
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
