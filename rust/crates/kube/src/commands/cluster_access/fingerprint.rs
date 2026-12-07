//! Credential-safe resolved-connection fingerprinting (ADR 0024 / #836).
//!
//! Binds a reviewed action to the resolved cluster endpoint, TLS trust/client
//! material, context mapping, and principal configuration from the same
//! kubeconfig snapshot used to build the client, without storing, returning,
//! or logging kubeconfig contents, tokens, client keys, certificates, or
//! exec-plugin output.

#[cfg(any(feature = "test-support", test))]
use super::{ClusterAccess, Source};
#[cfg(any(feature = "test-support", test))]
use crate::commands::helpers::forwarded_bearer::forwarded_bearer_enabled;
use crate::commands::helpers::session_scope::SessionScope;
use crate::models::{AppError, AppErrorKind};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use kube::config::{AuthInfo, Cluster, Context, ExecConfig, ExecInteractiveMode, Kubeconfig};
use ring::digest::{Context as Sha256Context, SHA256};
use serde::Deserialize;
use std::{fmt, fs};

const FINGERPRINT_DOMAIN: &[u8] = b"kubecove-connection-fingerprint-v1";
const BEARER_PRINCIPAL_DOMAIN: &[u8] = b"kubecove-forwarded-bearer-principal-v1";

/// Opaque SHA-256 digest of a resolved Kubernetes connection.
///
/// Never exposes underlying kubeconfig fields, tokens, keys, or certificates.
#[derive(Clone, PartialEq, Eq)]
pub struct ConnectionFingerprint([u8; 32]);

impl ConnectionFingerprint {
    #[cfg(any(feature = "test-support", test))]
    pub fn from_test_seed(seed: &str) -> Self {
        let mut hasher = Sha256Context::new(&SHA256);
        hash_bytes(&mut hasher, FINGERPRINT_DOMAIN);
        hash_str(&mut hasher, "test-seed");
        hash_str(&mut hasher, seed);
        finish(hasher)
    }
}

impl fmt::Debug for ConnectionFingerprint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "ConnectionFingerprint({:02x}{:02x}{:02x}{:02x}...)",
            self.0[0], self.0[1], self.0[2], self.0[3]
        )
    }
}

#[derive(Deserialize)]
struct JwtPrincipalClaims {
    #[serde(default)]
    iss: Option<String>,
    #[serde(default)]
    sub: Option<String>,
    #[serde(default)]
    preferred_username: Option<String>,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    groups: Option<Vec<String>>,
}

#[cfg(any(feature = "test-support", test))]
impl ClusterAccess {
    /// Computes a credential-safe fingerprint of the resolved connection for
    /// `cluster_context` without invoking exec plugins or contacting the cluster.
    pub fn connection_fingerprint(
        &self,
        cluster_context: &str,
    ) -> Result<ConnectionFingerprint, AppError> {
        let forwarded = forwarded_bearer_enabled();
        let scope = SessionScope::current();
        match &self.source {
            Source::Kubeconfig(source) => {
                let kubeconfig = source.read_kubeconfig_for_operation()?;
                let (fingerprint, _) = fingerprint_kubeconfig_with_principal(
                    &self.source_key,
                    cluster_context,
                    &kubeconfig,
                    forwarded,
                    scope.as_deref(),
                )?;
                Ok(fingerprint)
            }
            #[cfg(feature = "test-support")]
            Source::Fixed(fixed) => fixed_connection_fingerprint(
                &self.source_key,
                cluster_context,
                &fixed.connection_tag(),
                forwarded,
                scope.as_deref(),
            ),
        }
    }
}

#[cfg(feature = "test-support")]
pub(super) fn fixed_connection_fingerprint(
    source_key: &str,
    cluster_context: &str,
    tag: &str,
    forwarded_bearer: bool,
    scope: Option<&SessionScope>,
) -> Result<ConnectionFingerprint, AppError> {
    let mut hasher = fixed_hasher(source_key, cluster_context, tag);
    if forwarded_bearer {
        let principal = forwarded_bearer_principal_digest(scope)?;
        hash_str(&mut hasher, "forwarded-bearer");
        hash_bytes(&mut hasher, &principal);
    }
    Ok(finish(hasher))
}

#[cfg(feature = "test-support")]
fn fixed_hasher(source_key: &str, cluster_context: &str, tag: &str) -> Sha256Context {
    let mut hasher = Sha256Context::new(&SHA256);
    hash_bytes(&mut hasher, FINGERPRINT_DOMAIN);
    hash_str(&mut hasher, "fixed");
    hash_str(&mut hasher, source_key);
    hash_str(&mut hasher, cluster_context);
    hash_str(&mut hasher, tag);
    hasher
}

