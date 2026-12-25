//! Turns a verified sign-in and its `User` into the identity Kubernetes sees (ADR 0056).

use super::claims::{GroupsClaim, UserClaims};
use kubecove_lib::{
    control::{
        UserRecord,
        identity::{
            EffectiveIdentity, PLACEHOLDER_USERNAME, SessionIdentities, is_kubecove_name,
            is_system_name, is_transmissible_name,
        },
    },
    models::{AccessRefusalReason, IgnoredGroup, IgnoredGroupReason, ReadOnlyCap},
};
use std::{collections::BTreeSet, sync::Arc};

const MAX_SHOWN_NAME: usize = 256;

/// Usernames and groups this deployment may impersonate.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Allowlist {
    pub users: BTreeSet<String>,
    pub groups: BTreeSet<String>,
}

/// The impersonation route's operator settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImpersonationPolicy {
    pub groups_prefix: String,
    /// Whether the provider supplies usernames; a token without one is then refused.
    pub username_claim: bool,
    pub default_group: Option<String>,
    pub allowlist: Option<Allowlist>,
    pub read_only: Option<ReadOnlyCap>,
}

/// Whom to impersonate, or why nobody, and the groups that were left out.
pub struct Evaluation {
    pub identities: Result<SessionIdentities, AccessRefusalReason>,
    pub ignored_groups: Vec<IgnoredGroup>,
}

impl ImpersonationPolicy {
    pub fn evaluate(&self, subject: &str, claims: &UserClaims, user: &UserRecord) -> Evaluation {
        let mut ignored_groups = Vec::new();
        let groups = self.groups(claims, user, &mut ignored_groups);
        let identities = self.identity(subject, claims, user, groups).map(|home| {
            SessionIdentities::new(home, self.provider_identity(subject, claims, user))
        });
        Evaluation {
            identities,
            ignored_groups,
        }
    }

    /// Whom the sign-in alone names, for registered clusters. Who may edit a `User` or the
    /// default group here says nothing about who may grant access there.
    fn provider_identity(
        &self,
        subject: &str,
        claims: &UserClaims,
        user: &UserRecord,
    ) -> Option<Arc<EffectiveIdentity>> {
        let policy = Self {
            default_group: None,
            ..self.clone()
        };
        let user = UserRecord {
            kubernetes_username: None,
            groups: Vec::new(),
            ..user.clone()
        };
        let groups = policy.groups(claims, &user, &mut Vec::new());
        policy.identity(subject, claims, &user, groups).ok()
    }

    fn identity(
        &self,
        subject: &str,
        claims: &UserClaims,
        user: &UserRecord,
        groups: Vec<String>,
    ) -> Result<Arc<EffectiveIdentity>, AccessRefusalReason> {
        let username = match (&user.kubernetes_username, &claims.username) {
            (Some(username), _) | (None, Some(username)) => {
                // The placeholder is the server's own name, not one a person can have.
                if is_kubecove_name(username) {
                    return Err(AccessRefusalReason::InvalidIdentity);
                }
                username.as_str()
            }
            (None, None) if self.username_claim => {
                return Err(AccessRefusalReason::InvalidIdentity);
            }
            (None, None) => PLACEHOLDER_USERNAME,
        };
        let has_no_groups = groups.is_empty();
        let identity = EffectiveIdentity::new(username, groups, subject)
            .map_err(|_| AccessRefusalReason::InvalidIdentity)?;
        if self
            .allowlist
            .as_ref()
            .is_some_and(|allowlist| !allowlist.users.contains(username))
        {
            return Err(AccessRefusalReason::UsernameNotAllowed);
        }
        if username == PLACEHOLDER_USERNAME && has_no_groups {
            return Err(AccessRefusalReason::NoAccess);
        }
        Ok(Arc::new(identity))
    }

    fn groups(
        &self,
        claims: &UserClaims,
        user: &UserRecord,
        ignored: &mut Vec<IgnoredGroup>,
    ) -> Vec<String> {
        let mut groups = BTreeSet::new();
        let mut consider = |shown: &str, group: Result<String, IgnoredGroupReason>| {
            let group = group.and_then(|group| {
                let allowed = self
                    .allowlist
                    .as_ref()
                    .is_none_or(|allowlist| allowlist.groups.contains(&group));
                if allowed {
                    Ok(group)
                } else {
                    Err(IgnoredGroupReason::NotAllowed)
                }
            });
            match group {
                Ok(group) => {
                    groups.insert(group);
                }
                Err(reason) => ignored.push(IgnoredGroup {
                    name: shown.chars().take(MAX_SHOWN_NAME).collect(),
                    reason,
                }),
            }
        };
        if let GroupsClaim::Present(provided) = &claims.groups {
            for group in provided {
                consider(group, self.provider_group(group));
            }
        }
        for group in &user.groups {
            let valid = is_kubecove_name(group) && is_transmissible_name(group);
            consider(
                group,
                valid
                    .then(|| group.clone())
                    .ok_or(IgnoredGroupReason::InvalidName),
            );
        }
        if let Some(group) = &self.default_group {
            consider(group, Ok(group.clone()));
        }
        groups.into_iter().collect()
    }

    fn provider_group(&self, group: &str) -> Result<String, IgnoredGroupReason> {
        if !is_transmissible_name(group) {
            return Err(IgnoredGroupReason::InvalidName);
        }
        let name = format!("{}{group}", self.groups_prefix);
        if is_kubecove_name(group) || is_kubecove_name(&name) || is_system_name(&name) {
            return Err(IgnoredGroupReason::ReservedName);
        }
        if !is_transmissible_name(&name) {
            return Err(IgnoredGroupReason::InvalidName);
        }
        Ok(name)
    }
}

#[cfg(test)]
#[path = "policy_tests.rs"]
mod tests;
