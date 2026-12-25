//! All filesystem access is explicit. Default stores are memory-only.
mod tauri_import;

use super::Document;
use crate::workspaces::SavedKind;
use kubecove_lib::models::{AppError, AppErrorKind};
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions, TryLockError},
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
};

enum LockError {
    Busy,
    Io(std::io::Error),
}

/// Resolves the active kubeconfig source key.
pub type SourceResolver = fn() -> Result<String, AppError>;

fn active_source() -> Result<String, AppError> {
    kubecove_lib::commands::ClusterAccess::resolve(None)
        .map(|access| access.source_key().to_owned())
}

pub struct Store {
    directory: Option<PathBuf>,
    memory: Mutex<Document>,
    legacy_file: Option<PathBuf>,
    migration_diagnostic: Mutex<Option<String>>,
    source: SourceResolver,
}
impl Default for Store {
    fn default() -> Self {
        Self {
            directory: None,
            memory: Mutex::default(),
            legacy_file: None,
            migration_diagnostic: Mutex::default(),
            source: active_source,
        }
    }
}
impl Store {
    pub fn file(directory: PathBuf) -> Self {
        Self {
            directory: Some(directory),
            ..Self::default()
        }
    }
    /// Replaces how the Tauri import resolves the kubeconfig source that scopes
    /// migrated port-forward presets. Native hydration uses `active_source`.
    pub fn with_source_resolver(mut self, resolver: SourceResolver) -> Self {
        self.source = resolver;
        self
    }
    pub fn set_legacy_file(&mut self, path: PathBuf) {
        self.legacy_file = Some(path);
    }
    pub fn last_migration_diagnostic(&self) -> Option<String> {
        self.migration_diagnostic
            .lock()
            .ok()
            .and_then(|slot| slot.clone())
    }
    fn set_migration_diagnostic(&self, message: Option<String>) {
        if let Some(ref text) = message {
            eprintln!("KubeCove Tauri migration: {text}");
        }
        if let Ok(mut slot) = self.migration_diagnostic.lock() {
            *slot = message;
        }
    }
    pub fn clear_memory(&self) -> Result<(), AppError> {
        if self.directory.is_some() {
            return Err(invalid());
        }
        *self.memory.lock().map_err(|_| invalid())? = Document::default();
        Ok(())
    }
    /// Drops the workspaces of a store in memory and keeps its settings.
    pub fn forget_workspaces(&self) -> Result<(), AppError> {
        if self.directory.is_some() {
            return Err(invalid());
        }
        self.memory
            .lock()
            .map_err(|_| invalid())?
            .forget_workspaces();
        Ok(())
    }
    pub fn load(&self) -> Result<Document, AppError> {
        let Some(directory) = &self.directory else {
            return Ok(self.memory.lock().map_err(|_| invalid())?.clone());
        };
        let (document, _) = self.load_unlocked(directory)?;
        if self.has_import_work(directory, &document) {
            return self.load_with_import(directory);
        }
        Ok(document)
    }
    fn load_unlocked(&self, directory: &Path) -> Result<(Document, HashSet<String>), AppError> {
        match fs::read(directory.join("live-sessions.json")) {
            Ok(bytes) => decode_with_keys(&bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => match &self.legacy_file {
                Some(path) => match fs::read(path) {
                    Ok(bytes) => decode_with_keys(&bytes),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        Ok((Document::default(), HashSet::new()))
                    }
                    Err(_) => Err(io_error()),
                },
                None => Ok((Document::default(), HashSet::new())),
            },
            Err(_) => Err(io_error()),
        }
    }
    pub fn save(&self, mut document: Document) -> Result<Document, AppError> {
        validate(&document)?;
        let mut memory = self.memory.lock().map_err(|_| invalid())?;
        let Some(directory) = &self.directory else {
            if document.revision != memory.revision {
                return Err(conflict());
            }
            document.revision = document.revision.checked_add(1).ok_or_else(invalid)?;
            *memory = document.clone();
            return Ok(document);
        };
        fs::create_dir_all(directory).map_err(|_| io_error())?;
        let _lock = acquire_lock(directory).map_err(|_| io_error())?;
        // Re-read under the process-shared lock. A corrupt/future document blocks writes.
        if self.load_unlocked(directory)?.0.revision != document.revision {
            return Err(conflict());
        }
        document.revision = document.revision.checked_add(1).ok_or_else(invalid)?;
        write_atomic(directory, &document)?;
        *memory = document.clone();
        Ok(document)
    }
}
fn acquire_lock(directory: &Path) -> Result<File, LockError> {
    let mut options = OpenOptions::new();
    options.create(true).truncate(false).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let lock = options
        .open(directory.join("live-sessions.lock"))
        .map_err(LockError::Io)?;
    lock.try_lock().map_err(|error| match error {
        TryLockError::WouldBlock => LockError::Busy,
        TryLockError::Error(io) => LockError::Io(io),
    })?;
    Ok(lock)
}
fn write_atomic(directory: &Path, document: &Document) -> Result<(), AppError> {
    let bytes = serde_json::to_vec_pretty(document).map_err(|_| invalid())?;
    let staged = directory.join(format!("live-sessions.{}.tmp", std::process::id()));
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&staged).map_err(|_| io_error())?;
    let result = (|| {
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&staged, directory.join("live-sessions.json"))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&staged);
        return Err(io_error());
    }
    Ok(())
}
fn decode_with_keys(bytes: &[u8]) -> Result<(Document, HashSet<String>), AppError> {
    let value: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    reject_credentials(&value)?;
    let versioned = value.get("version").is_some();
    let is_legacy = !versioned
        && ["presets", "autoStart", "keep"]
            .iter()
            .any(|key| value.get(key).is_some());
    let mut existing_pref_keys = HashSet::new();
    if is_legacy {
        if value.get("autoStart").is_some() {
            existing_pref_keys.insert("autoStartSavedPortForwards".into());
        }
        if value.get("keep").is_some() {
            existing_pref_keys.insert("keepLiveSessionsOnWorkspaceSwitch".into());
        }
    } else if let Some(prefs) = value
        .get("preferences")
        .and_then(serde_json::Value::as_object)
    {
        existing_pref_keys.extend(prefs.keys().cloned());
    }
    let mut document: Document = if is_legacy {
        #[derive(Default, serde::Deserialize)]
        #[serde(default, rename_all = "camelCase", deny_unknown_fields)]
        struct Legacy {
            presets: std::collections::HashMap<String, Vec<super::SavedForward>>,
            auto_start: bool,
            keep: bool,
        }
        let legacy: Legacy = serde_json::from_value(value).map_err(|_| invalid())?;
        Document {
            preferences: super::Preferences {
                auto_start_saved_port_forwards: legacy.auto_start,
                keep_live_sessions_on_workspace_switch: legacy.keep,
                ..Default::default()
            },
            saved_forward_presets: legacy.presets,
            ..Default::default()
        }
    } else {
        serde_json::from_value(value).map_err(|_| invalid())?
    };
    // The new-document default is the current version; a stored document
    // without one predates version 2.
    if !versioned {
        document.version = 1;
    }
    match document.version {
        0 | 1 => {
            restore_kind_identities(&mut document);
            document.version = 2;
        }
        2 => {}
        _ => {
            return Err(AppError::new(
                "Native preferences use an unsupported version. The file was preserved.",
                AppErrorKind::Validation,
            ));
        }
    }
    validate(&document)?;
    Ok((document, existing_pref_keys))
}
/// Version 1 saved only kind names. An import kept its document, whose kinds
/// carry the API identity; when the saved names are exactly that document's
/// kinds, take them. Other names stay as they are.
fn restore_kind_identities(document: &mut Document) {
    for workspace in &mut document.workspaces {
        let Some(kinds) = document
            .workspace_documents
            .get(&workspace.id)
            .and_then(|retained| {
                crate::workspaces::transfer::scope_kinds(&retained["spec"]["scope"]).ok()
            })
        else {
            continue;
        };
        if kinds
            .iter()
            .map(SavedKind::label)
            .eq(workspace.kinds.iter().map(SavedKind::label))
        {
            workspace.kinds = kinds;
        }
    }
}
fn validate(document: &Document) -> Result<(), AppError> {
    if document.version != 2 {
        return Err(invalid());
    }
    let lanes = &document.preferences.resource_kind_lanes;
    let mut seen = std::collections::HashSet::new();
    for kind in lanes.first.iter().chain(&lanes.normal).chain(&lanes.last) {
        if kind.trim().is_empty() || !seen.insert(kind) {
            return Err(invalid());
        }
    }
    if !seen.iter().any(|s| s.as_str() == "*") {
        return Err(invalid());
    }
    let mut ids = std::collections::HashSet::new();
    for workspace in &document.workspaces {
        if workspace.name.trim().is_empty()
            || workspace.context.trim().is_empty()
            || !ids.insert(workspace.id)
            || workspace.id == u64::MAX
            || workspace.updated == u64::MAX
        {
            return Err(invalid());
        }
    }
    for (id, value) in &document.workspace_documents {
        if !ids.contains(id) || crate::workspaces::transfer::parse(&value.to_string()).is_err() {
            return Err(invalid());
        }
        reject_credentials(value)?;
    }
    for (id, entries) in &document.workspace_entry_points {
        if !ids.contains(id)
            || entries
                .pinned
                .iter()
                .chain(&entries.recent)
                .any(|entry| !entry.valid())
        {
            return Err(invalid());
        }
    }
    for view in document.named_views.values().flatten() {
        reject_credentials(view)?;
    }
    for profile in &document.preferences.argo_profiles {
        if profile.id.trim().is_empty() {
            return Err(invalid());
        }
        match &profile.endpoint {
            super::Endpoint::ExternalHttps { url } => {
                let parsed = reqwest::Url::parse(url).map_err(|_| invalid())?;
                if parsed.scheme() != "https"
                    || !parsed.username().is_empty()
                    || parsed.password().is_some()
                    || parsed.query().is_some()
                    || parsed.fragment().is_some()
                {
                    return Err(invalid());
                }
            }
            super::Endpoint::ServiceTunnel {
                namespace,
                service_name,
                service_port,
                scheme,
                ..
            } => {
                if namespace.trim().is_empty()
                    || service_name.trim().is_empty()
                    || *service_port == 0
                    || !matches!(scheme.as_str(), "http" | "https")
                {
                    return Err(invalid());
                }
            }
        }
    }
    Ok(())
}
fn reject_credentials(value: &serde_json::Value) -> Result<(), AppError> {
    match value {
        serde_json::Value::Object(fields) => {
            for (key, value) in fields {
                if matches!(
                    key.to_ascii_lowercase().as_str(),
                    "token"
                        | "password"
                        | "secret"
                        | "client-key-data"
                        | "client-certificate-data"
                        | "certificate-authority-data"
                        | "kubeconfig"
                ) {
                    return Err(invalid());
                }
                reject_credentials(value)?;
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                reject_credentials(item)?;
            }
        }
        _ => {}
    }
    Ok(())
}
fn invalid() -> AppError {
    AppError::new(
        "Invalid native preferences. The existing file was preserved.",
        AppErrorKind::Validation,
    )
}
fn io_error() -> AppError {
    AppError::new(
        "Could not read or save native preferences. Changes are unsaved.",
        AppErrorKind::Io,
    )
}
fn conflict() -> AppError {
    AppError::new(
        "Native preferences changed in another instance. Reopen the app before saving.",
        AppErrorKind::Validation,
    )
}
