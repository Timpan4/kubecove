use super::{
    AUTH_COOKIE, AuthSession, Binding, Credential, Oidc, OidcCredential, REFRESH_INTERVAL,
    REFRESH_MARGIN_SECONDS, TRANSACTION_COOKIE, Tokens, clear_cookie_header, cookie_header,
    discover_metadata, invalid_auth, oidc_unavailable, presented_credential, send_request,
    unix_now, validate_metadata,
};
use crate::{
    ApiError,
    accounts::{Signal, claims::UserClaims},
    observe::{self, RefreshOutcome},
};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use futures_util::{StreamExt, stream::FuturesUnordered};
use kubecove_lib::{commands::SessionScope, models::AppErrorKind};
use openidconnect::RequestTokenError;
use openidconnect::{Nonce, OAuth2TokenResponse, RefreshToken, TokenResponse};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};
use tokio_util::sync::CancellationToken;

enum RefreshFailure {
    Transient,
    Unusable(Option<String>),
    Refused,
}

#[derive(Default)]
pub(super) struct Credentials {
    entries: HashMap<String, Credential>,
    // Removals can leave an earlier expiry here until the next scan.
    next_expiry: Option<u64>,
    // Consumed native codes can outlive a credential removed between scans.
    removed_since_prune: bool,
}

impl Credentials {
    pub(super) fn get(&self, key: &str) -> Option<&Credential> {
        self.entries.get(key)
    }

