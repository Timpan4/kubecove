//! The normalized input of a project and the result every renderer returns.
use crate::commands::helpers::sha256_hex;
use crate::models::{
    AppError, AppErrorKind, MANIFEST_PROJECT_MAX_BYTES, MANIFEST_PROJECT_MAX_FILE_BYTES,
    MANIFEST_PROJECT_MAX_FILES, ManifestDiagnostic, PlanInputFile, PlanItemOrigin,
};
use serde_json::Value;
use std::collections::BTreeMap;

/// Text files by normalized path: relative, with `/`, without `.`, `..` or empty segments.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectFiles(BTreeMap<String, String>);

/// Why a reference has no path inside the project.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathRefusal {
    /// It is absolute or climbs above the project root.
    OutsideProject,
    /// It names a URL or a Git host.
    Remote,
}

impl ProjectFiles {
    /// Refuses the whole input on a path that is not already normalized, a duplicate or a limit.
    pub fn new(files: Vec<PlanInputFile>) -> Result<Self, AppError> {
        if files.len() > MANIFEST_PROJECT_MAX_FILES {
            return Err(invalid(format!(
                "A manifest project can have at most {MANIFEST_PROJECT_MAX_FILES} files"
            )));
        }
        let mut total = 0;
        let mut map = BTreeMap::new();
        for file in files {
            if !is_normalized(&file.path) {
                return Err(invalid(
                    "A project file path must be relative to the project",
                ));
            }
            if file.content.len() > MANIFEST_PROJECT_MAX_FILE_BYTES {
                return Err(invalid(format!(
                    "{} is larger than {} KiB",
                    file.path,
                    MANIFEST_PROJECT_MAX_FILE_BYTES / 1024
                )));
            }
            total += file.path.len() + file.content.len();
            if total > MANIFEST_PROJECT_MAX_BYTES {
                return Err(invalid(format!(
                    "The manifest project is larger than {} KiB",
                    MANIFEST_PROJECT_MAX_BYTES / 1024
                )));
            }
            if map.contains_key(&file.path) {
                return Err(invalid(format!("{} is in the project twice", file.path)));
            }
            map.insert(file.path, file.content);
        }
        Ok(Self(map))
    }

    pub fn get(&self, path: &str) -> Option<&str> {
        self.0.get(path).map(String::as_str)
    }

    pub fn contains(&self, path: &str) -> bool {
        self.0.contains_key(path)
    }

    /// Sorted by path.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0
            .iter()
            .map(|(path, text)| (path.as_str(), text.as_str()))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether a file lies below `directory`. The root is the empty string.
    pub fn has_directory(&self, directory: &str) -> bool {
        self.0.keys().any(|path| is_below(path, directory))
    }

    /// The path of the kustomization file in `directory`, by the names Kustomize accepts.
    pub fn kustomization(&self, directory: &str) -> Option<String> {
        KUSTOMIZATION_NAMES
            .iter()
            .map(|name| join(directory, name))
            .find(|path| self.contains(path))
    }

    /// Resolves `reference` against the directory it is written in, without reading anything. The
    /// result may name a missing file.
    pub fn resolve(directory: &str, reference: &str) -> Result<String, PathRefusal> {
        if is_remote(reference) {
            return Err(PathRefusal::Remote);
        }
        let reference = reference.replace('\\', "/");
        if reference.starts_with('/') || has_drive(&reference) {
            return Err(PathRefusal::OutsideProject);
        }
        let mut segments: Vec<&str> = directory
            .split('/')
            .filter(|part| !part.is_empty())
            .collect();
        for segment in reference.split('/') {
            match segment {
                "" | "." => {}
                ".." => {
                    segments.pop().ok_or(PathRefusal::OutsideProject)?;
                }
                name => segments.push(name),
            }
        }
        Ok(segments.join("/"))
    }

    /// SHA-256 over the sorted paths and contents, each with its length.
    pub fn digest(&self) -> String {
        let mut bytes = Vec::new();
        for (path, text) in &self.0 {
            for part in [path, text] {
                bytes.extend_from_slice(&(part.len() as u64).to_be_bytes());
                bytes.extend_from_slice(part.as_bytes());
            }
        }
        sha256_hex(&bytes)
    }
}

