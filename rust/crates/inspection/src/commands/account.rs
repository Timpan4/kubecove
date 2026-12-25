//! My Account and `users.kubecove.io` management (ADR 0056). Every change here goes to
//! Kubernetes as the signed-in administrator, never as `KubeCove`'s own account.

use crate::commands::{ClusterAccess, FiniteRead};
use crate::models::{
    AccessRoute, AccountSession, AppError, AppErrorKind, KubecoveUser, KubecoveUserChange,
    KubecoveUserState, KubecoveUserUpdate, KubecoveUsers, MyAccount, SignedInUser,
};
use crate::runtime::State;
use chrono::{SecondsFormat, Utc};
use futures_util::future::BoxFuture;
use k8s_openapi::api::{
    authentication::v1::SelfSubjectReview,
    authorization::v1::{
        ResourceAttributes, SelfSubjectAccessReview, SelfSubjectAccessReviewSpec,
        SelfSubjectRulesReview, SelfSubjectRulesReviewSpec,
    },
    core::v1::Namespace,
};
use kube::{
    Client,
    api::{Api, DynamicObject, ListParams, Patch, PatchParams, PostParams},
};
use kubecove_kube::commands::{
    CapAction, SessionScope, cap_refusal,
    identity::{is_kubecove_name, is_transmissible_name, user_object_name},
    kubecove_users::{USERS_GROUP, USERS_PLURAL, UserRecord, new_user_object, users_api},
    read_only_cap,
};
use kubecove_kube::control::WorkspaceSource;
use serde_json::{Value, json};
use std::sync::Arc;

/// Where `User` objects live.
#[derive(Debug, Clone)]
pub struct UsersLocation {
    pub context: String,
    pub namespace: String,
}

/// What the host knows about the caller without asking Kubernetes.
#[derive(Debug, Clone)]
pub struct AccountFacts {
    pub route: AccessRoute,
    pub user: Option<SignedInUser>,
    pub sessions: Vec<AccountSession>,
    pub users: Option<UsersLocation>,
}

/// A recent sign-in that has no cluster access.
#[derive(Debug, Clone)]
pub struct WaitingSignIn {
    pub user: SignedInUser,
    /// Whether its `User` object exists.
    pub exists: bool,
}

/// The server's sign-in state for one session.
pub trait AccountProvider: Send + Sync {
    fn facts(&self) -> BoxFuture<'_, AccountFacts>;
    fn waiting(&self) -> Vec<WaitingSignIn>;
    /// The signed-in person's `User` and where their workspaces are kept. `None` when no
    /// person is identified, and an error when their access cannot be confirmed now.
    fn workspaces(&self) -> Result<Option<WorkspaceOwner>, AppError>;
}

/// Read from the verified session, never from a client's arguments.
pub struct WorkspaceOwner {
    pub user: UserRecord,
    pub source: Arc<dyn WorkspaceSource>,
}

/// One session's account. The desktop's own kubeconfig session keeps the default.
#[derive(Default)]
pub struct AccountStore {
    provider: Option<Arc<dyn AccountProvider>>,
}

impl AccountStore {
    pub fn new(provider: Arc<dyn AccountProvider>) -> Self {
        Self {
            provider: Some(provider),
        }
    }

    pub(super) fn workspaces(&self) -> Result<Option<WorkspaceOwner>, AppError> {
        self.provider
            .as_ref()
            .map_or(Ok(None), |provider| provider.workspaces())
    }

    async fn facts(&self) -> AccountFacts {
        match &self.provider {
            Some(provider) => provider.facts().await,
            None => AccountFacts {
                route: AccessRoute::Local,
                user: None,
                sessions: Vec::new(),
                users: None,
            },
        }
    }
}

