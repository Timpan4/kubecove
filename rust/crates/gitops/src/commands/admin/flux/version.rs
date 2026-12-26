//! The Flux version a person asks for. `KubeCove` does not look versions up.
use crate::models::{AppError, AppErrorKind};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Version {
    /// Without a leading `v`.
    pub(super) text: String,
    major: u64,
    minor: u64,
    /// `None` for a range such as `2.8.x`.
    patch: Option<u64>,
}

impl Version {
    /// Accepts `2.8.1`, `v2.8.1`, `2.8.0-rc.1` and `2.8.x`. The text ends up in a command and in
    /// a file, so nothing else gets through.
    pub(super) fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let text = text.strip_prefix('v').unwrap_or(text);
        let (numbers, release) = match text.split_once('-') {
            Some((numbers, release)) => (numbers, Some(release)),
            None => (text, None),
        };
        let mut parts = numbers.split('.');
        let major = number(parts.next()?)?;
        let minor = number(parts.next()?)?;
        let last = parts.next()?;
        let patch = if matches!(last, "x" | "*") {
            None
        } else {
            Some(number(last)?)
        };
        let release_is_plain = release.is_none_or(|release| {
            patch.is_some()
                && !release.is_empty()
                && release
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-'))
        });
        (parts.next().is_none() && release_is_plain && text.len() <= 64).then(|| Self {
            text: text.to_owned(),
            major,
            minor,
            patch,
        })
    }

    pub(super) fn exact(&self) -> bool {
        self.patch.is_some()
    }

    /// Whether every version it allows is older than `other`.
    pub(super) fn older_than(&self, other: &Self) -> bool {
        (self.major, self.minor, self.patch.unwrap_or(u64::MAX))
            < (other.major, other.minor, other.patch.unwrap_or(0))
    }
}

/// The requested version, if any. An upgrade needs one.
pub(super) fn requested(text: Option<&str>, upgrade: bool) -> Result<Option<Version>, AppError> {
    let refused = |message: &str| AppError::new(message, AppErrorKind::Validation);
    match text.map(str::trim).filter(|text| !text.is_empty()) {
        Some(text) => Version::parse(text)
            .map(Some)
            .ok_or_else(|| refused("The Flux version must look like 2.8.1.")),
        None if upgrade => Err(refused("An upgrade needs the Flux version to move to.")),
        None => Ok(None),
    }
}

/// Digits only: `parse` alone also takes a sign.
fn number(text: &str) -> Option<u64> {
    text.bytes()
        .all(|byte| byte.is_ascii_digit())
        .then(|| text.parse().ok())
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_version_gets_into_a_command() {
        for text in ["2.8.1", "v2.8.1", "2.8.0-rc.1", "2.8.x"] {
            assert!(Version::parse(text).is_some(), "{text}");
        }
        for text in [
            "",
            "2",
            "2.8",
            "latest",
            "2.8.1; id",
            "2.8.1-$(id)",
            "2.8.1-",
            "2.8.x-rc.1",
            "+2.8.1",
            "2.8.1.0",
        ] {
            assert_eq!(Version::parse(text), None, "{text}");
        }
    }

    #[test]
    fn a_range_is_older_only_when_all_of_it_is() {
        let older = |left: &str, right: &str| {
            Version::parse(left)
                .unwrap()
                .older_than(&Version::parse(right).unwrap())
        };
        assert!(older("2.7.5", "2.8.0"));
        assert!(older("2.7.x", "2.8.0"));
        assert!(!older("2.8.x", "2.8.3"));
        assert!(!older("2.8.1", "2.8.1"));
    }
}