#[cfg(feature = "test-support")]
pub(super) fn fixed_fingerprint(
    source_key: &str,
    cluster_context: &str,
    tag: &str,
) -> ConnectionFingerprint {
    finish(fixed_hasher(source_key, cluster_context, tag))
}

pub(crate) fn fingerprint_kubeconfig_with_principal(
    source_key: &str,
    cluster_context: &str,
    kubeconfig: &Kubeconfig,
    forwarded_bearer: bool,
    scope: Option<&SessionScope>,
) -> Result<(ConnectionFingerprint, Option<[u8; 32]>), AppError> {
    let context = find_context(kubeconfig, cluster_context)?;
    let cluster = find_cluster(kubeconfig, &context.cluster)?;

    let mut hasher = Sha256Context::new(&SHA256);
    hash_bytes(&mut hasher, FINGERPRINT_DOMAIN);
    hash_str(&mut hasher, "kubeconfig");
    hash_str(&mut hasher, source_key);
    hash_str(&mut hasher, cluster_context);

    hash_context(&mut hasher, context);
    hash_cluster(&mut hasher, cluster)?;

    let bound_principal = if forwarded_bearer {
        let principal = forwarded_bearer_principal_digest(scope)?;
        hash_str(&mut hasher, "forwarded-bearer");
        hash_bytes(&mut hasher, &principal);
        Some(principal)
    } else {
        hash_str(&mut hasher, "kubeconfig-auth");
        match context.user.as_deref() {
            Some(user_name) => {
                hash_str(&mut hasher, "user-named");
                hash_str(&mut hasher, user_name);
                if let Some(auth_info) = find_auth_info(kubeconfig, user_name) {
                    hash_str(&mut hasher, "auth-present");
                    hash_auth_info(&mut hasher, auth_info)?;
                } else {
                    hash_str(&mut hasher, "auth-missing");
                }
            }
            None => {
                hash_str(&mut hasher, "user-none");
            }
        }
        None
    };

    Ok((finish(hasher), bound_principal))
}

/// Computes the principal digest for a raw forwarded-bearer `Authorization`
/// header under `credential_namespace`. Shared by fingerprinting and
/// per-request dispatch validation in `BoundForwardedBearerLayer`.
pub(crate) fn forwarded_bearer_token_digest(
    credential_namespace: Option<&str>,
    raw_header: &str,
) -> [u8; 32] {
    let token = raw_header.strip_prefix("Bearer ").unwrap_or(raw_header);
    let mut hasher = Sha256Context::new(&SHA256);
    hash_bytes(&mut hasher, BEARER_PRINCIPAL_DOMAIN);
    hash_opt_str(&mut hasher, credential_namespace);
    if let Some(claims) = parse_jwt_principal(token) {
        hash_str(&mut hasher, "jwt-principal");
        hash_opt_str(&mut hasher, claims.iss.as_deref());
        hash_opt_str(&mut hasher, claims.sub.as_deref());
        hash_opt_str(&mut hasher, claims.preferred_username.as_deref());
        hash_opt_str(&mut hasher, claims.email.as_deref());
        match claims.groups {
            Some(mut groups) => {
                groups.sort_unstable();
                hash_opt_str_slice(&mut hasher, Some(&groups));
            }
            None => hash_opt_str_slice(&mut hasher, None),
        }
    } else if credential_namespace.is_some() {
        // Verified session principal is bound via credential_namespace; allow
        // opaque token rotation within that same session principal.
        hash_str(&mut hasher, "scoped-opaque");
    } else {
        // Without a verified namespace or JWT principal, bind the token digest
        // so swapping an opaque token cannot silently change identity.
        hash_str(&mut hasher, "unscoped-opaque");
        hash_str(&mut hasher, token);
    }
    finish_bytes(hasher)
}

fn forwarded_bearer_principal_digest(scope: Option<&SessionScope>) -> Result<[u8; 32], AppError> {
    let scope = scope.ok_or_else(|| {
        AppError::new(
            "Kubernetes request outside a signed-in session",
            AppErrorKind::Forbidden,
        )
    })?;
    let header = scope.bearer_slot().get().ok_or_else(|| {
        AppError::new(
            "forwarded Kubernetes credential is missing or expired; sign in and review the action again",
            AppErrorKind::Forbidden,
        )
    })?;
    let raw_header = header.to_str().map_err(|_| {
        AppError::new(
            "forwarded Kubernetes credential header is invalid",
            AppErrorKind::Forbidden,
        )
    })?;
    Ok(forwarded_bearer_token_digest(
        scope.credential_namespace(),
        raw_header,
    ))
}

fn find_context<'a>(
    kubeconfig: &'a Kubeconfig,
    cluster_context: &str,
) -> Result<&'a Context, AppError> {
    kubeconfig
        .contexts
        .iter()
        .find(|entry| entry.name == cluster_context)
        .and_then(|entry| entry.context.as_ref())
        .ok_or_else(|| {
            AppError::new(
                format!("kubeconfig context '{cluster_context}' was not found"),
                AppErrorKind::Kubeconfig,
            )
        })
}