    pub(super) fn get_mut(&mut self, key: &str) -> Option<&mut Credential> {
        self.entries.get_mut(key)
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = (&String, &Credential)> {
        self.entries.iter()
    }

    pub(super) fn insert(&mut self, key: String, entry: Credential) {
        self.record_expiry(entry.expires_unix);
        self.entries.insert(key, entry);
    }

    pub(super) fn remove(&mut self, key: &str) -> Option<Credential> {
        let entry = self.entries.remove(key)?;
        self.removed_since_prune = true;
        Some(entry)
    }

    fn record_expiry(&mut self, expiry: u64) {
        self.next_expiry = Some(self.next_expiry.map_or(expiry, |next| next.min(expiry)));
    }

    #[cfg(test)]
    pub(super) fn expire_for_test(&mut self, key: &str) {
        let now = unix_now();
        self.entries.get_mut(key).unwrap().expires_unix = now;
        self.record_expiry(now);
    }

    #[cfg(test)]
    pub(super) fn tokens_mut_for_test(&mut self, key: &str) -> &mut Option<Tokens> {
        &mut self.entries.get_mut(key).unwrap().tokens
    }

    #[cfg(test)]
    pub(super) fn is_empty_for_test(&self) -> bool {
        self.entries.is_empty()
    }

    fn take_expired(&mut self, now: u64) -> Vec<(String, Credential)> {
        if self.next_expiry.is_none_or(|expiry| expiry > now) {
            return Vec::new();
        }
        let mut next_expiry: Option<u64> = None;
        let expired = self
            .entries
            .extract_if(|_, entry| {
                let expiry = entry.expires_unix;
                if expiry <= now {
                    return true;
                }
                next_expiry = Some(next_expiry.map_or(expiry, |next| next.min(expiry)));
                false
            })
            .collect();
        self.next_expiry = next_expiry;
        expired
    }
}

#[cfg(test)]
#[path = "oidc_refresh_tests.rs"]
mod tests;

impl Oidc {
    /// Bind only after renewal and while the caller holds the owner's request gate.
    pub fn bind(
        &self,
        credential: &OidcCredential,
        owner: &str,
        scope: Arc<SessionScope>,
        ended: &CancellationToken,
    ) -> Result<(), ApiError> {
        let mut credentials = self.credentials.lock().map_err(|_| oidc_unavailable())?;
        self.prune_expired(&mut credentials);
        let entry = credentials
            .entries
            .get(&credential.0)
            .ok_or_else(invalid_auth)?;
        let token = entry
            .tokens
            .as_ref()
            .filter(|tokens| self.forwards_credentials() && tokens.id_expires_unix > unix_now())
            .map(|tokens| {
                (
                    tokens.id_token.as_str(),
                    tokens.id_expires_unix.min(entry.expires_unix),
                )
            });
        let mut bound = self.bound.lock().map_err(|_| oidc_unavailable())?;
        // Check under the same lock used by release_owner, so cleanup cannot
        // finish before this check and then have activation recreate its binding.
        if ended.is_cancelled() {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "session closed or expired",
                AppErrorKind::Session,
            ));
        }
        // A resumed session may still hold streams from when it opened, so it keeps the
        // claims it opened with.
        let opened_with = bound
            .extract_if(.., |binding| binding.owner == owner)
            .last()
            .map_or_else(|| entry.user.claims.clone(), |binding| binding.claims);
        scope.set_bearer(token);
        bound.push(Binding {
            credential: credential.0.clone(),
            owner: owner.to_owned(),
            scope,
            claims: opened_with,
            ended: ended.clone(),
        });
        Ok(())
    }

    pub fn deactivate(&self, credential: &str) {
        let ended = self.unbind(|binding| binding.credential == credential);
        if !ended.is_empty()
            && let Some(signals) = self.signals.get()
        {
            let _ = signals.send(Signal::SignInEnded(
                ended
                    .into_iter()
                    .map(|binding| {
                        binding.scope.close_credentials();
                        binding.owner
                    })
                    .collect(),
            ));
        }
    }

    pub fn release_owner(&self, owner: &str) {
        self.unbind(|binding| binding.owner == owner);
    }

    fn unbind(&self, matches: impl Fn(&Binding) -> bool) -> Vec<Binding> {
        let Ok(mut bound) = self.bound.lock() else {
            return Vec::new();
        };
        let removed = bound
            .extract_if(.., |binding| matches(binding))
            .collect::<Vec<_>>();
        for binding in &removed {
            binding.scope.set_bearer(None);
        }
        removed
    }

    fn publish(&self, credential: &str) {
        if !self.forwards_credentials() {
            return;
        }
        let Ok(mut credentials) = self.credentials.lock() else {
            return;
        };
        self.prune_expired(&mut credentials);
        let token = credentials.entries.get(credential).and_then(|entry| {
            entry
                .tokens
                .as_ref()
                .filter(|tokens| tokens.id_expires_unix > unix_now())
                .map(|tokens| {
                    (
                        tokens.id_token.as_str(),
                        tokens.id_expires_unix.min(entry.expires_unix),
                    )
                })
        });
        // Registry and bindings remain locked until publication, so logout cannot
        // clear a binding and then have it overwritten with a previously read token.
        let Ok(mut bound) = self.bound.lock() else {
            return;
        };
        bound.retain(|binding| {
            if binding.ended.is_cancelled() {
                binding.scope.set_bearer(None);
                return false;
            }
            true
        });
        for binding in bound
            .iter()
            .filter(|binding| binding.credential == credential)
        {
            binding.scope.set_bearer(token);
        }
    }

    /// Renew only sign-ins with an open session.
    pub async fn refresh_forever(&self) {
        let mut pending = FuturesUnordered::new();
        let mut refreshing = HashSet::new();
        let mut ticks = tokio::time::interval(REFRESH_INTERVAL);
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        ticks.tick().await;
        loop {
            tokio::select! {
                _ = ticks.tick() => {
                    let credentials = self.bound.lock().map_or_default(|bound| {
                        bound.iter().map(|binding| binding.credential.clone()).collect::<Vec<_>>()
                    });
                    for credential in credentials {
                        // Keep one background renewal per sign-in while other
                        // users and subsequent ticks continue independently.
                        if refreshing.insert(credential.clone()) {
                            pending.push(async move {
                                let _ = self.ensure_fresh(&credential).await;
                                credential
                            });
                        }
                    }
                }
                Some(credential) = pending.next() => {
                    refreshing.remove(&credential);
                }
            }
        }
    }

    pub(crate) async fn ensure_fresh(&self, credential: &str) -> Result<(), ApiError> {
        let refreshing = {
            let mut credentials = self.credentials.lock().map_err(|_| oidc_unavailable())?;
            self.prune_expired(&mut credentials);
            Arc::clone(
                &credentials
                    .entries
                    .get(credential)
                    .ok_or_else(invalid_auth)?
                    .refreshing,
            )
        };
        // Serialize rotation for this sign-in, without blocking other users.
        let _refreshing = refreshing.lock().await;
        let tokens = {
            let mut credentials = self.credentials.lock().map_err(|_| oidc_unavailable())?;
            self.prune_expired(&mut credentials);
            let entry = credentials
                .entries
                .get(credential)
                .ok_or_else(invalid_auth)?;
            let tokens = entry.tokens.as_ref().ok_or_else(invalid_auth)?;
            if self.usable_until(entry, tokens) > unix_now() + REFRESH_MARGIN_SECONDS {
                return Ok(());
            }
            (tokens.clone(), entry.user.claims.clone())
        };
        let (tokens, claims) = tokens;
        let result = self.refresh(&tokens, &claims).await;
        {
            let mut credentials = self.credentials.lock().map_err(|_| oidc_unavailable())?;
            // Expiry or logout during the provider request is final.
            self.prune_expired(&mut credentials);
            let entry = credentials
                .entries
                .get_mut(credential)
                .ok_or_else(invalid_auth)?;
            match result {
                Ok((renewed, claims)) => {
                    entry.tokens = Some(renewed);
                    entry.user.confirmed_unix = unix_now();
                    if entry.user.claims != claims {
                        entry.user.claims = claims;
                        if let Some(signals) = self.signals.get() {
                            let _ = signals.send(Signal::ClaimsChanged);
                        }
                    }
                    observe::oidc_refresh(RefreshOutcome::Renewed);
                }
                Err(RefreshFailure::Unusable(rotated)) => {
                    if let (Some(rotated), Some(tokens)) = (rotated, entry.tokens.as_mut()) {
                        tokens.refresh_token = Some(rotated);
                    }
                    observe::oidc_refresh(RefreshOutcome::Unusable);
                }
                Err(RefreshFailure::Refused) if self.usable_until(entry, &tokens) <= unix_now() => {
                    entry.revoked.cancel();
                    credentials.remove(credential);
                    self.deactivate(credential);
                    observe::oidc_refresh(RefreshOutcome::Refused);
                    return Err(invalid_auth());
                }
                Err(RefreshFailure::Refused | RefreshFailure::Transient) => {
                    observe::oidc_refresh(RefreshOutcome::Failed);
                }
            }
        }
        // An expired ID token clears slots, but leaves the binding for retries.
        self.publish(credential);
        Ok(())
    }

    /// When the server must stop using what this sign-in last proved. A forwarded token is
    /// valid until it expires; impersonated groups also need a recent confirmation, unless
    /// the provider issued nothing to confirm them with.
    pub(super) fn usable_until(&self, entry: &Credential, tokens: &Tokens) -> u64 {
        let expires = tokens.id_expires_unix.min(entry.expires_unix);
        match self.config.group_staleness {
            Some(staleness) if tokens.refresh_token.is_some() => expires.min(
                entry
                    .user
                    .confirmed_unix
                    .saturating_add(staleness.as_secs()),
            ),
            _ => expires,
        }
    }

    async fn refresh(
        &self,
        tokens: &Tokens,
        previous: &UserClaims,
    ) -> Result<(Tokens, UserClaims), RefreshFailure> {
        let refresh_token = RefreshToken::new(
            tokens
                .refresh_token
                .clone()
                .ok_or(RefreshFailure::Refused)?,
        );
        let metadata = discover_metadata(&self.config.issuer, &self.http)
            .await
            .map_err(|_| RefreshFailure::Transient)?;
        validate_metadata(&self.config.issuer, &metadata, self.allow_http_test)
            .map_err(|_| RefreshFailure::Transient)?;
        let client = self
            .client(&metadata)
            .map_err(|_| RefreshFailure::Transient)?;
        let response = client
            .exchange_refresh_token(&refresh_token)
            .map_err(|_| RefreshFailure::Transient)?
            .request_async(&{
                let http = self.http.clone();
                move |request| send_request(http.clone(), request)
            })
            .await
            .map_err(|error| match error {
                RequestTokenError::ServerResponse(response)
                    if matches!(
                        response.error().as_ref(),
                        "invalid_grant"
                            | "invalid_client"
                            | "unauthorized_client"
                            | "invalid_request"
                            | "invalid_scope"
                            | "unsupported_grant_type"
                    ) =>
                {
                    RefreshFailure::Refused
                }
                _ => RefreshFailure::Transient,
            })?;
        // A successful token response can rotate the refresh credential even
        // when its ID token cannot be used. Preserve rotation for the next retry.
        let rotated = response.refresh_token().map(|token| token.secret().clone());
        let unusable = || RefreshFailure::Unusable(rotated.clone());
        let id_token = response.id_token().ok_or_else(unusable)?;
        let login_nonce = tokens.nonce.clone();
        let claims = id_token
            .claims(
                &self.id_token_verifier(&client),
                |nonce: Option<&Nonce>| match nonce {
                    Some(nonce) if nonce.secret() != &login_nonce => {
                        Err("refreshed ID token nonce differs".to_owned())
                    }
                    _ => Ok(()),
                },
            )
            .map_err(|_| unusable())?;
        let (subject, exp, claims) = self
            .accept_claims(claims, &id_token.to_string())
            .ok_or_else(unusable)?;
        if subject != tokens.subject
            || (self.config.group_staleness.is_some() && !claims.confirms(previous))
        {
            return Err(unusable());
        }
        let tokens = Tokens {
            id_token: id_token.to_string(),
            id_expires_unix: exp,
            refresh_token: rotated.or_else(|| tokens.refresh_token.clone()),
            nonce: tokens.nonce.clone(),
            subject,
        };
        Ok((tokens, claims))
    }

    pub(super) fn prune_expired(&self, credentials: &mut Credentials) {
        let now = unix_now();
        let expired = credentials.take_expired(now);
        let removed = std::mem::take(&mut credentials.removed_since_prune);
        let expired_codes = self.prune_codes(now, credentials, removed || !expired.is_empty());
        for (key, credential) in expired {
            credential.revoked.cancel();
            self.deactivate(&key);
        }
        for key in expired_codes {
            self.revoke_entry(credentials, &key);
        }
    }

    pub fn verify(&self, headers: &HeaderMap) -> Result<AuthSession, ApiError> {
        let token = presented_credential(headers).ok_or_else(invalid_auth)?;
        let mut credentials = self.credentials.lock().map_err(|_| oidc_unavailable())?;
        self.prune_expired(&mut credentials);
        let credential = credentials.entries.get(token).ok_or_else(invalid_auth)?;
        Ok(AuthSession {
            identity: credential.identity.clone(),
            revoked: credential.revoked.clone(),
            credential: OidcCredential(token.to_owned()),
        })
    }

    pub fn logout(&self, headers: &HeaderMap) -> Result<Option<String>, ApiError> {
        let token = presented_credential(headers);
        let mut credentials = self.credentials.lock().map_err(|_| oidc_unavailable())?;
        let subject = token
            .and_then(|token| credentials.remove(token))
            .map(|credential| {
                credential.revoked.cancel();
                credential.identity.subject
            });
        if let Some(token) = token {
            self.deactivate(token);
        }
        self.prune_expired(&mut credentials);
        Ok(subject)
    }

    pub fn clear_cookies(&self) -> Result<Vec<HeaderValue>, ApiError> {
        [TRANSACTION_COOKIE, AUTH_COOKIE]
            .into_iter()
            .map(|name| cookie_header(&clear_cookie_header(name)))
            .collect()
    }
}
