//! Container paths. They stay arguments of a fixed command and never become part of one.
use crate::models::{AppError, AppErrorKind};

const MAX_PATH_BYTES: usize = 4096;

/// An absolute path without `.`, empty parts or a trailing slash. It always starts with `/`, so no
/// tool can read it as an option.
pub(super) fn normalize(path: &str) -> Result<String, AppError> {
    let invalid = |message: &str| Err(AppError::new(message, AppErrorKind::Validation));
    if !path.starts_with('/') {
        return invalid("Enter an absolute path in the container, such as /app.");
    }
    if path.len() > MAX_PATH_BYTES || path.contains(char::is_control) {
        return invalid(
            "A container path cannot hold control characters or more than 4,096 bytes.",
        );
    }
    let parts: Vec<_> = path
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    if parts.contains(&"..") {
        return invalid("A container path cannot contain '..'.");
    }
    Ok(format!("/{}", parts.join("/")))
}

/// The directory and the name. `None` for `/`.
pub(super) fn split(path: &str) -> Option<(&str, &str)> {
    let (parent, name) = path.rsplit_once('/')?;
    (!name.is_empty()).then_some((if parent.is_empty() { "/" } else { parent }, name))
}

/// The directory itself, also when the last part is a symbolic link to one.
pub(super) fn as_directory(path: &str) -> String {
    if path == "/" {
        path.into()
    } else {
        format!("{path}/")
    }
}

/// Whether `path` is `ancestor` or below it.
pub(super) fn is_within(path: &str, ancestor: &str) -> bool {
    let ancestor = ancestor.trim_end_matches('/');
    path.strip_prefix(ancestor)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// A suggested local name. A container can use characters that Windows refuses or reads as a path.
pub(super) fn local_name(name: &str) -> String {
    let safe: String = name
        .chars()
        .map(|char| match char {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            char if char.is_control() => '_',
            char => char,
        })
        .collect();
    match safe.trim_end_matches(['.', ' ']) {
        "" => "container-file".into(),
        safe => safe.into(),
    }
}