pub async fn get_my_account(
    cluster_context: Option<String>,
    kubeconfig_env_var: Option<String>,
    account: State<'_, AccountStore>,
) -> Result<MyAccount, AppError> {
    FiniteRead::new("get_my_account")
        .run(
            async move {
                let facts = account.facts().await;
                let mut summary = MyAccount {
                    route: facts.route,
                    user: facts.user,
                    kubernetes_username: None,
                    kubernetes_groups: Vec::new(),
                    identity_error: None,
                    has_visible_access: None,
                    read_only_cap: read_only_cap().cloned(),
                    sessions: facts.sessions,
                };
                if facts.route == AccessRoute::Local {
                    return Ok(summary);
                }
                let access = ClusterAccess::resolve(kubeconfig_env_var.as_deref())?;
                if let Err(error) =
                    describe_kubernetes_identity(&access, cluster_context, &mut summary).await
                {
                    summary.identity_error = Some(error.message);
                }
                Ok(summary)
            },
            |_| Vec::new(),
        )
        .await
}

async fn describe_kubernetes_identity(
    access: &ClusterAccess,
    cluster_context: Option<String>,
    summary: &mut MyAccount,
) -> Result<(), AppError> {
    let context = if let Some(context) = cluster_context {
        context
    } else {
        let contexts = access.contexts()?;
        contexts
            .iter()
            .find(|context| context.is_current)
            .or(contexts.first())
            .map(|context| context.name.clone())
            .ok_or_else(|| {
                AppError::new(
                    "the server has no Kubernetes context",
                    AppErrorKind::Kubeconfig,
                )
            })?
    };
    let client = access.read_client(&context).await?;
    if summary.route == AccessRoute::Impersonation {
        if let Some(identity) = SessionScope::current().and_then(|scope| scope.effective_identity())
        {
            summary.kubernetes_username = Some(identity.username().to_owned());
            summary.kubernetes_groups = identity.groups().to_vec();
        }
    } else {
        // The API server alone decides who a forwarded token is.
        let review = Api::<SelfSubjectReview>::all(client.clone())
            .create(&PostParams::default(), &SelfSubjectReview::default())
            .await?;
        if let Some(user) = review.status.and_then(|status| status.user_info) {
            summary.kubernetes_username = user.username;
            summary.kubernetes_groups = user.groups.unwrap_or_default();
        }
    }
    if summary.route != AccessRoute::SharedAccount {
        summary.has_visible_access = Some(has_visible_access(client).await?);
    }
    Ok(())
}

/// Whether the user can list namespaces, or read anything in the default namespace. Access
/// limited to another namespace cannot be discovered, so `false` is only a hint.
async fn has_visible_access(client: Client) -> Result<bool, AppError> {
    let namespaces = Api::<Namespace>::all(client.clone());
    match namespaces.list(&ListParams::default().limit(1)).await {
        Ok(_) => return Ok(true),
        Err(kube::Error::Api(status)) if status.code == 403 => {}
        Err(error) => return Err(error.into()),
    }
    let review = SelfSubjectRulesReview {
        spec: SelfSubjectRulesReviewSpec {
            namespace: Some("default".into()),
        },
        ..Default::default()
    };
    let review = Api::<SelfSubjectRulesReview>::all(client)
        .create(&PostParams::default(), &review)
        .await?;
    Ok(review.status.is_some_and(|status| {
        status.resource_rules.iter().any(|rule| {
            rule.verbs
                .iter()
                .any(|verb| matches!(verb.as_str(), "get" | "list" | "watch" | "*"))
                && rule
                    .resources
                    .as_ref()
                    .is_some_and(|resources| !resources.is_empty())
        })
    }))
}

async fn users_location(account: &AccountStore) -> Result<(AccountFacts, UsersLocation), AppError> {
    let facts = account.facts().await;
    let users = facts.users.clone().ok_or_else(|| {
        AppError::new(
            "this KubeCove server does not keep users",
            AppErrorKind::UnsupportedOperation,
        )
    })?;
    Ok((facts, users))
}