fn find_cluster<'a>(
    kubeconfig: &'a Kubeconfig,
    cluster_name: &str,
) -> Result<&'a Cluster, AppError> {
    kubeconfig
        .clusters
        .iter()
        .find(|entry| entry.name == cluster_name)
        .and_then(|entry| entry.cluster.as_ref())
        .ok_or_else(|| {
            AppError::new(
                format!("kubeconfig cluster '{cluster_name}' was not found"),
                AppErrorKind::Kubeconfig,
            )
        })
}

fn find_auth_info<'a>(kubeconfig: &'a Kubeconfig, user_name: &str) -> Option<&'a AuthInfo> {
    kubeconfig
        .auth_infos
        .iter()
        .find(|entry| entry.name == user_name)
        .and_then(|entry| entry.auth_info.as_ref())
}

fn hash_context(hasher: &mut Sha256Context, context: &Context) {
    hash_str(hasher, &context.cluster);
    hash_opt_str(hasher, context.user.as_deref());
    hash_opt_str(hasher, context.namespace.as_deref());
}

fn hash_cluster(hasher: &mut Sha256Context, cluster: &Cluster) -> Result<(), AppError> {
    hash_opt_str(hasher, cluster.server.as_deref());
    hash_opt_str(hasher, cluster.tls_server_name.as_deref());
    hash_opt_bool(hasher, cluster.insecure_skip_tls_verify);
    hash_opt_file_material(
        hasher,
        cluster.certificate_authority.as_deref(),
        "certificate-authority",
    )?;
    hash_opt_str(hasher, cluster.certificate_authority_data.as_deref());
    hash_opt_str(hasher, cluster.proxy_url.as_deref());
    hash_opt_bool(hasher, cluster.disable_compression);
    match &cluster.extensions {
        Some(extensions) => {
            let encoded = serde_json::to_vec(extensions).map_err(|_| {
                AppError::new(
                    "failed to fingerprint kubeconfig cluster extensions",
                    AppErrorKind::Kubeconfig,
                )
            })?;
            hasher.update(&[1]);
            hash_bytes(hasher, &encoded);
        }
        None => hasher.update(&[0]),
    }
    Ok(())
}

fn hash_auth_info(hasher: &mut Sha256Context, auth: &AuthInfo) -> Result<(), AppError> {
    let serialized_secrets = serde_json::to_value(auth).map_err(|_| {
        AppError::new(
            "failed to fingerprint kubeconfig credentials",
            AppErrorKind::Kubeconfig,
        )
    })?;
    let secret_field = |key: &str| {
        serialized_secrets
            .get(key)
            .and_then(serde_json::Value::as_str)
    };
    hash_opt_str(hasher, auth.username.as_deref());
    hash_opt_str(hasher, secret_field("password"));
    hash_opt_str(hasher, secret_field("token"));
    // Bind the token_file path only so editing the kubeconfig path invalidates
    // the review while projected ServiceAccount token rotation on disk stays valid.
    hash_opt_str(hasher, auth.token_file.as_deref());
    hash_opt_file_material(
        hasher,
        auth.client_certificate.as_deref(),
        "client-certificate",
    )?;
    hash_opt_str(hasher, auth.client_certificate_data.as_deref());
    hash_opt_file_material(hasher, auth.client_key.as_deref(), "client-key")?;
    hash_opt_str(hasher, secret_field("client-key-data"));
    hash_opt_str(hasher, auth.impersonate.as_deref());
    hash_opt_str(hasher, auth.impersonate_uid.as_deref());
    hash_opt_str_slice(hasher, auth.impersonate_groups.as_deref());
    hash_impersonate_extra(hasher, auth.impersonate_user_extra.as_ref());

    match &auth.auth_provider {
        Some(provider) => {
            hash_str(hasher, "auth-provider-some");
            hash_str(hasher, &provider.name);
            let mut entries: Vec<(&str, &str)> = provider
                .config
                .iter()
                .map(|(key, value)| (key.as_str(), value.as_str()))
                .collect();
            entries.sort_unstable();
            hash_len(hasher, entries.len());
            for (key, value) in entries {
                hash_str(hasher, key);
                hash_str(hasher, value);
            }
        }
        None => hash_str(hasher, "auth-provider-none"),
    }

    match &auth.exec {
        Some(exec) => {
            hash_str(hasher, "exec-some");
            hash_exec_config(hasher, exec);
        }
        None => hash_str(hasher, "exec-none"),
    }
    Ok(())
}

