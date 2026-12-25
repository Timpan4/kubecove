//! Signed-in identity, access refusals and `users.kubecove.io` management (ADR 0056).

use serde::{Deserialize, Serialize};

/// How this `KubeCove` host reaches Kubernetes for the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AccessRoute {
    /// The desktop app uses its own user's kubeconfig.
    Local,
    /// Everyone signed in shares the server's Kubernetes account.
    SharedAccount,
    /// Requests carry the user's own OIDC ID token.
    ForwardedToken,
    /// The server impersonates the user.
    Impersonation,
}

/// Why a verified sign-in has no cluster access.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AccessRefusalReason {
    /// Automatic creation is off and no `User` exists for this sign-in.
    UserNotCreated,
    Blocked,
    /// No Kubernetes username and no usable group.
    NoAccess,
    /// The `User` with this sign-in's name belongs to another identity.
    IdentityConflict,
    /// A username or subject that cannot be sent to Kubernetes intact.
    InvalidIdentity,
    /// The impersonation allowlist does not include the username.
    UsernameNotAllowed,
    /// `users.kubecove.io` cannot be read, or a startup check no longer passes.
    DirectoryUnavailable,
    /// The provider has not confirmed the groups within the configured window.
    GroupsStale,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IgnoredGroupReason {
    /// Empty, not ASCII, or with control characters or outer whitespace.
    InvalidName,
    /// Starts with `system:` or `kubecove:`.
    ReservedName,
    /// Missing from the deployment's impersonation allowlist.
    NotAllowed,
}

/// A group from the ID token that `KubeCove` does not send to Kubernetes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IgnoredGroup {
    pub name: String,
    pub reason: IgnoredGroupReason,
}

/// Who signed in, and what the provider said about their groups.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignedInUser {
    pub issuer: String,
    pub subject: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// The deterministic `metadata.name` of this identity's `User`.
    pub user_name: String,
    /// Where `User` objects live, when the server uses them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub users_namespace: Option<String>,
    pub groups_claim: String,
    pub ignored_groups: Vec<IgnoredGroup>,
    /// The provider left the groups out because there are too many for a token.
    pub groups_overage: bool,
}

/// A verified sign-in that may not open a session. Sent with an `AppError`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessRefusal {
    pub reason: AccessRefusalReason,
    /// Written here once, so the browser and the desktop show the same help.
    pub title: String,
    pub message: String,
    pub next_steps: Vec<String>,
    pub user: SignedInUser,
}

impl AccessRefusal {
    pub fn new(reason: AccessRefusalReason, user: SignedInUser) -> Self {
        let own = |text: &str| text.to_owned();
        let (title, message, next_steps) = match reason {
            AccessRefusalReason::UserNotCreated => (
                "Waiting for access",
                own(
                    "Your KubeCove user hasn't been created yet. Ask an admin to create your user.",
                ),
                vec![own(
                    "Send your admin the KubeCove user, issuer and subject below.",
                )],
            ),
            AccessRefusalReason::Blocked => (
                "Your access is blocked",
                own("An admin blocked your KubeCove user."),
                vec![own("Ask an admin to unblock your user.")],
            ),
            AccessRefusalReason::NoAccess => {
                let mut steps = Vec::new();
                if user.groups_overage {
                    steps.push(own(
                        "Your identity provider left out your groups because you have too many. Ask an admin to limit the groups it sends to this application.",
                    ));
                } else {
                    steps.push(format!(
                        "Ask an admin to include your groups in the ID token's `{}` claim.",
                        user.groups_claim
                    ));
                }
                steps.push(own("Or ask an admin to assign your KubeCove user a group."));
                steps.push(own(
                    "Admins who control access at the identity provider can set `users.defaultGroup` in the Helm chart.",
                ));
                (
                    "No cluster access yet",
                    own(
                        "You are signed in, but KubeCove found no Kubernetes group or username for you.",
                    ),
                    steps,
                )
            }
            AccessRefusalReason::IdentityConflict => (
                "Your KubeCove user has a conflict",
                own("The user object with your name belongs to a different issuer or subject."),
                vec![own(
                    "Ask an admin to correct or delete the user object named below.",
                )],
            ),
            AccessRefusalReason::InvalidIdentity => (
                "Your identity cannot be used",
                own(
                    "Your Kubernetes username or sign-in subject is missing, reserved, or has characters that cannot be sent to Kubernetes.",
                ),
                vec![own(
                    "Ask an admin to correct the username claim or your user's `kubernetesUsername`.",
                )],
            ),
            AccessRefusalReason::UsernameNotAllowed => (
                "Your Kubernetes username is not allowed",
                own(
                    "This KubeCove deployment only acts as listed usernames, and yours is not one of them.",
                ),
                vec![own(
                    "Ask an admin to add your username to `impersonation.allowedUsers`.",
                )],
            ),
            AccessRefusalReason::DirectoryUnavailable => (
                "KubeCove cannot check your access",
                own(
                    "KubeCove cannot read its users from Kubernetes, or its own permissions are not safe, so nobody can open a session.",
                ),
                vec![own(
                    "Try again in a minute. If this continues, ask an admin to check the KubeCove server log.",
                )],
            ),
            AccessRefusalReason::GroupsStale => (
                "KubeCove cannot confirm your groups",
                own("Your identity provider has not confirmed your groups recently."),
                vec![own("Try again, or sign out and sign in.")],
            ),
        };
        Self {
            reason,
            title: title.to_owned(),
            message,
            next_steps,
            user,
        }
    }
}