pub async fn list_kubecove_users(
    account: State<'_, AccountStore>,
) -> Result<KubecoveUsers, AppError> {
    FiniteRead::new("list_kubecove_users")
        .run(
            async move {
                let (facts, location) = users_location(account.inner()).await?;
                let client = ClusterAccess::resolve(None)?
                    .read_client(&location.context)
                    .await?;
                // The administrator's own list permission also guards the waiting sign-ins.
                let mut params = ListParams::default().limit(500);
                let mut objects = Vec::<DynamicObject>::new();
                let api = users_api(client.clone(), &location.namespace);
                loop {
                    let page = api.list(&params).await?;
                    objects.extend(page.items);
                    match page.metadata.continue_.filter(|token| !token.is_empty()) {
                        Some(token) => params = params.continue_token(&token),
                        None => break,
                    }
                }
                let waiting = account
                    .provider
                    .as_ref()
                    .map_or_default(|provider| provider.waiting());
                let own = facts.user.as_ref().map(|user| user.user_name.as_str());
                let mut users = objects
                    .iter()
                    .filter_map(|object| UserRecord::from_object(object).ok())
                    .map(|record| {
                        let refused = waiting
                            .iter()
                            .any(|sign_in| sign_in.exists && sign_in.user.user_name == record.name);
                        summarize(record, own, refused)
                    })
                    .collect::<Vec<_>>();
                for sign_in in waiting {
                    if !sign_in.exists
                        && !users.iter().any(|user| user.name == sign_in.user.user_name)
                    {
                        users.push(waiting_user(sign_in.user));
                    }
                }
                users.sort_by(|left, right| sort_key(left).cmp(&sort_key(right)));
                let update = permission(&client, &location.namespace, "patch").await?;
                let create = permission(&client, &location.namespace, "create").await?;
                Ok(KubecoveUsers {
                    namespace: location.namespace,
                    users,
                    can_create: create.is_none(),
                    can_update: update.is_none(),
                    read_only_reason: update,
                    assigns_groups: facts.route == AccessRoute::Impersonation,
                })
            },
            |users: &KubecoveUsers| {
                vec![crate::commands::diagnostic_field(
                    "users",
                    users.users.len(),
                )]
            },
        )
        .await
}

fn sort_key(user: &KubecoveUser) -> (u8, String, &str) {
    let group = match user.state {
        KubecoveUserState::Waiting => 0,
        KubecoveUserState::Active => 1,
        KubecoveUserState::Blocked => 2,
    };
    let label = user.display_name.as_deref().unwrap_or(&user.subject);
    (group, label.to_lowercase(), &user.name)
}

fn waiting_user(user: SignedInUser) -> KubecoveUser {
    KubecoveUser {
        name: user.user_name,
        issuer: user.issuer,
        subject: user.subject,
        display_name: user.display_name,
        state: KubecoveUserState::Waiting,
        exists: false,
        name_matches: true,
        kubernetes_username: None,
        groups: Vec::new(),
        blocked: false,
        sign_ins_not_before: None,
        last_sign_in_time: None,
        resource_version: None,
        is_self: false,
    }
}

fn summarize(record: UserRecord, own: Option<&str>, refused: bool) -> KubecoveUser {
    let name_matches = record.belongs_to(&record.issuer, &record.subject);
    KubecoveUser {
        state: if record.blocked {
            KubecoveUserState::Blocked
        } else if refused || record.last_sign_in_time.is_none() {
            KubecoveUserState::Waiting
        } else {
            KubecoveUserState::Active
        },
        exists: true,
        name_matches,
        is_self: own == Some(record.name.as_str()),
        name: record.name,
        issuer: record.issuer,
        subject: record.subject,
        display_name: record.display_name,
        kubernetes_username: record.kubernetes_username,
        groups: record.groups,
        blocked: record.blocked,
        sign_ins_not_before: record.sign_ins_not_before,
        last_sign_in_time: record.last_sign_in_time,
        resource_version: record.resource_version,
    }
}

/// Why the administrator may not `verb` users, or `None` when they may.
async fn permission(
    client: &Client,
    namespace: &str,
    verb: &str,
) -> Result<Option<String>, AppError> {
    if let Some(refusal) = cap_refusal(&CapAction {
        verb,
        group: USERS_GROUP,
        resource: USERS_PLURAL,
        subresource: None,
        namespace: Some(namespace),
    }) {
        return Ok(Some(refusal));
    }
    let review = SelfSubjectAccessReview {
        spec: SelfSubjectAccessReviewSpec {
            resource_attributes: Some(ResourceAttributes {
                group: Some(USERS_GROUP.into()),
                resource: Some(USERS_PLURAL.into()),
                namespace: Some(namespace.to_owned()),
                verb: Some(verb.to_owned()),
                ..Default::default()
            }),
            ..Default::default()
        },
        ..Default::default()
    };
    let allowed = Api::<SelfSubjectAccessReview>::all(client.clone())
        .create(&PostParams::default(), &review)
        .await?
        .status
        .is_some_and(|status| status.allowed);
    Ok((!allowed).then(|| {
        format!(
            "Your Kubernetes RBAC does not allow you to {verb} users.kubecove.io in {namespace}."
        )
    }))
}

