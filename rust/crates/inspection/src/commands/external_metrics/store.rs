//! Where provider profiles live (ADR 0052).
//!
//! The settings file `external-providers.json` belongs to whoever runs the host. On a desktop that
//! is the user, whose credentials are in the native secure store. On a server it is the operator:
//! sessions can only read it, and what a session adds stays in its memory without a credential.

use super::profiles::{MAX_SECRET, StoredProvider, invalid};
use crate::models::{
    AppError, AppErrorKind, ExternalProviderAuth, ExternalProviderEndpoint, ExternalProviderList,
    ExternalProviderProfile, ExternalProviderSaveRequest,
};
use kubecove_kube::commands::{
    SessionScope,
    secure_store::{KeyringStore, SecureStore},
    settings_directory,
};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use uuid::Uuid;

const FILE_NAME: &str = "external-providers.json";
const CREDENTIAL_SERVICE: &str = "KubeCove metrics providers";
const MAX_PROVIDERS: usize = 50;

/// Serializes the read and write of the settings file. Every store of the process shares the file.
static FILE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Default, Serialize, Deserialize)]
struct SettingsFile {
    #[serde(default)]
    providers: Vec<StoredProvider>,
}

/// One session's view of the providers.
pub struct ExternalProviderStore {
    session: Mutex<Vec<StoredProvider>>,
    secrets: Arc<dyn SecureStore>,
    /// Set by tests. Otherwise the host's settings directory.
    directory: Option<PathBuf>,
}

impl Default for ExternalProviderStore {
    fn default() -> Self {
        Self {
            session: Mutex::default(),
            secrets: Arc::new(KeyringStore),
            directory: None,
        }
    }
}

/// A provider that is ready to be asked. `secret` never leaves this module's callers in Rust.
pub(super) struct OpenedProvider {
    pub provider: StoredProvider,
    pub secret: Option<String>,
}

fn is_server() -> bool {
    SessionScope::current_or_process().is_operator_managed()
}

fn operator_only(message: &str) -> AppError {
    AppError::new(message, AppErrorKind::UnsupportedOperation)
}

fn not_registered() -> AppError {
    AppError::new(
        "This metrics provider is no longer registered.",
        AppErrorKind::NotFound,
    )
}

