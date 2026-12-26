//! Why a chart source did not deliver.
//!
//! No variant carries the source's own text, a path or a query, because each can hold a credential
//! or a signed address. An origin is the most that a message names.
use crate::models::{AppError, AppErrorKind};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Failure {
    TimedOut,
    Unreachable,
    /// The name resolves to an address that a server must not connect to.
    PrivateAddress,
    Redirected,
    Denied,
    /// The registry's sign-in is on this origin, which gets no credentials without approval.
    SignInElsewhere(String),
    /// The chart is on this origin, which the user has not approved.
    NotApproved(String),
    NotFound,
    Status(u16),
    TooLarge(&'static str),
    DigestMismatch,
    /// Not what the protocol or the archive format allows.
    Unreadable(&'static str),
}

impl Failure {
    pub(super) fn error(self, source: &str) -> AppError {
        let kind = match self {
            Self::TimedOut | Self::Unreachable | Self::Redirected | Self::Status(_) => {
                AppErrorKind::Network
            }
            Self::PrivateAddress | Self::Denied => AppErrorKind::Forbidden,
            Self::SignInElsewhere(_) | Self::NotApproved(_) => AppErrorKind::ConfirmationRequired,
            Self::NotFound => AppErrorKind::NotFound,
            Self::TooLarge(_) | Self::DigestMismatch | Self::Unreadable(_) => {
                AppErrorKind::Validation
            }
        };
        let message = match self {
            Self::TimedOut => format!("{source} did not answer in time."),
            Self::Unreachable => {
                format!("{source} could not be reached, or its certificate is not trusted.")
            }
            Self::PrivateAddress => format!(
                "{source} leads to a private address. The KubeCove server does not connect to those."
            ),
            Self::Redirected => {
                format!("{source} redirected too often or to an address that is not https.")
            }
            Self::Denied => {
                format!("{source} refused access. Check its username and password.")
            }
            Self::SignInElsewhere(origin) => format!(
                "{source} signs in at {origin}. To send its credentials there, approve that address as a chart source too."
            ),
            Self::NotApproved(origin) => format!(
                "{source} keeps this chart at {origin}. Approve that address as a chart source first."
            ),
            Self::NotFound => format!("{source} does not have this chart or version."),
            Self::Status(status) => format!("{source} could not answer ({status})."),
            Self::TooLarge(limit) => format!("{source}: {limit}"),
            Self::DigestMismatch => format!(
                "The chart from {source} does not match its published digest, so it was not used."
            ),
            Self::Unreadable(problem) => format!("{source}: {problem}"),
        };
        AppError::new(message, kind)
    }
}

pub(super) fn invalid(message: impl Into<String>) -> AppError {
    AppError::new(message, AppErrorKind::Validation)
}
