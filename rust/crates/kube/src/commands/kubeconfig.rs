use super::helpers::credential_mode::{CredentialMode, credential_mode};
use crate::models::AppErrorKind;
use crate::models::{AppError, ClusterContext};
use kube::{
    Config,
    config::{KubeConfigOptions, Kubeconfig},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashSet, hash_map::DefaultHasher},
    env,
    ffi::OsString,
    fs,
    hash::{Hash, Hasher},
    path::PathBuf,
    sync::{OnceLock, RwLock},
};

pub const DEFAULT_KUBECONFIG_ENV_VAR: &str = "KUBECONFIG";
const SETTINGS_FILE_NAME: &str = "kubeconfig-sources.json";
#[cfg(any(feature = "pinned-kubeconfig", feature = "test-support", test))]
const E2E_KUBECONFIG_SOURCE_ENV_VAR: &str = "KUBECOVE_E2E_KUBECONFIG_SOURCE";

static SETTINGS_PATH: OnceLock<PathBuf> = OnceLock::new();
// In-memory copy of the persisted sources file. Every request resolves cluster
// access from it, so reading the settings JSON from disk each time is pure
// overhead; the file is only ever written through save_persisted_sources.
static SETTINGS_CACHE: RwLock<Option<PersistedKubeconfigSources>> = RwLock::new(None);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KubeconfigPathEntry {
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KubeconfigSourceWarning {
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub message: String,
}

/// A merged kubeconfig and the files it was read from, in merge order.
pub(crate) struct LoadedKubeconfig {
    pub(crate) kubeconfig: Kubeconfig,
    pub(crate) warnings: Vec<KubeconfigSourceWarning>,
    pub(crate) files: Vec<PathBuf>,
}

/// The files and user entry behind a context's config, for naming a failed
/// sign-in (ADR 0038).
#[derive(Default)]
pub(crate) struct KubeconfigOrigin {
    pub(crate) files: Vec<PathBuf>,
    pub(crate) user: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KubeconfigSourcesSummary {
    pub kubeconfig_env_var: String,
    pub paths: Vec<KubeconfigPathEntry>,
    pub source_key: String,
    pub source_label: String,
    pub show_source_labels: bool,
    pub warnings: Vec<KubeconfigSourceWarning>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedKubeconfigSources {
    kubeconfig_env_var: String,
    paths: Vec<String>,
    show_source_labels: bool,
}

impl Default for PersistedKubeconfigSources {
    fn default() -> Self {
        Self {
            kubeconfig_env_var: default_kubeconfig_env_var(),
            paths: Vec::new(),
            show_source_labels: true,
        }
    }
}

/// Whether a source whose configured paths all fail to load may fall back to
/// the default kubeconfig. Cluster-changing intents refuse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fallback {
    Allow,
    Refuse,
}

/// The kubeconfig files one request reads: an environment variable's path
/// list, or standard discovery when it is empty, followed by app-added paths.
/// Only cluster access builds one; see `cluster_access`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct KubeconfigSource {
    env_var: String,
    app_paths: Vec<PathBuf>,
    show_source_labels: bool,
    read_env: bool,
}

impl KubeconfigSource {
    /// The persisted source settings, with `env_var` naming the environment
    /// variable instead of the configured one when given.
    pub(crate) fn from_persisted(env_var: Option<&str>) -> Result<Self, AppError> {
        #[cfg(feature = "pinned-kubeconfig")]
        if crate::e2e::is_enabled() {
            return Ok(Self::from_e2e_path(crate::e2e::kubeconfig_path()?));
        }
        let settings = load_persisted_sources()?;
        let env_var = env_var.unwrap_or(settings.kubeconfig_env_var.as_str());
        Self::from_settings(Some(env_var), settings.paths, settings.show_source_labels)
    }

    pub(crate) fn from_settings(
        env_var: Option<&str>,
        paths: Vec<String>,
        show_source_labels: bool,
    ) -> Result<Self, AppError> {
        let env_var = normalize_env_var(env_var);
        validate_env_var_name(&env_var)?;
        Ok(Self {
            env_var,
            app_paths: normalize_paths(paths)
                .into_iter()
                .map(PathBuf::from)
                .collect(),
            show_source_labels,
            read_env: true,
        })
    }

    #[cfg(any(feature = "pinned-kubeconfig", feature = "test-support", test))]
    pub(crate) fn from_e2e_path(path: PathBuf) -> Self {
        Self {
            env_var: E2E_KUBECONFIG_SOURCE_ENV_VAR.to_string(),
            app_paths: vec![path],
            show_source_labels: false,
            read_env: false,
        }
    }

    /// Fails when configured sources exist but none load. Cluster-changing
    /// intents check this before client-cache lookups, so a client cached from
    /// the default fallback is never reused by them.
    pub(crate) fn ensure_configured_sources_load(&self) -> Result<(), AppError> {
        if self.configured_paths().is_some() {
            self.read_configured_kubeconfig(Fallback::Refuse)?;
        }
        Ok(())
    }

    pub(crate) fn key(&self) -> String {
        let mut hasher = DefaultHasher::new();
        self.env_var.hash(&mut hasher);
        let selected_env_value = self.read_env.then(|| env::var_os(&self.env_var)).flatten();
        selected_env_value
            .as_ref()
            .map(|value| value.to_string_lossy().into_owned())
            .hash(&mut hasher);
        if self.read_env
            && selected_env_value
                .clone()
                .and_then(split_non_empty_paths)
                .is_none()
        {
            for configured in standard_kubeconfig_paths() {
                configured.path.hash(&mut hasher);
            }
        }
        for path in &self.app_paths {
            path.to_string_lossy().hash(&mut hasher);
        }
        format!("kubeconfigSource={:016x}", hasher.finish())
    }

    pub(crate) fn label(&self) -> String {
        let count = self.configured_path_count();
        if count == 0 {
            self.env_var.clone()
        } else {
            format!(
                "{} + {} {}",
                self.env_var,
                count,
                if count == 1 { "path" } else { "paths" }
            )
        }
    }

    pub(crate) fn env_var(&self) -> &str {
        &self.env_var
    }

    pub(crate) fn show_source_labels(&self) -> bool {
        self.show_source_labels
    }

    fn configured_path_count(&self) -> usize {
        self.custom_env_value_paths().map_or(0, |paths| paths.len()) + self.app_paths.len()
    }

    pub(crate) fn read_kubeconfig(&self) -> Result<Kubeconfig, AppError> {
        Ok(self.read_configured_kubeconfig(Fallback::Allow)?.kubeconfig)
    }

    pub(crate) fn read_kubeconfig_for_operation(&self) -> Result<Kubeconfig, AppError> {
        Ok(self
            .read_configured_kubeconfig(Fallback::Refuse)?
            .kubeconfig)
    }

    pub(crate) async fn config_for_context(
        &self,
        cluster_context: &str,
        fallback: Fallback,
    ) -> Result<(Config, KubeconfigOrigin), AppError> {
        let options = KubeConfigOptions {
            context: Some(cluster_context.to_string()),
            ..Default::default()
        };
        let loaded = self.read_configured_kubeconfig(fallback)?;
        let origin = KubeconfigOrigin {
            user: loaded
                .kubeconfig
                .contexts
                .iter()
                .find(|named| named.name == cluster_context)
                .and_then(|named| named.context.as_ref()?.user.clone()),
            files: loaded.files,
        };
        let mut config = Config::from_custom_kubeconfig(loaded.kubeconfig, &options)
            .await
            .map_err(AppError::from)?;
        // The signed-in user's token replaces the kubeconfig's identity, and
        // the server's own credentials must never stand in for it.
        super::helpers::apply_credential_mode(&mut config, cluster_context)?;
        Ok((config, origin))
    }

    // The kubeconfig files that back this source, in the same order
    // config_for_context resolves them: selected env paths, or standard
    // discovery when that selection is empty, followed by app-added paths.
    pub(crate) fn effective_kubeconfig_paths(&self) -> Vec<PathBuf> {
        if let Some(paths) = self.configured_paths() {
            let mut paths = paths
                .into_iter()
                .map(|configured| configured.path)
                .collect::<Vec<_>>();
            // read_configured_kubeconfig falls back to the default kubeconfig
            // when no configured path loads, so changes to it must invalidate
            // cached clients too.
            if self.read_env
                && let Some(default) = default_kubeconfig_path()
                && !paths.contains(&default)
            {
                paths.push(default);
            }
            return paths;
        }
        standard_kubeconfig_files()
    }

    fn custom_env_value_paths(&self) -> Option<Vec<PathBuf>> {
        if !self.read_env {
            return None;
        }
        split_non_empty_paths(env::var_os(&self.env_var)?)
    }

    fn configured_paths(&self) -> Option<Vec<ConfiguredKubeconfigPath>> {
        let mut paths = Vec::new();
        if let Some(env_paths) = self.custom_env_value_paths() {
            paths.extend(env_paths.into_iter().map(|path| ConfiguredKubeconfigPath {
                source: ConfiguredKubeconfigPathSource::Env(self.env_var.clone()),
                path,
            }));
        } else if self.read_env && !self.app_paths.is_empty() {
            paths.extend(standard_kubeconfig_paths());
        }
        paths.extend(
            self.app_paths
                .iter()
                .cloned()
                .map(|path| ConfiguredKubeconfigPath {
                    source: ConfiguredKubeconfigPathSource::AppPath,
                    path,
                }),
        );
        (!paths.is_empty()).then_some(paths)
    }

    fn read_configured_kubeconfig(&self, fallback: Fallback) -> Result<LoadedKubeconfig, AppError> {
        // A user's identity must reach only the cluster the operator chose (ADR 0056).
        let fallback = if credential_mode() == CredentialMode::Kubeconfig {
            fallback
        } else {
            Fallback::Refuse
        };
        self.read_kubeconfig_files(fallback)
    }

    pub(super) fn read_kubeconfig_files(
        &self,
        fallback: Fallback,
    ) -> Result<LoadedKubeconfig, AppError> {
        let Some(paths) = self.configured_paths() else {
            let (kubeconfig, files) = read_standard_kubeconfig()?;
            return Ok(LoadedKubeconfig {
                kubeconfig,
                warnings: Vec::new(),
                files,
            });
        };

        let mut merged = Kubeconfig::default();
        let mut files = Vec::new();
        let mut warnings = Vec::new();
        for configured in paths {
            match Kubeconfig::read_from(&configured.path) {
                Ok(next) => {
                    merged = merge_kubeconfigs(merged, next, &self.env_var)?;
                    files.push(configured.path);
                }
                Err(_) => {
                    if let Some(warning) = configured.warning() {
                        warnings.push(warning);
                    }
                }
            }
        }

        if !files.is_empty() {
            // ADR 0035: the startup cluster rule also holds for every later read, so a
            // pinned file rewritten while the app runs cannot reach a remote cluster.
            #[cfg(feature = "pinned-kubeconfig")]
            if crate::e2e::is_enabled() {
                crate::e2e::validate_reread(&merged)?;
            }
            return Ok(LoadedKubeconfig {
                kubeconfig: merged,
                warnings,
                files,
            });
        }

        #[cfg(feature = "pinned-kubeconfig")]
        if crate::e2e::is_enabled() {
            return Err(AppError::new(
                "the isolated E2E kubeconfig became unavailable",
                AppErrorKind::Validation,
            ));
        }

        if fallback == Fallback::Refuse {
            return Err(AppError::new(
                format!(
                    "none of the configured kubeconfig sources could be loaded; refusing to fall back to the default kubeconfig: {}",
                    warnings
                        .iter()
                        .map(|warning| warning.message.as_str())
                        .collect::<Vec<_>>()
                        .join("; ")
                ),
                AppErrorKind::Kubeconfig,
            ));
        }

        read_default_kubeconfig_without_env()
            .map(|(kubeconfig, files)| LoadedKubeconfig {
                kubeconfig,
                warnings,
                files,
            })
            .map_err(|err| {
                AppError::new(
                    format!("no usable kubeconfig sources and default discovery failed: {err}"),
                    AppErrorKind::Kubeconfig,
                )
                .with_source(err)
            })
    }
}

pub fn cluster_contexts_from_kubeconfig(kubeconfig: &Kubeconfig) -> Vec<ClusterContext> {
    let current_context = kubeconfig.current_context.as_deref();

    kubeconfig
        .contexts
        .iter()
        .map(|ctx| ClusterContext {
            name: ctx.name.clone(),
            is_current: current_context == Some(ctx.name.as_str()),
        })
        .collect()
}

fn merge_kubeconfigs(
    merged: Kubeconfig,
    next: Kubeconfig,
    env_var: &str,
) -> Result<Kubeconfig, AppError> {
    merged.merge(next).map_err(|err| {
        AppError::new(format_kubeconfig_error(env_var), AppErrorKind::Kubeconfig).with_source(err)
    })
}

#[cfg(feature = "bench-support")]
pub fn kubeconfig_from_source_texts(sources: &[&str]) -> Result<Kubeconfig, AppError> {
    let mut merged = Kubeconfig::default();
    for source in sources {
        let next = Kubeconfig::from_yaml(source).map_err(|error| {
            AppError::new(
                "failed to parse a configured kubeconfig source",
                AppErrorKind::Kubeconfig,
            )
            .with_source(error)
        })?;
        merged = merge_kubeconfigs(merged, next, DEFAULT_KUBECONFIG_ENV_VAR)?;
    }
    Ok(merged)
}

pub(crate) fn normalize_env_var(env_var: Option<&str>) -> String {
    env_var
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(DEFAULT_KUBECONFIG_ENV_VAR)
        .to_string()
}

pub fn init_kubeconfig_settings_path(app_config_dir: PathBuf) {
    let _ = SETTINGS_PATH.set(app_config_dir.join(SETTINGS_FILE_NAME));
}

pub fn get_kubeconfig_sources() -> Result<KubeconfigSourcesSummary, AppError> {
    kubeconfig_sources_summary()
}

pub fn set_kubeconfig_env_var(env_var: String) -> Result<KubeconfigSourcesSummary, AppError> {
    let mut settings = load_persisted_sources()?;
    let normalized = normalize_env_var(Some(&env_var));
    validate_env_var_name(&normalized)?;
    settings.kubeconfig_env_var = normalized;
    save_persisted_sources(&settings)?;
    kubeconfig_sources_summary()
}

pub fn set_show_kubeconfig_source_labels(show: bool) -> Result<KubeconfigSourcesSummary, AppError> {
    let mut settings = load_persisted_sources()?;
    settings.show_source_labels = show;
    save_persisted_sources(&settings)?;
    kubeconfig_sources_summary()
}

pub fn add_kubeconfig_paths(paths: Vec<String>) -> Result<KubeconfigSourcesSummary, AppError> {
    let mut settings = load_persisted_sources()?;
    settings.paths = append_unique_paths(settings.paths, parse_path_input(paths));
    save_persisted_sources(&settings)?;
    kubeconfig_sources_summary()
}

pub fn remove_kubeconfig_path(path: String) -> Result<KubeconfigSourcesSummary, AppError> {
    let mut settings = load_persisted_sources()?;
    settings.paths.retain(|candidate| candidate != &path);
    save_persisted_sources(&settings)?;
    kubeconfig_sources_summary()
}

pub fn reorder_kubeconfig_paths(paths: Vec<String>) -> Result<KubeconfigSourcesSummary, AppError> {
    let mut settings = load_persisted_sources()?;
    let existing = settings.paths.iter().cloned().collect::<HashSet<_>>();
    let mut reordered = normalize_paths(paths)
        .into_iter()
        .filter(|path| existing.contains(path))
        .collect::<Vec<_>>();
    for path in settings.paths {
        if !reordered.contains(&path) {
            reordered.push(path);
        }
    }
    settings.paths = reordered;
    save_persisted_sources(&settings)?;
    kubeconfig_sources_summary()
}

fn validate_env_var_name(env_var: &str) -> Result<(), AppError> {
    let mut chars = env_var.chars();
    let Some(first) = chars.next() else {
        return Err(invalid_env_var_error());
    };
    if !(first == '_' || first.is_ascii_alphabetic()) {
        return Err(invalid_env_var_error());
    }
    if chars.any(|ch| !(ch == '_' || ch.is_ascii_alphanumeric())) {
        return Err(invalid_env_var_error());
    }
    Ok(())
}

fn invalid_env_var_error() -> AppError {
    AppError::new(
        "kubeconfig env var name must contain only ASCII letters, numbers, and underscores, and cannot start with a number",
        AppErrorKind::Validation,
    )
}

fn default_kubeconfig_env_var() -> String {
    DEFAULT_KUBECONFIG_ENV_VAR.to_string()
}

fn split_non_empty_paths(value: OsString) -> Option<Vec<PathBuf>> {
    let paths = env::split_paths(&value)
        .filter(|path| !path.as_os_str().is_empty())
        .collect::<Vec<_>>();
    if paths.is_empty() { None } else { Some(paths) }
}

fn standard_kubeconfig_paths() -> Vec<ConfiguredKubeconfigPath> {
    if let Some(paths) = env::var_os(DEFAULT_KUBECONFIG_ENV_VAR).and_then(split_non_empty_paths) {
        return paths
            .into_iter()
            .map(|path| ConfiguredKubeconfigPath {
                source: ConfiguredKubeconfigPathSource::Env(DEFAULT_KUBECONFIG_ENV_VAR.to_string()),
                path,
            })
            .collect();
    }
    default_kubeconfig_path()
        .into_iter()
        .map(|path| ConfiguredKubeconfigPath {
            source: ConfiguredKubeconfigPathSource::Default,
            path,
        })
        .collect()
}

fn format_kubeconfig_error(env_var: &str) -> String {
    format!("failed to load kubeconfig from {env_var}")
}

pub(crate) fn is_source_key(value: &str) -> bool {
    value.starts_with("kubeconfigSource=")
}

fn settings_path() -> Option<PathBuf> {
    SETTINGS_PATH.get().cloned()
}

/// Where the host keeps its settings files, once it has set the path.
pub fn settings_directory() -> Option<PathBuf> {
    settings_path()?.parent().map(PathBuf::from)
}

fn load_persisted_sources() -> Result<PersistedKubeconfigSources, AppError> {
    let Some(path) = settings_path() else {
        return Ok(PersistedKubeconfigSources::default());
    };
    if let Some(cached) = SETTINGS_CACHE.read().expect("settings cache lock").clone() {
        return Ok(cached);
    }
    let settings = if path.exists() {
        let content = fs::read_to_string(&path).map_err(|err| {
            AppError::new(
                format!("failed to read kubeconfig sources: {err}"),
                AppErrorKind::Io,
            )
            .with_source(err)
        })?;
        serde_json::from_str(&content).map_err(|err| {
            AppError::new(
                format!("failed to parse kubeconfig sources settings: {err}"),
                AppErrorKind::Validation,
            )
            .with_source(err)
        })?
    } else {
        PersistedKubeconfigSources::default()
    };
    *SETTINGS_CACHE.write().expect("settings cache lock") = Some(settings.clone());
    Ok(settings)
}

fn save_persisted_sources(settings: &PersistedKubeconfigSources) -> Result<(), AppError> {
    // Server sessions share these operator settings in every authentication mode.
    if matches!(
        super::helpers::session_scope::SessionScope::current_or_process().source_policy(),
        super::cluster_access::SourcePolicy::Operator
    ) || credential_mode() != CredentialMode::Kubeconfig
    {
        return Err(AppError::new(
            "kubeconfig sources are set by the server operator",
            AppErrorKind::UnsupportedOperation,
        ));
    }
    let Some(path) = settings_path() else {
        return Ok(());
    };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|err| {
            AppError::new(
                format!("failed to create kubeconfig sources directory: {err}"),
                AppErrorKind::Io,
            )
            .with_source(err)
        })?;
    }
    let content = serde_json::to_string_pretty(settings).map_err(|err| {
        AppError::new(
            format!("failed to serialize kubeconfig sources settings: {err}"),
            AppErrorKind::Validation,
        )
        .with_source(err)
    })?;
    fs::write(&path, content).map_err(|err| {
        AppError::new(
            format!("failed to write kubeconfig sources settings: {err}"),
            AppErrorKind::Io,
        )
        .with_source(err)
    })?;
    *SETTINGS_CACHE.write().expect("settings cache lock") = Some(settings.clone());
    Ok(())
}