/// The names Kustomize accepts, in its order.
pub const KUSTOMIZATION_NAMES: [&str; 3] =
    ["kustomization.yaml", "kustomization.yml", "Kustomization"];

/// One object after rendering. `value` still holds Secret values. Redact it before it leaves Rust.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderedObject {
    pub value: Value,
    /// The file and line that define the object, or the generator that made it.
    pub origin: PlanItemOrigin,
}

/// Objects in apply order. An error diagnostic means that objects can be missing.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Rendered {
    pub objects: Vec<RenderedObject>,
    pub diagnostics: Vec<ManifestDiagnostic>,
}

/// The directory of a file, or the empty string for the root.
pub fn directory(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(directory, _)| directory)
}

pub fn join(directory: &str, name: &str) -> String {
    if directory.is_empty() {
        name.to_owned()
    } else {
        format!("{directory}/{name}")
    }
}

/// Whether `path` lies anywhere below `directory`.
pub fn is_below(path: &str, directory: &str) -> bool {
    directory.is_empty()
        || path
            .strip_prefix(directory)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn is_normalized(path: &str) -> bool {
    path.len() <= 1024
        && !has_drive(path)
        && !path.contains(['\\', '\0', '\n', '\r'])
        && path
            .split('/')
            .all(|segment| !matches!(segment, "" | "." | ".."))
}

fn has_drive(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic()
}

/// Every remote form Kustomize fetches: URLs, SCP-like Git addresses and known Git hosts.
fn is_remote(reference: &str) -> bool {
    let lower = reference.trim().to_ascii_lowercase();
    lower.contains("://")
        || lower.contains("::")
        || lower.starts_with("git@")
        || lower.contains("?ref=")
        || lower.contains(".git//")
        || ["github.com", "gitlab.com", "bitbucket.org"]
            .iter()
            .any(|host| {
                lower
                    .strip_prefix(host)
                    .is_some_and(|rest| rest.starts_with(['/', ':']))
            })
}

pub(super) fn invalid(message: impl Into<String>) -> AppError {
    AppError::new(message, AppErrorKind::Validation)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, content: &str) -> PlanInputFile {
        PlanInputFile {
            path: path.into(),
            content: content.into(),
        }
    }

    #[test]
    fn input_paths_cannot_leave_the_project() {
        for path in [
            "../a.yaml",
            "a/../../b.yaml",
            "/etc/passwd",
            "C:/a.yaml",
            "a\\b.yaml",
            "a//b.yaml",
            "./a.yaml",
            "",
        ] {
            assert!(
                ProjectFiles::new(vec![file(path, "")]).is_err(),
                "{path} was accepted"
            );
        }
        assert!(ProjectFiles::new(vec![file("a.yaml", ""), file("a.yaml", "")]).is_err());
    }

    #[test]
    fn references_resolve_inside_the_project_only() {
        let resolve = ProjectFiles::resolve;
        assert_eq!(resolve("overlays/dev", "../../base").unwrap(), "base");
        assert_eq!(resolve("", "./a/./b.yaml").unwrap(), "a/b.yaml");
        assert_eq!(
            resolve("a", "../..").unwrap_err(),
            PathRefusal::OutsideProject
        );
        assert_eq!(
            resolve("a", "/etc").unwrap_err(),
            PathRefusal::OutsideProject
        );
        for remote in [
            "https://example.com/base",
            "github.com/org/repo//base?ref=v1",
            "git@example.com:org/repo.git",
            "git::ssh://example.com/repo",
        ] {
            assert_eq!(
                resolve("a", remote).unwrap_err(),
                PathRefusal::Remote,
                "{remote}"
            );
        }
    }

    #[test]
    fn the_digest_separates_paths_from_contents() {
        let one = ProjectFiles::new(vec![file("a", "bc")]).unwrap();
        let other = ProjectFiles::new(vec![file("ab", "c")]).unwrap();
        assert_ne!(one.digest(), other.digest());
    }

    #[test]
    fn limits_refuse_the_input() {
        let large = "x".repeat(MANIFEST_PROJECT_MAX_FILE_BYTES + 1);
        assert!(ProjectFiles::new(vec![file("a.yaml", &large)]).is_err());
        let many = (0..=MANIFEST_PROJECT_MAX_FILES)
            .map(|index| file(&format!("{index}.yaml"), ""))
            .collect();
        assert!(ProjectFiles::new(many).is_err());
    }
}