fn invalid(message: &str) -> AppError {
    AppError::new(message, AppErrorKind::Validation)
}

/// The merge patch for a change, or `None` for a creation.
fn patch_for(
    update: &KubecoveUserUpdate,
    route: AccessRoute,
    own: Option<&str>,
) -> Result<Option<Value>, AppError> {
    let spec = match &update.change {
        KubecoveUserChange::Create { issuer, subject } => {
            if update.name != user_object_name(issuer, subject) {
                return Err(invalid(
                    "the user's name does not match its issuer and subject",
                ));
            }
            return Ok(None);
        }
        KubecoveUserChange::SetGroups { groups } => {
            if route != AccessRoute::Impersonation {
                return Err(invalid(
                    "groups assigned here have no effect while KubeCove forwards the user's own token",
                ));
            }
            if let Some(group) = groups
                .iter()
                .find(|group| !is_kubecove_name(group) || !is_transmissible_name(group))
            {
                return Err(invalid(&format!(
                    "{group:?} is not a KubeCove group; names start with kubecove: and use printable ASCII"
                )));
            }
            json!({ "groups": if groups.is_empty() { Value::Null } else { json!(groups) } })
        }
        KubecoveUserChange::Block if own == Some(update.name.as_str()) => {
            return Err(invalid("you cannot block your own user"));
        }
        KubecoveUserChange::Block => json!({ "blocked": true }),
        KubecoveUserChange::Unblock => json!({ "blocked": null }),
        KubecoveUserChange::SignOutEverywhere => json!({
            "signInsNotBefore": Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
        }),
    };
    let version = update
        .resource_version
        .as_deref()
        .filter(|version| !version.is_empty())
        .ok_or_else(|| invalid("a change needs the version of the user you reviewed"))?;
    Ok(Some(
        json!({ "metadata": { "resourceVersion": version }, "spec": spec }),
    ))
}

pub async fn update_kubecove_user(
    update: KubecoveUserUpdate,
    account: State<'_, AccountStore>,
) -> Result<KubecoveUser, AppError> {
    let (facts, location) = users_location(account.inner()).await?;
    if update.confirmation != update.name {
        return Err(AppError::new(
            "confirm this change to the user first",
            AppErrorKind::ConfirmationRequired,
        ));
    }
    let own = facts.user.as_ref().map(|user| user.user_name.as_str());
    let patch = patch_for(&update, facts.route, own)?;
    let client = ClusterAccess::resolve(None)?
        .confirmed_operation_client(&location.context)
        .await?;
    let api = users_api(client, &location.namespace);
    let result = match (&patch, &update.change) {
        (Some(patch), _) => {
            api.patch(&update.name, &PatchParams::default(), &Patch::Merge(patch))
                .await
        }
        (None, KubecoveUserChange::Create { issuer, subject }) => {
            let object = serde_json::from_value(new_user_object(
                &update.name,
                &location.namespace,
                issuer,
                subject,
            ))
            .map_err(|error| {
                AppError::new("failed to build a User", AppErrorKind::Serialization)
                    .with_source(error)
            })?;
            api.create(&PostParams::default(), &object).await
        }
        (None, _) => return Err(invalid("the change is empty")),
    };
    let object = result.map_err(|error| match &error {
        kube::Error::Api(status) if status.code == 409 => AppError::new(
            "This user changed since you opened it. Refresh and review the change again.",
            AppErrorKind::Validation,
        ),
        _ => AppError::from(error),
    })?;
    Ok(summarize(UserRecord::from_object(&object)?, own, false))
}

#[cfg(test)]
#[path = "account_tests.rs"]
mod tests;