fn kubeconfig_sources_summary() -> Result<KubeconfigSourcesSummary, AppError> {
    let settings = load_persisted_sources()?;
    let source = KubeconfigSource::from_settings(
        Some(&settings.kubeconfig_env_var),
        settings.paths.clone(),
        settings.show_source_labels,
    )?;
    let warnings = source
        .read_configured_kubeconfig(Fallback::Allow)
        .map_or_else(
            |err| {
                vec![KubeconfigSourceWarning {
                    source: "default".to_string(),
                    path: None,
                    message: err.message,
                }]
            },
            |loaded| loaded.warnings,
        );

    Ok(KubeconfigSourcesSummary {
        kubeconfig_env_var: source.env_var().to_string(),
        paths: settings
            .paths
            .into_iter()
            .map(|path| KubeconfigPathEntry { path })
            .collect(),
        source_key: source.key(),
        source_label: source.label(),
        show_source_labels: source.show_source_labels(),
        warnings,
    })
}

fn parse_path_input(values: Vec<String>) -> Vec<String> {
    let mut parsed = Vec::new();
    for value in values {
        for line in value.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            parsed.extend(
                env::split_paths(trimmed)
                    .filter(|path| !path.as_os_str().is_empty())
                    .map(|path| path.to_string_lossy().into_owned()),
            );
        }
    }
    normalize_paths(parsed)
}

