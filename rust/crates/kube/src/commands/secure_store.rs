//! Native credential storage, shared by the Argo CD connections, the desktop's server sign-ins and
//! the desktop's metrics providers.

use crate::models::{AppError, AppErrorKind};

/// Native credential storage. The desktop remote client also stores its
/// sign-ins here (ADR 0031).
pub trait SecureStore: Send + Sync {
    fn read(&self, service: &str, id: &str) -> Result<Option<String>, AppError>;
    fn write(&self, service: &str, id: &str, value: &str) -> Result<(), AppError>;
    fn delete(&self, service: &str, id: &str) -> Result<(), AppError>;
}

pub fn credential_error() -> AppError {
    AppError::new(
        "native credential storage unavailable",
        AppErrorKind::CredentialUnavailable,
    )
}

pub fn credential_io_error(error: impl std::error::Error + Send + Sync + 'static) -> AppError {
    credential_error().with_source(error)
}

/// The credential store of the operating system.
#[derive(Default)]
pub struct KeyringStore;

impl SecureStore for KeyringStore {
    fn read(&self, service: &str, id: &str) -> Result<Option<String>, AppError> {
        let entry = keyring::Entry::new(service, id).map_err(credential_io_error)?;
        match entry.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(credential_io_error(error)),
        }
    }

    fn write(&self, service: &str, id: &str, value: &str) -> Result<(), AppError> {
        keyring::Entry::new(service, id)
            .map_err(credential_io_error)?
            .set_password(value)
            .map_err(credential_io_error)
    }

    fn delete(&self, service: &str, id: &str) -> Result<(), AppError> {
        let entry = keyring::Entry::new(service, id).map_err(credential_io_error)?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(credential_io_error(error)),
        }
    }
}
