//! What My Account and Users ask the server about one session (ADR 0056).

use super::{Accounts, Verdict};
use crate::{observe::SessionId, sessions::Sessions};
use futures_util::future::BoxFuture;
use kubecove_lib::{
    commands::{AccountFacts, AccountProvider, UsersLocation, WaitingSignIn, WorkspaceOwner},
    control::identity::user_object_name,
    models::{AccessRefusalReason, AccessRoute, AppError, AppErrorKind},
};
use std::{
    collections::HashSet,
    sync::{Arc, Weak},
};

pub(crate) struct SessionAccount {
    pub sessions: Weak<Sessions>,
    pub session: SessionId,
    pub resume_token: String,
    pub subject: Option<String>,
}

impl AccountProvider for SessionAccount {
    fn facts(&self) -> BoxFuture<'_, AccountFacts> {
        Box::pin(async {
            let sessions = self.sessions.upgrade();
            let accounts = sessions.as_ref().and_then(|sessions| sessions.accounts());
            let user = accounts
                .as_ref()
                .zip(self.subject.as_deref())
                .and_then(|(accounts, subject)| accounts.account_of(&self.resume_token, subject));
            AccountFacts {
                route: accounts
                    .as_ref()
                    .map_or(AccessRoute::SharedAccount, |accounts| accounts.route()),
                user,
                sessions: match &sessions {
                    Some(sessions) => sessions.of(self.subject.as_deref(), self.session).await,
                    None => Vec::new(),
                },
                users: accounts
                    .as_ref()
                    .and_then(|accounts| accounts.users.as_ref())
                    .map(|users| UsersLocation {
                        context: users.context.clone(),
                        namespace: users.namespace.clone(),
                    }),
            }
        })
    }

    fn waiting(&self) -> Vec<WaitingSignIn> {
        self.sessions
            .upgrade()
            .and_then(|sessions| sessions.accounts())
            .map_or_default(|accounts| accounts.waiting())
    }

    fn workspaces(&self) -> Result<Option<WorkspaceOwner>, AppError> {
        let accounts = self
            .sessions
            .upgrade()
            .and_then(|sessions| sessions.accounts());
        let Some((accounts, subject)) = accounts.zip(self.subject.as_deref()) else {
            return Ok(None);
        };
        accounts.workspace_owner(&self.resume_token, subject)
    }
}

impl Accounts {
    fn account_of(
        &self,
        resume_token: &str,
        subject: &str,
    ) -> Option<kubecove_lib::models::SignedInUser> {
        let sign_in = self.oidc.sign_in_of(resume_token, subject)?;
        let name = user_object_name(&sign_in.issuer, &sign_in.subject);
        let user = self
            .users
            .as_ref()
            .and_then(|users| users.directory.get(&name));
        Some(self.describe(&sign_in, user.as_ref()))
    }

    /// Whose workspaces this session may use, by the same rules that let it stay open.
    pub(super) fn workspace_owner(
        &self,
        resume_token: &str,
        subject: &str,
    ) -> Result<Option<WorkspaceOwner>, AppError> {
        let Some(users) = &self.users else {
            return Ok(None);
        };
        self.oidc
            .sign_in_of(resume_token, subject)
            .filter(|_| users.directory.is_usable())
            .and_then(|sign_in| {
                let name = user_object_name(&sign_in.issuer, &sign_in.subject);
                let user = users.directory.get(&name)?;
                matches!(users.verdict(&sign_in, Some(&user)), Verdict::Allowed(_)).then_some(user)
            })
            .map(|user| {
                Some(WorkspaceOwner {
                    user,
                    source: Arc::clone(&users.workspaces),
                })
            })
            .ok_or_else(|| {
                AppError::new(
                    "KubeCove cannot confirm your access, so your workspaces are not available",
                    AppErrorKind::Forbidden,
                )
            })
    }

    /// People whose current sign-in has no cluster access and who need an administrator.
    pub(super) fn waiting(&self) -> Vec<WaitingSignIn> {
        let Some(users) = &self.users else {
            return Vec::new();
        };
        let mut seen = HashSet::new();
        self.oidc
            .sign_ins()
            .into_iter()
            .filter_map(|(_, sign_in)| {
                let name = user_object_name(&sign_in.issuer, &sign_in.subject);
                let user = users.directory.get(&name);
                let waits = matches!(
                    users.verdict(&sign_in, user.as_ref()),
                    Verdict::Refused(
                        AccessRefusalReason::UserNotCreated
                            | AccessRefusalReason::NoAccess
                            | AccessRefusalReason::IdentityConflict
                            | AccessRefusalReason::InvalidIdentity
                            | AccessRefusalReason::UsernameNotAllowed
                    )
                );
                (waits && seen.insert(name)).then(|| WaitingSignIn {
                    exists: user.is_some(),
                    user: self.describe(&sign_in, user.as_ref()),
                })
            })
            .collect()
    }
}