fn hash_opt_file_material(
    hasher: &mut Sha256Context,
    path: Option<&str>,
    label: &str,
) -> Result<(), AppError> {
    if let Some(path) = path {
        let bytes = fs::read(path).map_err(|_| {
            AppError::new(
                format!("failed to read kubeconfig {label} file while binding review"),
                AppErrorKind::Kubeconfig,
            )
        })?;
        hasher.update(&[1]);
        hash_str(hasher, path);
        hash_bytes(hasher, &bytes);
    } else {
        hasher.update(&[0]);
    }
    Ok(())
}

fn hash_exec_config(hasher: &mut Sha256Context, exec: &ExecConfig) {
    hash_opt_str(hasher, exec.api_version.as_deref());
    hash_opt_str(hasher, exec.command.as_deref());
    hash_opt_str_slice(hasher, exec.args.as_deref());
    // Hash env entries in original order because duplicate env var overrides
    // are last-write-wins in the spawned credential plugin process.
    match &exec.env {
        Some(vars) => {
            hash_str(hasher, "env-some");
            hash_len(hasher, vars.len());
            for map in vars {
                hash_opt_str(hasher, map.get("name").map(String::as_str));
                hash_opt_str(hasher, map.get("value").map(String::as_str));
            }
        }
        None => hash_str(hasher, "env-none"),
    }
    hash_opt_str_slice(hasher, exec.drop_env.as_deref());
    hash_opt_str(hasher, exec.install_hint.as_deref());
    hash_opt_str(
        hasher,
        exec.interactive_mode.as_ref().map(|mode| match mode {
            ExecInteractiveMode::Never => "never",
            ExecInteractiveMode::IfAvailable => "if-available",
            ExecInteractiveMode::Always => "always",
        }),
    );
    hash_opt_bool(hasher, Some(exec.provide_cluster_info));
}

fn hash_impersonate_extra(
    hasher: &mut Sha256Context,
    extra: Option<&std::collections::HashMap<String, Vec<String>>>,
) {
    match extra {
        Some(map) => {
            hash_str(hasher, "extra-some");
            let mut keys: Vec<&str> = map.keys().map(String::as_str).collect();
            keys.sort_unstable();
            hash_len(hasher, keys.len());
            for key in keys {
                hash_str(hasher, key);
                if let Some(values) = map.get(key) {
                    hash_str_slice(hasher, values);
                }
            }
        }
        None => hash_str(hasher, "extra-none"),
    }
}

fn parse_jwt_principal(token: &str) -> Option<JwtPrincipalClaims> {
    let mut parts = token.split('.');
    let _header = parts.next()?;
    let payload = parts.next()?;
    let _signature = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let decoded = URL_SAFE_NO_PAD.decode(payload).ok()?;
    let claims: JwtPrincipalClaims = serde_json::from_slice(&decoded).ok()?;
    if claims.iss.is_none()
        && claims.sub.is_none()
        && claims.preferred_username.is_none()
        && claims.email.is_none()
        && claims.groups.is_none()
    {
        return None;
    }
    Some(claims)
}

fn finish(hasher: Sha256Context) -> ConnectionFingerprint {
    ConnectionFingerprint(finish_bytes(hasher))
}

fn finish_bytes(hasher: Sha256Context) -> [u8; 32] {
    let digest = hasher.finish();
    let mut bytes = [0u8; 32];
    bytes.copy_from_slice(digest.as_ref());
    bytes
}

fn hash_bytes(hasher: &mut Sha256Context, bytes: &[u8]) {
    hash_len(hasher, bytes.len());
    hasher.update(bytes);
}

fn hash_str(hasher: &mut Sha256Context, value: &str) {
    hash_bytes(hasher, value.as_bytes());
}

fn hash_opt_str(hasher: &mut Sha256Context, value: Option<&str>) {
    match value {
        Some(text) => {
            hasher.update(&[1]);
            hash_str(hasher, text);
        }
        None => hasher.update(&[0]),
    }
}

fn hash_opt_bool(hasher: &mut Sha256Context, value: Option<bool>) {
    match value {
        Some(true) => hasher.update(&[2]),
        Some(false) => hasher.update(&[1]),
        None => hasher.update(&[0]),
    }
}

fn hash_opt_str_slice(hasher: &mut Sha256Context, values: Option<&[String]>) {
    match values {
        Some(slice) => {
            hasher.update(&[1]);
            hash_str_slice(hasher, slice);
        }
        None => hasher.update(&[0]),
    }
}

fn hash_str_slice(hasher: &mut Sha256Context, values: &[String]) {
    hash_len(hasher, values.len());
    for value in values {
        hash_str(hasher, value);
    }
}

fn hash_len(hasher: &mut Sha256Context, len: usize) {
    hasher.update(&(len as u64).to_be_bytes());
}

#[cfg(test)]
#[path = "fingerprint_tests.rs"]
mod fingerprint_tests;