fn file_lock() -> MutexGuard<'static, ()> {
    FILE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl ExternalProviderStore {
    #[cfg(test)]
    pub fn for_test(directory: PathBuf, secrets: Arc<dyn SecureStore>) -> Self {
        Self {
            session: Mutex::default(),
            secrets,
            directory: Some(directory),
        }
    }

    pub(super) fn list(
        &self,
        cluster_context: &str,
        source_key: &str,
    ) -> Result<ExternalProviderList, AppError> {
        let server = is_server();
        let own = |managed: bool| move |provider: &StoredProvider| provider.profile(managed);
        let mut providers: Vec<_> = self
            .load_file()?
            .providers
            .iter()
            .filter(|provider| provider.belongs_to(cluster_context, source_key))
            .map(own(server))
            .collect();
        providers.extend(
            self.session()
                .iter()
                .filter(|provider| provider.belongs_to(cluster_context, source_key))
                .map(own(false)),
        );
        Ok(ExternalProviderList {
            providers,
            url_allowed: !server,
        })
    }

    pub(super) fn save(
        &self,
        request: ExternalProviderSaveRequest,
        source_key: &str,
    ) -> Result<ExternalProviderProfile, AppError> {
        let server = is_server();
        // A URL would make the server connect to an address its user chose.
        if server && matches!(request.endpoint, ExternalProviderEndpoint::Url { .. }) {
            return Err(operator_only(
                "Only the server operator can register a URL.",
            ));
        }
        let secret = request.secret.filter(|secret| !secret.is_empty());
        let provider = StoredProvider {
            id: request
                .id
                .clone()
                .unwrap_or_else(|| Uuid::new_v4().to_string()),
            name: request.name.trim().to_owned(),
            kind: request.kind,
            cluster_context: request.cluster_context,
            source_key: Some(source_key.to_owned()),
            endpoint: request.endpoint,
            auth: request.auth,
            username: request
                .username
                .filter(|_| request.auth == ExternalProviderAuth::Basic),
            credential_file: None,
            credential_stored: request.auth != ExternalProviderAuth::None,
            cluster_labels: request.cluster_labels,
        };
        provider.validate()?;
        if server {
            self.save_in_session(provider, request.id.is_some(), source_key)
        } else {
            self.save_on_desktop(provider, request.id.is_some(), secret, source_key)
        }
    }

    fn save_in_session(
        &self,
        provider: StoredProvider,
        replaces: bool,
        source_key: &str,
    ) -> Result<ExternalProviderProfile, AppError> {
        if replaces && self.is_managed(&provider.id)? {
            return Err(operator_only("The server operator manages this provider."));
        }
        let mut session = self.session();
        replace(&mut session, &provider, replaces, source_key)?;
        Ok(provider.profile(false))
    }

    fn save_on_desktop(
        &self,
        provider: StoredProvider,
        replaces: bool,
        secret: Option<String>,
        source_key: &str,
    ) -> Result<ExternalProviderProfile, AppError> {
        let _guard = file_lock();
        let mut file = self.load_file()?;
        let previous = replace(&mut file.providers, &provider, replaces, source_key)?;
        let id = provider.credential_id();
        // The same ID means the same endpoint, sign-in and username.
        let kept = previous
            .as_ref()
            .is_some_and(|previous| previous.credential_stored && previous.credential_id() == id);
        if provider.auth != ExternalProviderAuth::None {
            match &secret {
                Some(secret) => {
                    if secret.len() > MAX_SECRET || secret.chars().any(char::is_control) {
                        return Err(invalid("The credential is too long or has a line break."));
                    }
                    self.secrets.write(CREDENTIAL_SERVICE, &id, secret)?;
                }
                None if kept => {}
                None => return Err(invalid("Enter the credential for this provider.")),
            }
        }
        if let Err(error) = self.write_file(&file) {
            if secret.is_some() && !kept {
                let _ = self.secrets.delete(CREDENTIAL_SERVICE, &id);
            }
            return Err(error);
        }
        if let Some(previous) = previous
            && previous.credential_stored
            && previous.credential_id() != id
        {
            self.secrets
                .delete(CREDENTIAL_SERVICE, &previous.credential_id())?;
        }
        Ok(provider.profile(false))
    }

    pub(super) fn remove(
        &self,
        id: &str,
        cluster_context: &str,
        source_key: &str,
    ) -> Result<(), AppError> {
        let matches = |provider: &StoredProvider| {
            provider.id == id && provider.belongs_to(cluster_context, source_key)
        };
        if is_server() {
            if self.is_managed(id)? {
                return Err(operator_only("The server operator manages this provider."));
            }
            let mut session = self.session();
            let position = session
                .iter()
                .position(matches)
                .ok_or_else(not_registered)?;
            session.remove(position);
            return Ok(());
        }
        let _guard = file_lock();
        let mut file = self.load_file()?;
        let position = file
            .providers
            .iter()
            .position(matches)
            .ok_or_else(not_registered)?;
        let removed = file.providers.remove(position);
        // First the credential: a profile that stays can be removed again, a forgotten secret not.
        if removed.credential_stored {
            self.secrets
                .delete(CREDENTIAL_SERVICE, &removed.credential_id())?;
        }
        self.write_file(&file)
    }

    /// Finds a provider and reads its credential, for one request.
    pub(super) fn open(
        &self,
        id: &str,
        cluster_context: &str,
        source_key: &str,
    ) -> Result<OpenedProvider, AppError> {
        let matches = |provider: &&StoredProvider| {
            provider.id == id && provider.belongs_to(cluster_context, source_key)
        };
        let from_session = self.session().iter().find(matches).cloned();
        let provider = match from_session {
            Some(provider) => provider,
            None => self
                .load_file()?
                .providers
                .iter()
                .find(matches)
                .cloned()
                .ok_or_else(not_registered)?,
        };
        let secret = self.credential(&provider)?;
        Ok(OpenedProvider { provider, secret })
    }

    fn credential(&self, provider: &StoredProvider) -> Result<Option<String>, AppError> {
        if provider.auth == ExternalProviderAuth::None {
            return Ok(None);
        }
        let missing = || {
            AppError::new(
                "The credential of this metrics provider is not available.",
                AppErrorKind::CredentialUnavailable,
            )
        };
        let secret = if let Some(path) = &provider.credential_file {
            // The path stays out of the error, which a server user can see.
            let text =
                std::fs::read_to_string(path).map_err(|error| missing().with_source(error))?;
            Some(text.trim().to_owned())
        } else if is_server() {
            // A server has no credentials but the operator's files.
            None
        } else {
            self.secrets
                .read(CREDENTIAL_SERVICE, &provider.credential_id())?
        };
        secret
            .filter(|secret| !secret.is_empty() && secret.len() <= MAX_SECRET)
            .map(Some)
            .ok_or_else(missing)
    }

    fn is_managed(&self, id: &str) -> Result<bool, AppError> {
        Ok(self
            .load_file()?
            .providers
            .iter()
            .any(|provider| provider.id == id))
    }

    fn session(&self) -> MutexGuard<'_, Vec<StoredProvider>> {
        self.session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn path(&self) -> Option<PathBuf> {
        self.directory
            .clone()
            .or_else(settings_directory)
            .map(|directory| directory.join(FILE_NAME))
    }

    fn load_file(&self) -> Result<SettingsFile, AppError> {
        let Some(path) = self.path() else {
            return Ok(SettingsFile::default());
        };
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(SettingsFile::default());
            }
            Err(error) => {
                return Err(AppError::new(
                    "The metrics provider settings could not be read.",
                    AppErrorKind::Io,
                )
                .with_source(error));
            }
        };
        // The position is enough to find a mistake. The text could quote the file.
        let file: SettingsFile = serde_json::from_str(&text).map_err(|error| {
            invalid(format!(
                "The metrics provider settings are not valid at line {}.",
                error.line()
            ))
        })?;
        for provider in &file.providers {
            provider.validate()?;
        }
        Ok(file)
    }

    fn write_file(&self, file: &SettingsFile) -> Result<(), AppError> {
        let failed = |error: std::io::Error| {
            AppError::new(
                "The metrics provider settings could not be saved.",
                AppErrorKind::Io,
            )
            .with_source(error)
        };
        let path = self.path().ok_or_else(|| {
            AppError::new("The settings folder is not available.", AppErrorKind::Io)
        })?;
        let text = serde_json::to_vec_pretty(file).map_err(|error| failed(error.into()))?;
        let directory = path.parent().unwrap_or(&path);
        std::fs::create_dir_all(directory).map_err(failed)?;
        // A crash while writing must not lose the other providers.
        let temporary = path.with_extension(format!("{}.tmp", Uuid::new_v4()));
        let written = std::fs::File::create(&temporary)
            .and_then(|mut output| {
                output.write_all(&text)?;
                output.sync_all()
            })
            .and_then(|()| std::fs::rename(&temporary, &path));
        if written.is_err() {
            let _ = std::fs::remove_file(&temporary);
        }
        written.map_err(failed)
    }
}

/// Puts `provider` in place of the one with its ID, or at the end. Returns the replaced one.
fn replace(
    providers: &mut Vec<StoredProvider>,
    provider: &StoredProvider,
    replaces: bool,
    source_key: &str,
) -> Result<Option<StoredProvider>, AppError> {
    if replaces {
        let slot = providers
            .iter_mut()
            .find(|candidate| {
                candidate.id == provider.id
                    && candidate.belongs_to(&provider.cluster_context, source_key)
            })
            .ok_or_else(not_registered)?;
        return Ok(Some(std::mem::replace(slot, provider.clone())));
    }
    if providers.len() >= MAX_PROVIDERS {
        return Err(invalid("At most 50 metrics providers can be registered."));
    }
    providers.push(provider.clone());
    Ok(None)
}
