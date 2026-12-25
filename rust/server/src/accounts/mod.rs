//! Per-user access on the server (ADR 0056): decides whether a verified sign-in may open a
//! session, as whom, and ends sessions the moment that answer changes.

pub mod claims;
mod directory;
mod options;
mod policy;
mod session_account;

pub use directory::{UserDirectory, UserSource};
pub(crate) use options::HELP as OPTIONS_HELP;
pub use options::{PerUserOptions, UsersConfig};
pub use policy::{Allowlist, ImpersonationPolicy};
pub(crate) use session_account::SessionAccount;

use crate::{
    ApiError, observe,
    observe::CloseReason,
    oidc::{Oidc, OidcCredential, SignIn, invalid_auth},
    sessions::Sessions,
};
use axum::http::StatusCode;
use claims::GroupsClaim;
use kubecove_lib::{
    control::{
        ClusterRefresh, ClusterRegistrar, ControlClient, SelfCheck, SelfCheckError, UserRecord,
        WorkspaceSource,
        identity::{SessionIdentities, user_object_name},
    },
    models::{
        AccessRefusal, AccessRefusalReason, AccessRoute, AppError, AppErrorKind, IgnoredGroup,
        SignedInUser,
    },
};
use std::{sync::Arc, time::Duration};
use tokio::sync::{Mutex, mpsc};

/// Ends sessions whose groups or directory became stale without any event.
const RECONCILE_INTERVAL: Duration = Duration::from_secs(15);
const SELF_CHECK_INTERVAL: Duration = Duration::from_mins(10);
/// How long a registered cluster can stay in use after its registration changed.
const CLUSTER_INTERVAL: Duration = Duration::from_secs(30);

/// Where `User` objects live and how this server uses them.
pub struct Users {
    pub directory: UserDirectory,
    pub workspaces: Arc<dyn WorkspaceSource>,
    pub context: String,
    pub namespace: String,
    pub auto_create: bool,
    /// Set on the impersonation route.
    pub impersonation: Option<ImpersonationPolicy>,
}

/// What the periodic self-check verifies, and with which client.
pub struct PeriodicCheck {
    pub client: Arc<ControlClient>,
    pub check: SelfCheck,
}

/// Something in the sign-in registry that may end sessions.
#[derive(Debug)]
pub enum Signal {
    /// A renewed ID token says something new.
    ClaimsChanged,
    /// These sessions' sign-in ended. They are named by their resume tokens.
    SignInEnded(Vec<String>),
}

pub struct Accounts {
    oidc: Arc<Oidc>,
    sessions: Arc<Sessions>,
    users: Option<Users>,
    signals: Mutex<mpsc::UnboundedReceiver<Signal>>,
}

/// What a sign-in may do now.
#[derive(Debug)]
enum Verdict {
    /// The identity is `None` where Kubernetes reads the user's own token.
    Allowed(Option<SessionIdentities>),
    Refused(AccessRefusalReason),
    /// The sign-in itself must not be used again.
    Revoked,
}

impl Users {
    fn verdict(&self, sign_in: &SignIn, user: Option<&UserRecord>) -> Verdict {
        let Some(user) = user else {
            // Deleting a User ends every sign-in that used it.
            return if sign_in.user_uid.is_some() {
                Verdict::Revoked
            } else {
                Verdict::Refused(AccessRefusalReason::UserNotCreated)
            };
        };
        if !user.belongs_to(&sign_in.issuer, &sign_in.subject) {
            return Verdict::Refused(AccessRefusalReason::IdentityConflict);
        }
        if sign_in
            .user_uid
            .as_ref()
            .is_some_and(|uid| *uid != user.uid)
            || user.revokes_sign_in(sign_in.signed_in_unix)
        {
            return Verdict::Revoked;
        }
        if user.blocked {
            return Verdict::Refused(AccessRefusalReason::Blocked);
        }
        if sign_in.is_stale() {
            return Verdict::Refused(AccessRefusalReason::GroupsStale);
        }
        let Some(policy) = &self.impersonation else {
            return Verdict::Allowed(None);
        };
        match policy
            .evaluate(&sign_in.subject, &sign_in.claims, user)
            .identities
        {
            Ok(identities) => Verdict::Allowed(Some(identities)),
            Err(reason) => Verdict::Refused(reason),
        }
    }

    fn ignored_groups(&self, sign_in: &SignIn, user: Option<&UserRecord>) -> Vec<IgnoredGroup> {
        match (&self.impersonation, user) {
            (Some(policy), Some(user)) => {
                policy
                    .evaluate(&sign_in.subject, &sign_in.claims, user)
                    .ignored_groups
            }
            _ => Vec::new(),
        }
    }
}