fn normalize_paths(paths: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut normalized = Vec::new();
    for path in paths {
        let trimmed = path.trim();
        if trimmed.is_empty() || !seen.insert(trimmed.to_string()) {
            continue;
        }
        normalized.push(trimmed.to_string());
    }
    normalized
}

fn append_unique_paths(existing: Vec<String>, additions: Vec<String>) -> Vec<String> {
    let mut paths = normalize_paths(existing);
    for path in additions {
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    paths
}

fn default_kubeconfig_path() -> Option<PathBuf> {
    if let Some(home) = env::var_os("HOME") {
        return Some(PathBuf::from(home).join(".kube").join("config"));
    }
    env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .map(|home| home.join(".kube").join("config"))
}

fn read_default_kubeconfig_without_env()
-> Result<(Kubeconfig, Vec<PathBuf>), kube::config::KubeconfigError> {
    if let Some(path) = default_kubeconfig_path().filter(|path| path.exists()) {
        return Ok((Kubeconfig::read_from(&path)?, vec![path]));
    }
    read_standard_kubeconfig()
}

// Match kube-rs discovery, including the platform home directory on Windows.
// Keep the exact paths used for loading rather than reconstructing them later.
fn standard_kubeconfig_files() -> Vec<PathBuf> {
    env::var_os(DEFAULT_KUBECONFIG_ENV_VAR)
        .and_then(split_non_empty_paths)
        .unwrap_or_else(|| {
            env::home_dir()
                .map(|home| home.join(".kube").join("config"))
                .into_iter()
                .collect()
        })
}

fn read_standard_kubeconfig() -> Result<(Kubeconfig, Vec<PathBuf>), kube::config::KubeconfigError> {
    let files = standard_kubeconfig_files();
    let config = match files.as_slice() {
        [] => Kubeconfig::read()?,
        [only] => Kubeconfig::read_from(only)?,
        paths => paths
            .iter()
            .try_fold(Kubeconfig::default(), |merged, path| {
                merged.merge(Kubeconfig::read_from(path)?)
            })?,
    };
    Ok((config, files))
}

#[derive(Debug, Clone)]
struct ConfiguredKubeconfigPath {
    source: ConfiguredKubeconfigPathSource,
    path: PathBuf,
}

#[derive(Debug, Clone)]
enum ConfiguredKubeconfigPathSource {
    Env(String),
    Default,
    AppPath,
}

impl ConfiguredKubeconfigPath {
    fn warning(&self) -> Option<KubeconfigSourceWarning> {
        match &self.source {
            ConfiguredKubeconfigPathSource::Env(env_var) => Some(KubeconfigSourceWarning {
                source: "env".to_string(),
                path: None,
                message: format!("A kubeconfig path from {env_var} could not be loaded."),
            }),
            ConfiguredKubeconfigPathSource::Default if !self.path.exists() => None,
            ConfiguredKubeconfigPathSource::Default => Some(KubeconfigSourceWarning {
                source: "default".to_string(),
                path: None,
                message: "The default kubeconfig could not be loaded.".to_string(),
            }),
            ConfiguredKubeconfigPathSource::AppPath => Some(KubeconfigSourceWarning {
                source: "path".to_string(),
                path: Some(self.path.to_string_lossy().into_owned()),
                message: "This kubeconfig path could not be loaded.".to_string(),
            }),
        }
    }
}

#[cfg(test)]
#[path = "kubeconfig_tests.rs"]
mod tests;
