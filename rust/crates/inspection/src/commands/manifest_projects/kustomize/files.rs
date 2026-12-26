//! Finds the project files a kustomization names. Nothing here touches a disk or a network.

use super::super::project::ProjectFiles;
use super::config::FILE_NAMES;
use crate::models::ManifestDiagnosticCode as Code;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PathProblem {
    Missing,
    OutsideProject,
    /// Kustomize only reads files in or below the kustomization's own directory.
    OutsideRoot,
    Remote,
    Empty,
    /// The directory exists without a kustomization file.
    NotAKustomization,
}

impl PathProblem {
    pub(super) const fn code(self) -> Code {
        match self {
            Self::Missing => Code::MissingReference,
            Self::OutsideProject | Self::OutsideRoot => Code::ReferenceOutsideProject,
            Self::Remote => Code::RemoteBaseRefused,
            Self::Empty | Self::NotAKustomization => Code::InvalidKustomization,
        }
    }

    pub(super) const fn message(self) -> &'static str {
        match self {
            Self::Missing => "The project does not contain this path.",
            Self::OutsideProject => "The path leaves the project.",
            Self::OutsideRoot => {
                "The file is outside the kustomization's directory. Kustomize refuses to read it."
            }
            Self::Remote => "KubeCove does not fetch remote resources.",
            Self::Empty => "The path is empty.",
            Self::NotAKustomization => "The directory has no kustomization file.",
        }
    }
}

pub(super) enum Target<'a> {
    File { path: String, text: &'a str },
    Directory(String),
}

/// `reference` seen from `dir`, both with `/`. An empty result is the project root.
pub(super) fn join(dir: &str, reference: &str) -> Result<String, PathProblem> {
    let has_drive = reference
        .split_once(':')
        .is_some_and(|(drive, _)| drive.len() == 1 && drive.as_bytes()[0].is_ascii_alphabetic());
    if reference.starts_with(['/', '\\']) || has_drive {
        return Err(PathProblem::OutsideProject);
    }
    let mut parts: Vec<&str> = dir.split('/').filter(|part| !part.is_empty()).collect();
    for part in reference.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop().ok_or(PathProblem::OutsideProject)?;
            }
            name => parts.push(name),
        }
    }
    Ok(parts.join("/"))
}

/// `path` is `dir` or lies below it.
pub(super) fn is_within(path: &str, dir: &str) -> bool {
    dir.is_empty()
        || path == dir
        || path
            .strip_prefix(dir)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// The shapes that kustomize treats as a URL or a git repository.
fn looks_remote(reference: &str) -> bool {
    let lower = reference.to_ascii_lowercase();
    lower.contains("://")
        || lower.starts_with("git::")
        || lower.starts_with("git@")
        || lower.starts_with("github.com/")
        || lower.starts_with("github.com:")
        || lower.contains("?ref=")
        || lower.contains(".git/")
        || lower.contains(".git?")
        || lower.strip_suffix(".git").is_some()
        || lower.trim_start_matches("./").contains("//") && lower.contains('.')
}

/// The kustomization files directly in `dir`. More than one is an error in kustomize.
pub(super) fn kustomization_files(files: &ProjectFiles, dir: &str) -> Vec<String> {
    FILE_NAMES
        .iter()
        .map(|name| {
            if dir.is_empty() {
                (*name).to_owned()
            } else {
                format!("{dir}/{name}")
            }
        })
        .filter(|path| files.contains(path))
        .collect()
}

/// A file that a kustomization in `dir` reads, such as a patch or a generator source.
pub(super) fn load_file<'a>(
    files: &'a ProjectFiles,
    dir: &str,
    reference: &str,
) -> Result<(String, &'a str), PathProblem> {
    if reference.is_empty() {
        return Err(PathProblem::Empty);
    }
    let joined = join(dir, reference);
    if let Ok(path) = &joined
        && let Some(text) = files.get(path)
    {
        if !is_within(path, dir) {
            return Err(PathProblem::OutsideRoot);
        }
        return Ok((path.clone(), text));
    }
    if looks_remote(reference) {
        return Err(PathProblem::Remote);
    }
    joined?;
    Err(PathProblem::Missing)
}

/// An entry of `resources`: a file, or a directory with its own kustomization.
pub(super) fn load_resource<'a>(
    files: &'a ProjectFiles,
    dir: &str,
    reference: &str,
) -> Result<Target<'a>, PathProblem> {
    match load_file(files, dir, reference) {
        Ok((path, text)) => Ok(Target::File { path, text }),
        Err(PathProblem::Missing) => load_directory(files, dir, reference).map(Target::Directory),
        Err(problem) => Err(problem),
    }
}

pub(super) fn load_directory(
    files: &ProjectFiles,
    dir: &str,
    reference: &str,
) -> Result<String, PathProblem> {
    if reference.is_empty() {
        return Err(PathProblem::Empty);
    }
    let joined = join(dir, reference);
    if let Ok(path) = &joined
        && !kustomization_files(files, path).is_empty()
    {
        return Ok(path.clone());
    }
    if looks_remote(reference) {
        return Err(PathProblem::Remote);
    }
    if files.has_directory(&joined?) {
        return Err(PathProblem::NotAKustomization);
    }
    Err(PathProblem::Missing)
}
