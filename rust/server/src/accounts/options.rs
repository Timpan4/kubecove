//! The command-line switches of per-user access (ADR 0056) and the combinations they allow.

use super::{
    claims::ClaimRules,
    policy::{Allowlist, ImpersonationPolicy},
};
use crate::oidc::OidcConfig;
use kubecove_lib::{
    control::{
        SelfCheck,
        identity::{PLACEHOLDER_USERNAME, is_kubecove_name, is_system_name, is_transmissible_name},
    },
    models::ReadOnlyCap,
};
use std::{collections::BTreeSet, time::Duration};

pub(crate) const HELP: &str = "  --oidc-scopes <LIST>    Extra scopes to request, such as \"profile groups offline_access\"\n\
  --oidc-groups-claim <NAME>  ID token claim that lists groups; default groups\n\
  --oidc-groups-prefix <PREFIX>  Added to every OIDC group before Kubernetes sees it\n\
  --oidc-username-claim <NAME>  ID token claim with the Kubernetes username; only a claim users cannot edit\n\
  --kubernetes-impersonation  Call Kubernetes as the signed-in user through impersonation\n\
  --users-namespace <NAME>  Keep users.kubecove.io objects in this namespace\n\
  --users-context <NAME>  Kubeconfig context for users and impersonation; default the current one\n\
  --auto-create-users <true|false>  Create a user at first sign-in; default true\n\
  --default-group <NAME>  Kubernetes group for everyone who can sign in\n\
  --impersonation-allowed-group <NAME>  Only impersonate listed groups; repeatable\n\
  --impersonation-allowed-user <NAME>  Only impersonate listed usernames; repeatable\n\
  --read-only             Refuse changes, Secrets and exec; needs constrained impersonation\n\
  --read-only-allow <CAP>  Allow secrets, exec, userManagement or writes:<namespace>; repeatable\n\
  --registered-clusters   Also give access to the clusters.kubecove.io objects in the users namespace\n\
  --max-group-staleness <TIME>  End access when groups were not confirmed for this long; default 15m\n";

const DEFAULT_STALENESS: Duration = Duration::from_mins(15);
/// Groups are renewed one minute early, on a 15-second timer.
const MIN_STALENESS: Duration = Duration::from_mins(2);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsersConfig {
    pub namespace: String,
    pub context: Option<String>,
    pub auto_create: bool,
    pub impersonation: Option<ImpersonationPolicy>,
    /// Whether to serve `clusters.kubecove.io`.
    pub registered_clusters: bool,
    /// Also how long sessions survive while `User` objects cannot be read.
    pub max_staleness: Duration,
}

impl UsersConfig {
    /// What startup verifies about the server's own account on the impersonation route.
    pub fn self_check(&self) -> Option<SelfCheck> {
        self.impersonation.as_ref().map(|policy| SelfCheck {
            allowed_groups: policy
                .allowlist
                .as_ref()
                .map(|allowlist| allowlist.groups.iter().cloned().collect()),
            read_only: policy.read_only.clone(),
            registered: false,
        })
    }
}

/// The switches as given.
#[derive(Default)]
pub struct PerUserOptions {
    pub scopes: Option<String>,
    pub groups_claim: Option<String>,
    pub groups_prefix: Option<String>,
    pub username_claim: Option<String>,
    pub impersonation: bool,
    pub users_namespace: Option<String>,
    pub users_context: Option<String>,
    pub auto_create: Option<String>,
    pub default_group: Option<String>,
    pub allowed_groups: Vec<String>,
    pub allowed_users: Vec<String>,
    pub registered_clusters: bool,
    pub read_only: bool,
    pub read_only_allow: Vec<String>,
    pub max_staleness: Option<Duration>,
}

impl PerUserOptions {
    /// Stores one switch's value, or returns it for a switch this type does not own.
    pub fn set(&mut self, flag: &str, value: String) -> Result<(), String> {
        match flag {
            "--oidc-scopes" => self.scopes = Some(value),
            "--oidc-groups-claim" => self.groups_claim = Some(value),
            "--oidc-groups-prefix" => self.groups_prefix = Some(value),
            "--oidc-username-claim" => self.username_claim = Some(value),
            "--users-namespace" => self.users_namespace = Some(value),
            "--users-context" => self.users_context = Some(value),
            "--auto-create-users" => self.auto_create = Some(value),
            "--default-group" => self.default_group = Some(value),
            "--impersonation-allowed-group" => self.allowed_groups.push(value),
            "--impersonation-allowed-user" => self.allowed_users.push(value),
            "--read-only-allow" => self.read_only_allow.push(value),
            _ => return Err(format!("unknown option: {flag}")),
        }
        Ok(())
    }

