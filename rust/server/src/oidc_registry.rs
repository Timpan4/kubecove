//! What the per-user access decisions (ADR 0056) read from and tell the sign-in registry.

use super::{Credential, Oidc, unix_now};
use crate::accounts::{Signal, claims::UserClaims};
use crate::{ApiError, oidc::invalid_auth};
use kubecove_lib::commands::SessionScope;
use std::sync::Arc;
use tokio::sync::mpsc::UnboundedSender;

/// The person behind one sign-in. In memory only.
#[derive(Clone)]
pub(super) struct SignedIn {
    issuer: String,
    subject: String,
    pub(super) claims: UserClaims,
    at_unix: u64,
    /// When a validated ID token last stated `claims`.
    pub(super) confirmed_unix: u64,
    user_uid: Option<String>,
    /// Whether the `User` status was written, and with access.
    recorded: Option<bool>,
}

impl SignedIn {
    pub(super) fn new(issuer: String, subject: String, claims: UserClaims, now: u64) -> Self {
        Self {
            issuer,
            subject,
            claims,
            at_unix: now,
            confirmed_unix: now,
            user_uid: None,
            recorded: None,
        }
    }
}

/// A snapshot of one sign-in.
#[derive(Clone, Debug)]
pub(crate) struct SignIn {
    pub issuer: String,
    pub subject: String,
    pub claims: UserClaims,
    pub signed_in_unix: u64,
    /// The `User` object this sign-in was accepted with.
    pub user_uid: Option<String>,
    usable_until: Option<u64>,
}

impl SignIn {
    /// Whether the provider has not confirmed the claims recently enough.
    pub fn is_stale(&self) -> bool {
        self.usable_until.is_some_and(|until| until <= unix_now())
    }
}

/// One open session and the sign-in it runs on.
pub(crate) struct BoundSession {
    pub credential: String,
    pub owner: String,
    pub scope: Arc<SessionScope>,
    /// What the sign-in stated when the session opened.
    pub claims: UserClaims,
}

impl Oidc {
    pub(crate) fn set_signals(&self, signals: UnboundedSender<Signal>) {
        self.signals
            .set(signals)
            .expect("accounts are connected once");
    }

    fn snapshot(&self, entry: &Credential) -> SignIn {
        SignIn {
            issuer: entry.user.issuer.clone(),
            subject: entry.user.subject.clone(),
            claims: entry.user.claims.clone(),
            signed_in_unix: entry.user.at_unix,
            user_uid: entry.user.user_uid.clone(),
            usable_until: entry
                .tokens
                .as_ref()
                .map(|tokens| self.usable_until(entry, tokens)),
        }
    }

    fn read<T>(&self, read: impl FnOnce(&mut super::refresh::Credentials) -> T) -> T {
        let mut credentials = self.credentials.lock().expect("sign-in registry lock");
        self.prune_expired(&mut credentials);
        read(&mut credentials)
    }

    pub(crate) fn sign_in(&self, credential: &str) -> Result<SignIn, ApiError> {
        self.read(|credentials| {
            credentials
                .get(credential)
                .map(|entry| self.snapshot(entry))
        })
        .ok_or_else(invalid_auth)
    }

    /// The sign-in of an open session, or else the subject's latest one.
    pub(crate) fn sign_in_of(&self, owner: &str, subject: &str) -> Option<SignIn> {
        let bound = self
            .bound
            .lock()
            .expect("session binding lock")
            .iter()
            .find(|binding| binding.owner == owner)
            .map(|binding| binding.credential.clone());
        self.read(|credentials| {
            bound
                .and_then(|credential| credentials.get(&credential))
                .or_else(|| {
                    credentials
                        .iter()
                        .map(|(_, entry)| entry)
                        .filter(|entry| entry.identity.subject == subject)
                        .max_by_key(|entry| entry.user.at_unix)
                })
                .map(|entry| self.snapshot(entry))
        })
    }

    /// Every sign-in with its credential, for decisions inside the server only.
    pub(crate) fn sign_ins(&self) -> Vec<(String, SignIn)> {
        self.read(|credentials| {
            credentials
                .iter()
                .map(|(key, entry)| (key.clone(), self.snapshot(entry)))
                .collect()
        })
    }

    pub(crate) fn bound_sessions(&self) -> Vec<BoundSession> {
        self.bound
            .lock()
            .expect("session binding lock")
            .iter()
            .map(|binding| BoundSession {
                credential: binding.credential.clone(),
                owner: binding.owner.clone(),
                scope: Arc::clone(&binding.scope),
                claims: binding.claims.clone(),
            })
            .collect()
    }

    pub(crate) fn set_user(&self, credential: &str, uid: &str) {
        self.read(|credentials| {
            if let Some(entry) = credentials.get_mut(credential) {
                entry.user.user_uid = Some(uid.to_owned());
            }
        });
    }

    /// Whether the caller should write the `User` status: once, and once more when a person
    /// who was waiting gets access.
    pub(crate) fn record_once(&self, credential: &str, allowed: bool) -> bool {
        self.read(|credentials| {
            let Some(entry) = credentials.get_mut(credential) else {
                return false;
            };
            let first = entry.user.recorded.is_none_or(|before| allowed && !before);
            if first {
                entry.user.recorded = Some(allowed);
            }
            first
        })
    }

    /// Ends one sign-in, so its cookie or bearer opens nothing again.
    pub(crate) fn revoke(&self, credential: &str) {
        self.read(|credentials| self.revoke_entry(credentials, credential));
    }

    /// Ends every sign-in of `subject`, the issuer-qualified session subject.
    pub(crate) fn revoke_subject(&self, subject: &str) {
        self.read(|credentials| {
            let keys = credentials
                .iter()
                .filter(|(_, entry)| entry.identity.subject == subject)
                .map(|(key, _)| key.clone())
                .collect::<Vec<_>>();
            for key in keys {
                self.revoke_entry(credentials, &key);
            }
        });
    }

    /// Makes the ID token expire `seconds` from now.
    #[cfg(test)]
    pub(crate) fn expire_id_token_for_test(&self, credential: &str, seconds: u64) {
        self.read(|credentials| {
            let entry = credentials.get_mut(credential).unwrap();
            entry.tokens.as_mut().unwrap().id_expires_unix = unix_now() + seconds;
        });
    }

    /// Moves the last confirmation of the claims into the past.
    #[cfg(test)]
    pub(crate) fn age_claims_for_test(&self, credential: &str, seconds: u64) {
        self.read(|credentials| {
            credentials.get_mut(credential).unwrap().user.confirmed_unix -= seconds;
        });
    }
}