impl Accounts {
    /// Connects the sign-in registry, the sessions and the users to one another. Call once.
    pub fn new(oidc: Arc<Oidc>, sessions: Arc<Sessions>, users: Option<Users>) -> Arc<Self> {
        let (sender, receiver) = mpsc::unbounded_channel();
        if users.is_some() {
            oidc.set_signals(sender);
        }
        let accounts = Arc::new(Self {
            oidc,
            sessions,
            users,
            signals: Mutex::new(receiver),
        });
        accounts.sessions.set_accounts(&accounts);
        accounts
    }

    pub fn route(&self) -> AccessRoute {
        if self.oidc.forwards_credentials() {
            AccessRoute::ForwardedToken
        } else if self
            .users
            .as_ref()
            .is_some_and(|users| users.impersonation.is_some())
        {
            AccessRoute::Impersonation
        } else {
            AccessRoute::SharedAccount
        }
    }

    pub fn has_users(&self) -> bool {
        self.users.is_some()
    }

    fn describe(&self, sign_in: &SignIn, user: Option<&UserRecord>) -> SignedInUser {
        SignedInUser {
            issuer: sign_in.issuer.clone(),
            subject: sign_in.subject.clone(),
            display_name: sign_in.claims.display_name.clone(),
            user_name: user_object_name(&sign_in.issuer, &sign_in.subject),
            users_namespace: self.users.as_ref().map(|users| users.namespace.clone()),
            groups_claim: self.oidc.groups_claim().to_owned(),
            ignored_groups: self
                .users
                .as_ref()
                .map_or_default(|users| users.ignored_groups(sign_in, user)),
            groups_overage: sign_in.claims.groups == GroupsClaim::Absent { overage: true },
        }
    }

    fn refuse(
        &self,
        reason: AccessRefusalReason,
        sign_in: &SignIn,
        user: Option<&UserRecord>,
    ) -> ApiError {
        let refusal = AccessRefusal::new(reason, self.describe(sign_in, user));
        observe::access_refused(reason, &refusal.user.user_name);
        let mut error = AppError::new(refusal.message.clone(), AppErrorKind::Forbidden);
        error.access = Some(Box::new(refusal));
        ApiError(StatusCode::FORBIDDEN, error)
    }

    /// Decides whether this sign-in may open or resume a session, from a fresh read of its
    /// `User`, and returns whom the session impersonates.
    pub async fn authorize(
        &self,
        credential: &OidcCredential,
    ) -> Result<Option<SessionIdentities>, ApiError> {
        let sign_in = self.oidc.sign_in(&credential.0)?;
        let Some(users) = &self.users else {
            return Ok(None);
        };
        let unavailable = || self.refuse(AccessRefusalReason::DirectoryUnavailable, &sign_in, None);
        if !users.directory.ready().await {
            return Err(unavailable());
        }
        let name = user_object_name(&sign_in.issuer, &sign_in.subject);
        let failed = |error: AppError| {
            observe::user_directory_failed(error.kind);
            unavailable()
        };
        let mut user = users.directory.fetch(&name).await.map_err(failed)?;
        if user.is_none() && sign_in.user_uid.is_none() && users.auto_create {
            user = Some(
                users
                    .directory
                    .create(&sign_in.issuer, &sign_in.subject)
                    .await
                    .map_err(failed)?,
            );
        }
        let verdict = users.verdict(&sign_in, user.as_ref());
        if let Some(user) = &user
            && !matches!(
                verdict,
                Verdict::Revoked | Verdict::Refused(AccessRefusalReason::IdentityConflict)
            )
        {
            self.oidc.set_user(&credential.0, &user.uid);
            self.record_sign_in(credential, &sign_in, &name, &verdict);
        }
        match verdict {
            Verdict::Allowed(identity) => Ok(identity),
            Verdict::Refused(reason) => Err(self.refuse(reason, &sign_in, user.as_ref())),
            Verdict::Revoked => {
                self.oidc.revoke(&credential.0);
                Err(invalid_auth())
            }
        }
    }

    /// Display metadata only, so a failure never affects the sign-in.
    fn record_sign_in(
        &self,
        credential: &OidcCredential,
        sign_in: &SignIn,
        name: &str,
        verdict: &Verdict,
    ) {
        let allowed = matches!(verdict, Verdict::Allowed(_));
        let Some(users) = &self.users else { return };
        if !self.oidc.record_once(&credential.0, allowed) {
            return;
        }
        let source = Arc::clone(&users.directory.source);
        let name = name.to_owned();
        let display_name = sign_in.claims.display_name.clone();
        let time = allowed.then_some(sign_in.signed_in_unix);
        tokio::spawn(async move {
            if let Err(error) = source
                .record_sign_in(&name, display_name.as_deref(), time)
                .await
            {
                observe::user_status_failed(error.kind);
            }
        });
    }