    pub const VALUE_FLAGS: &[&str] = &[
        "--oidc-scopes",
        "--oidc-groups-claim",
        "--oidc-groups-prefix",
        "--oidc-username-claim",
        "--users-namespace",
        "--users-context",
        "--auto-create-users",
        "--default-group",
        "--impersonation-allowed-group",
        "--impersonation-allowed-user",
        "--read-only-allow",
    ];

    /// The first switch that only the impersonation route can honor.
    fn impersonation_only(&self) -> Option<&'static str> {
        [
            (self.groups_prefix.is_some(), "--oidc-groups-prefix"),
            (self.username_claim.is_some(), "--oidc-username-claim"),
            (self.default_group.is_some(), "--default-group"),
            (
                !self.allowed_groups.is_empty(),
                "--impersonation-allowed-group",
            ),
            (
                !self.allowed_users.is_empty(),
                "--impersonation-allowed-user",
            ),
            (self.registered_clusters, "--registered-clusters"),
            (self.read_only, "--read-only"),
            (!self.read_only_allow.is_empty(), "--read-only-allow"),
        ]
        .into_iter()
        .find_map(|(given, flag)| given.then_some(flag))
    }

    /// Applies the switches to the sign-in configuration and returns the user settings.
    pub fn apply(
        self,
        oidc: Option<OidcConfig>,
        mcp: bool,
    ) -> Result<(Option<OidcConfig>, Option<UsersConfig>), String> {
        let forwards = oidc.as_ref().is_some_and(OidcConfig::forwards_credentials);
        if !self.impersonation
            && let Some(flag) = self.impersonation_only()
        {
            return Err(if forwards {
                format!(
                    "{flag} has no effect with --oidc-kubernetes-credentials, where the Kubernetes API server reads the user's own token"
                )
            } else {
                format!("{flag} requires --kubernetes-impersonation")
            });
        }
        if self.impersonation && forwards {
            return Err(
                "--kubernetes-impersonation cannot be combined with --oidc-kubernetes-credentials"
                    .into(),
            );
        }
        // MCP requests carry no user's identity (ADR 0028).
        if self.impersonation && mcp {
            return Err("--mcp cannot be combined with --kubernetes-impersonation".into());
        }
        if self.impersonation && self.users_namespace.is_none() {
            return Err("--kubernetes-impersonation requires --users-namespace".into());
        }
        let Some(mut oidc) = oidc else {
            return if self.uses_oidc() {
                Err("per-user access requires OIDC sign-in".into())
            } else {
                Ok((None, None))
            };
        };
        if self.users_namespace.is_some() && !self.impersonation && !forwards {
            return Err(
                "--users-namespace requires --oidc-kubernetes-credentials or --kubernetes-impersonation"
                    .into(),
            );
        }
        if self.users_namespace.is_none() {
            for (given, flag) in [
                (self.users_context.is_some(), "--users-context"),
                (self.auto_create.is_some(), "--auto-create-users"),
                (self.max_staleness.is_some(), "--max-group-staleness"),
            ] {
                if given {
                    return Err(format!("{flag} requires --users-namespace"));
                }
            }
        }
        let max_staleness = self.max_staleness.unwrap_or(DEFAULT_STALENESS);
        if max_staleness < MIN_STALENESS {
            return Err("--max-group-staleness must be at least 2m".into());
        }
        let auto_create = match self.auto_create.as_deref() {
            None | Some("true") => true,
            Some("false") => false,
            Some(_) => return Err("--auto-create-users requires true or false".into()),
        };
        let impersonation = self.impersonation.then(|| self.policy()).transpose()?;
        let rules = ClaimRules {
            groups_claim: claim_name(self.groups_claim, "--oidc-groups-claim")?
                .unwrap_or_else(|| ClaimRules::default().groups_claim),
            username_claim: claim_name(self.username_claim, "--oidc-username-claim")?,
            strict: self.impersonation,
        };
        oidc = oidc.with_claims(self.scopes.as_deref().unwrap_or_default(), rules)?;
        if self.impersonation {
            oidc = oidc.with_group_staleness(max_staleness);
        }
        let users = self.users_namespace.map(|namespace| UsersConfig {
            namespace,
            context: self.users_context,
            auto_create,
            impersonation,
            registered_clusters: self.registered_clusters,
            max_staleness,
        });
        Ok((Some(oidc), users))
    }

    fn uses_oidc(&self) -> bool {
        self.impersonation
            || self.scopes.is_some()
            || self.groups_claim.is_some()
            || self.users_namespace.is_some()
            || self.users_context.is_some()
            || self.auto_create.is_some()
            || self.max_staleness.is_some()
    }

    fn policy(&self) -> Result<ImpersonationPolicy, String> {
        let groups_prefix = self.groups_prefix.clone().unwrap_or_default();
        if !groups_prefix.is_empty()
            && (groups_prefix.starts_with(' ')
                || !groups_prefix
                    .bytes()
                    .all(|byte| (0x20..=0x7e).contains(&byte))
                || is_system_name(&groups_prefix)
                || is_kubecove_name(&groups_prefix))
        {
            return Err(
                "--oidc-groups-prefix must be printable ASCII without a leading space, and cannot start with system: or kubecove:"
                    .into(),
            );
        }
        let allowlist = self.allowlist()?;
        if let Some(group) = &self.default_group {
            kubernetes_name(group, "--default-group")?;
            if allowlist
                .as_ref()
                .is_some_and(|allowlist| !allowlist.groups.contains(group))
            {
                return Err("--default-group must also be an --impersonation-allowed-group".into());
            }
        }
        Ok(ImpersonationPolicy {
            groups_prefix,
            username_claim: self.username_claim.is_some(),
            default_group: self.default_group.clone(),
            allowlist,
            read_only: self.read_only_cap()?,
        })
    }

    /// Either list restricts both, so usernames never stay unrestricted beside listed groups.
    fn allowlist(&self) -> Result<Option<Allowlist>, String> {
        if self.allowed_groups.is_empty() && self.allowed_users.is_empty() {
            return Ok(None);
        }
        for group in &self.allowed_groups {
            kubernetes_name(group, "--impersonation-allowed-group")?;
        }
        for user in &self.allowed_users {
            kubernetes_name(user, "--impersonation-allowed-user")?;
            if is_kubecove_name(user) && user != PLACEHOLDER_USERNAME {
                return Err(format!(
                    "--impersonation-allowed-user cannot start with kubecove:, except {PLACEHOLDER_USERNAME}"
                ));
            }
        }
        let mut users = self.allowed_users.iter().cloned().collect::<BTreeSet<_>>();
        users.insert(PLACEHOLDER_USERNAME.to_owned());
        Ok(Some(Allowlist {
            users,
            groups: self.allowed_groups.iter().cloned().collect(),
        }))
    }

    fn read_only_cap(&self) -> Result<Option<ReadOnlyCap>, String> {
        if !self.read_only {
            return if self.read_only_allow.is_empty() {
                Ok(None)
            } else {
                Err("--read-only-allow requires --read-only".into())
            };
        }
        let mut cap = ReadOnlyCap::default();
        for allowed in &self.read_only_allow {
            match allowed.as_str() {
                "secrets" => cap.secrets = true,
                "exec" => cap.exec = true,
                "userManagement" => cap.user_management = true,
                other => match other
                    .strip_prefix("writes:")
                    .filter(|name| !name.is_empty())
                {
                    Some(namespace) => cap.write_namespaces.push(namespace.to_owned()),
                    None => {
                        return Err(
                            "--read-only-allow requires secrets, exec, userManagement or writes:<namespace>"
                                .into(),
                        );
                    }
                },
            }
        }
        Ok(Some(cap))
    }
}

fn claim_name(name: Option<String>, flag: &str) -> Result<Option<String>, String> {
    if name.as_deref().is_some_and(|name| name.trim().is_empty()) {
        return Err(format!("{flag} requires a claim name"));
    }
    Ok(name)
}

fn kubernetes_name(name: &str, flag: &str) -> Result<(), String> {
    if !is_transmissible_name(name) || is_system_name(name) {
        return Err(format!(
            "{flag} must be printable ASCII without outer spaces, and cannot start with system:"
        ));
    }
    Ok(())
}

#[cfg(test)]
#[path = "options_tests.rs"]
mod tests;