/// What this deployment itself forbids, whatever the user's Kubernetes RBAC allows.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadOnlyCap {
    pub secrets: bool,
    pub exec: bool,
    pub user_management: bool,
    pub write_namespaces: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountSession {
    pub id: String,
    pub current: bool,
    pub connected: bool,
    /// RFC 3339.
    pub opened_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MyAccount {
    pub route: AccessRoute,
    /// `None` for a startup token or the local desktop, which identify no person.
    pub user: Option<SignedInUser>,
    /// What Kubernetes sees. `None` when it could not be determined.
    pub kubernetes_username: Option<String>,
    pub kubernetes_groups: Vec<String>,
    /// Why `kubernetes_username` is missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity_error: Option<String>,
    /// `Some(false)` when no namespace or readable resource was found.
    pub has_visible_access: Option<bool>,
    pub read_only_cap: Option<ReadOnlyCap>,
    pub sessions: Vec<AccountSession>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum KubecoveUserState {
    /// Never signed in, or signed in without cluster access.
    Waiting,
    Active,
    Blocked,
}

/// One `users.kubecove.io` object, or a sign-in waiting for one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each bool is an independent fact the UI shows"
)]
pub struct KubecoveUser {
    pub name: String,
    pub issuer: String,
    pub subject: String,
    pub display_name: Option<String>,
    pub state: KubecoveUserState,
    /// `false` for a person who signed in while automatic creation is off.
    pub exists: bool,
    /// The name matches `(issuer, subject)`. `KubeCove` ignores the object otherwise.
    pub name_matches: bool,
    pub kubernetes_username: Option<String>,
    pub groups: Vec<String>,
    pub blocked: bool,
    pub sign_ins_not_before: Option<String>,
    pub last_sign_in_time: Option<String>,
    pub resource_version: Option<String>,
    /// The caller's own user, which the UI does not let them block.
    pub is_self: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KubecoveUsers {
    pub namespace: String,
    pub users: Vec<KubecoveUser>,
    pub can_create: bool,
    pub can_update: bool,
    /// Why changes are unavailable, naming Kubernetes RBAC or this deployment's cap.
    pub read_only_reason: Option<String>,
    /// Groups and usernames apply only on the impersonation route.
    pub assigns_groups: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum KubecoveUserChange {
    /// Creates the object for a waiting sign-in.
    Create {
        issuer: String,
        subject: String,
    },
    SetGroups {
        groups: Vec<String>,
    },
    Block,
    Unblock,
    /// Ends every sign-in made before now.
    SignOutEverywhere,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KubecoveUserUpdate {
    pub name: String,
    /// The version the admin reviewed. Required except when creating.
    pub resource_version: Option<String>,
    pub change: KubecoveUserChange,
    /// Repeats `name`, set by the confirmation dialog.
    pub confirmation: String,
}