    /// Ends every session whose sign-in no longer allows what the session does, and revokes
    /// sign-ins that must not be used again. Safe to run at any time.
    pub async fn reconcile(&self) {
        let Some(users) = &self.users else { return };
        let bound = self.oidc.bound_sessions();
        let usable = users.directory.is_usable();
        // Without current users there is no reason to revoke a sign-in, only to stop using it.
        if usable {
            for (credential, sign_in) in self.oidc.sign_ins() {
                let name = user_object_name(&sign_in.issuer, &sign_in.subject);
                let user = users.directory.get(&name);
                if matches!(users.verdict(&sign_in, user.as_ref()), Verdict::Revoked) {
                    observe::sign_in_revoked(&name);
                    self.oidc.revoke(&credential);
                }
            }
        }
        let ended = bound
            .into_iter()
            .filter(|session| {
                !(usable
                    && !session.scope.uses_outdated_cluster()
                    && self.oidc.sign_in(&session.credential).is_ok_and(|sign_in| {
                        let name = user_object_name(&sign_in.issuer, &sign_in.subject);
                        match users.verdict(&sign_in, users.directory.get(&name).as_ref()) {
                            // Kubernetes authorized open streams with the token they
                            // started with.
                            Verdict::Allowed(None) => session.claims.same_access(&sign_in.claims),
                            Verdict::Allowed(identity) => session.scope.identities() == identity,
                            Verdict::Refused(_) | Verdict::Revoked => false,
                        }
                    }))
            })
            .map(|session| session.owner)
            .collect::<Vec<_>>();
        self.end_sessions(&ended).await;
    }

    async fn end_sessions(&self, resume_tokens: &[String]) {
        if !resume_tokens.is_empty() {
            self.sessions
                .revoke_where(CloseReason::AccessChanged, |owner| {
                    resume_tokens.contains(&owner.resume_token)
                })
                .await;
        }
    }

    /// Ends every sign-in and session of one person, on this server.
    pub async fn sign_out_everywhere(&self, subject: &str) {
        self.oidc.revoke_subject(subject);
        self.sessions
            .revoke_where(CloseReason::Logout, |owner| {
                owner.subject() == Some(subject)
            })
            .await;
    }

    /// Follows `User` objects and sign-ins until the server stops. Nothing else revokes
    /// access, so the server must not outlive this.
    pub async fn run(&self, check: Option<PeriodicCheck>, registrar: Option<ClusterRegistrar>) {
        let Some(users) = &self.users else { return };
        let reconciling = async {
            let mut signals = self.signals.lock().await;
            let mut ticks = tokio::time::interval(RECONCILE_INTERVAL);
            ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    () = users.directory.changed.notified() => self.reconcile().await,
                    _ = ticks.tick() => self.reconcile().await,
                    Some(signal) = signals.recv() => match signal {
                        Signal::ClaimsChanged => self.reconcile().await,
                        Signal::SignInEnded(sessions) => self.end_sessions(&sessions).await,
                    },
                }
            }
        };
        let checking = async {
            let Some(PeriodicCheck { client, check }) = check else {
                return std::future::pending::<()>().await;
            };
            loop {
                tokio::time::sleep(SELF_CHECK_INTERVAL).await;
                match client.self_check(&check).await {
                    Ok(()) => users.directory.set_unsafe(false),
                    Err(SelfCheckError::Violation(message)) => {
                        observe::self_check_failed(&message);
                        users.directory.set_unsafe(true);
                    }
                    Err(SelfCheckError::Unavailable(error)) => {
                        observe::user_directory_failed(error.kind);
                    }
                }
            }
        };
        let registering = async {
            let Some(mut registrar) = registrar else {
                return std::future::pending::<()>().await;
            };
            let found = |refresh: ClusterRefresh| {
                for report in &refresh.reports {
                    observe::cluster_checked(&report.name, report.problem.as_deref());
                }
                if refresh.changed {
                    users.directory.changed.notify_one();
                }
            };
            loop {
                match registrar.refresh().await {
                    Ok(refresh) => {
                        found(refresh);
                        found(registrar.verify().await);
                    }
                    Err(error) => observe::clusters_failed(error.kind),
                }
                tokio::time::sleep(CLUSTER_INTERVAL).await;
            }
        };
        tokio::select! {
            () = users.directory.follow() => {}
            () = registering => {}
            () = reconciling => {}
            () = checking => {}
        }
    }
}

#[cfg(test)]
#[path = "accounts_tests.rs"]
mod tests;
