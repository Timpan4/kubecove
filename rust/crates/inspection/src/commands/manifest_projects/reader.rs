//! Reads the folder a desktop user picked. No server command reaches this module.
use super::project::{KUSTOMIZATION_NAMES, invalid};
use crate::models::{
    AppError, AppErrorKind, MANIFEST_PROJECT_MAX_BYTES, MANIFEST_PROJECT_MAX_FILE_BYTES,
    MANIFEST_PROJECT_MAX_FILES, ManifestProjectFiles, ManifestSkippedFile, PlanInputFile,
};
use std::fs::{self, File};
use std::io::Read as _;
use std::path::Path;

const MAX_DEPTH: usize = 16;
/// Stops a picked home directory or disk root early.
const MAX_VISITED: usize = 20_000;
const MAX_SKIPPED: usize = 100;
const EXTENSIONS: [&str; 8] = [
    "yaml",
    "yml",
    "json",
    "tpl",
    "env",
    "properties",
    "conf",
    "txt",
];

/// Reads text files below `root` without following a link. A limit refuses the whole folder,
/// because a project with silently missing files renders something else.
pub fn read_manifest_project(root: &Path) -> Result<ManifestProjectFiles, AppError> {
    let root = root.canonicalize().map_err(|error| unreadable(error, ""))?;
    if !root.is_dir() {
        return Err(invalid("Choose a folder"));
    }
    let mut reader = Reader {
        root: &root,
        visited: 0,
        bytes: 0,
        files: Vec::new(),
        skipped: Vec::new(),
    };
    reader.directory(&root, "", 0)?;
    let label = root.file_name().map_or_else(
        || "Project".to_owned(),
        |name| name.to_string_lossy().into(),
    );
    reader.files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(ManifestProjectFiles {
        label,
        files: reader.files,
        skipped: reader.skipped,
    })
}

struct Reader<'a> {
    root: &'a Path,
    visited: usize,
    bytes: usize,
    files: Vec<PlanInputFile>,
    skipped: Vec<ManifestSkippedFile>,
}

impl Reader<'_> {
    fn directory(&mut self, directory: &Path, prefix: &str, depth: usize) -> Result<(), AppError> {
        if depth > MAX_DEPTH {
            self.skip(prefix, "This folder is nested too deep.");
            return Ok(());
        }
        let entries = match fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(error) if depth == 0 => return Err(unreadable(error, prefix)),
            Err(_) => {
                self.skip(prefix, "This folder could not be read.");
                return Ok(());
            }
        };
        for entry in entries {
            let entry = entry.map_err(|error| unreadable(error, prefix))?;
            self.visited += 1;
            if self.visited > MAX_VISITED {
                return Err(invalid(format!(
                    "This folder has more than {MAX_VISITED} files. Choose a smaller one"
                )));
            }
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                self.skip(prefix, "A file name here is not valid text.");
                continue;
            };
            // Hidden folders hold Git data and tool caches.
            if name.starts_with('.') || name == "node_modules" {
                continue;
            }
            let path = super::project::join(prefix, name);
            // `DirEntry::file_type` does not follow links.
            let kind = entry
                .file_type()
                .map_err(|error| unreadable(error, &path))?;
            if kind.is_symlink() {
                self.skip(&path, "Links are not followed.");
            } else if kind.is_dir() {
                self.directory(&entry.path(), &path, depth + 1)?;
            } else if !kind.is_file() || !is_project_file(name) {
                self.skip(&path, "Only configuration text files are read.");
            } else {
                self.file(&entry.path(), path)?;
            }
        }
        Ok(())
    }

    fn file(&mut self, file: &Path, path: String) -> Result<(), AppError> {
        // A parent folder can have been replaced by a link since it was listed.
        let inside = file
            .canonicalize()
            .is_ok_and(|file| file.starts_with(self.root));
        if !inside {
            self.skip(&path, "This file is outside the chosen folder.");
            return Ok(());
        }
        let mut bytes = Vec::new();
        let limit = MANIFEST_PROJECT_MAX_FILE_BYTES as u64 + 1;
        let read = File::open(file).and_then(|file| file.take(limit).read_to_end(&mut bytes));
        if read.is_err() {
            self.skip(&path, "This file could not be read.");
            return Ok(());
        }
        if bytes.len() > MANIFEST_PROJECT_MAX_FILE_BYTES {
            self.skip(&path, "This file is larger than 512 KiB.");
            return Ok(());
        }
        let Ok(content) = String::from_utf8(bytes) else {
            self.skip(&path, "This file is not UTF-8 text.");
            return Ok(());
        };
        self.bytes += path.len() + content.len();
        if self.bytes > MANIFEST_PROJECT_MAX_BYTES || self.files.len() == MANIFEST_PROJECT_MAX_FILES
        {
            return Err(invalid(format!(
                "This folder has more than {MANIFEST_PROJECT_MAX_FILES} files or 1.5 MiB of configuration. Choose a smaller one"
            )));
        }
        self.files.push(PlanInputFile { path, content });
        Ok(())
    }

    fn skip(&mut self, path: &str, reason: &str) {
        if self.skipped.len() < MAX_SKIPPED {
            self.skipped.push(ManifestSkippedFile {
                path: path.to_owned(),
                reason: reason.to_owned(),
            });
        }
    }
}

fn is_project_file(name: &str) -> bool {
    KUSTOMIZATION_NAMES.contains(&name)
        || name.rsplit_once('.').is_some_and(|(_, extension)| {
            EXTENSIONS
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
}

fn unreadable(error: std::io::Error, path: &str) -> AppError {
    let place = if path.is_empty() {
        "The chosen folder"
    } else {
        path
    };
    AppError::new(format!("{place} could not be read"), AppErrorKind::Io).with_source(error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("kubecove-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(path.join("project/base")).unwrap();
            Self(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn paths_are_relative_and_other_files_are_named_as_skipped() {
        let folder = Folder::new();
        let root = folder.0.join("project");
        fs::write(root.join("base/a.yaml"), "a: 1\n").unwrap();
        fs::write(root.join("logo.png"), [0, 159]).unwrap();
        fs::write(root.join("b.yaml"), [0xff, 0xfe]).unwrap();
        let project = read_manifest_project(&root).unwrap();
        assert_eq!(project.label, "project");
        assert_eq!(project.files.len(), 1);
        assert_eq!(project.files[0].path, "base/a.yaml");
        assert_eq!(project.skipped.len(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn links_never_lead_outside_the_folder() {
        let folder = Folder::new();
        let root = folder.0.join("project");
        fs::write(folder.0.join("private.yaml"), "token: x\n").unwrap();
        std::os::unix::fs::symlink(folder.0.join("private.yaml"), root.join("a.yaml")).unwrap();
        std::os::unix::fs::symlink(&folder.0, root.join("up")).unwrap();
        let project = read_manifest_project(&root).unwrap();
        assert_eq!(project.files.len(), 0);
        assert_eq!(project.skipped.len(), 2);
    }

    #[test]
    fn a_folder_above_the_limit_is_refused_and_not_cut_off() {
        let folder = Folder::new();
        let root = folder.0.join("project");
        for index in 0..=MANIFEST_PROJECT_MAX_FILES {
            fs::write(root.join(format!("{index}.yaml")), "a: 1\n").unwrap();
        }
        assert!(read_manifest_project(&root).is_err());
    }
}
