//! The operator's sign-in settings.
use super::validate::validate_issuer;
use crate::accounts::claims::ClaimRules;
use std::{path::PathBuf, time::Duration};

#[derive(Clone)]
pub struct OidcConfig {
    pub(super) issuer: String,
    pub(super) client_id: String,
    pub(super) secret_file: Option<PathBuf>,
    pub(super) login_timeout: Duration,
    /// The API server's `--oidc-client-id`, when ID tokens are forwarded.
    pub(super) kubernetes_audience: Option<String>,
    /// Requested beside `openid`.
    pub(super) scopes: Vec<String>,
    pub(super) claims: ClaimRules,
    /// Set for impersonation: how long groups stay valid without a renewed ID token.
    pub(super) group_staleness: Option<Duration>,
}

impl OidcConfig {
    pub fn forwards_credentials(&self) -> bool {
        self.kubernetes_audience.is_some()
    }

    /// Requests the space-separated `scopes` and reads the user's claims by `rules`.
    pub fn with_claims(mut self, scopes: &str, rules: ClaimRules) -> Result<Self, String> {
        // RFC 6749 3.3: printable ASCII except space, quote and backslash.
        if scopes.split_whitespace().any(|scope| {
            !scope
                .bytes()
                .all(|byte| byte.is_ascii_graphic() && !matches!(byte, b'"' | b'\\'))
        }) {
            return Err("OIDC scopes must be space-separated scope names".into());
        }
        self.scopes = scopes
            .split_whitespace()
            .filter(|scope| *scope != "openid")
            .map(str::to_owned)
            .collect();
        self.claims = rules;
        Ok(self)
    }

    /// Renew sign-ins for impersonation, so that no session uses groups the provider has
    /// not confirmed for `staleness`.
    #[must_use]
    pub fn with_group_staleness(mut self, staleness: Duration) -> Self {
        self.group_staleness = Some(staleness);
        self
    }

    /// Send Kubernetes requests with the signed-in user's ID token instead of
    /// the server's kubeconfig credentials (ADR 0022 amendment). The token
    /// must also be issued to `audience`, the API server's OIDC client ID.
    pub fn with_forwarded_credentials(mut self, audience: String) -> Result<Self, String> {
        if audience.trim().is_empty() || audience == self.client_id {
            return Err(
                "the Kubernetes audience must be the API server's own OIDC client ID".into(),
            );
        }
        self.kubernetes_audience = Some(audience);
        Ok(self)
    }

    pub fn new(
        issuer: String,
        client_id: String,
        secret_file: Option<PathBuf>,
        login_timeout: Duration,
    ) -> Result<Self, String> {
        validate_issuer(&issuer)?;
        if client_id.trim().is_empty() {
            return Err("OIDC client ID must not be empty".into());
        }
        if login_timeout.is_zero()
            || std::time::Instant::now()
                .checked_add(login_timeout)
                .is_none()
        {
            return Err("OIDC login timeout must be positive and representable".into());
        }
        Ok(Self {
            issuer,
            client_id,
            secret_file,
            login_timeout,
            kubernetes_audience: None,
            scopes: Vec::new(),
            claims: ClaimRules::default(),
            group_staleness: None,
        })
    }
}
