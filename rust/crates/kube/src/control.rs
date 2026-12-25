//! The server's own Kubernetes client (ADR 0056). It signs in with `KubeCove`'s account and can
//! only read, create and stamp `users.kubecove.io`, check that account's privileges, and read
//! registered clusters and the Secrets they name. No
//! command reaches it: `ClusterAccess` never hands it out and it exposes no `kube::Client`.
//! Commands reach only its [`WorkspaceClient`], for the caller's own saved workspaces.

mod clusters;
mod workspaces;

use crate::commands::{
    helpers::impersonation::ImpersonationLayer,
    identity::{EffectiveIdentity, PLACEHOLDER_USERNAME, SUBJECT_EXTRA, user_object_name},
    kubeconfig::KubeconfigSource,
    kubecove_users::{new_user_object, users_api},
};
use crate::models::{AppError, AppErrorKind, ReadOnlyCap};
use futures_util::{StreamExt, TryStreamExt};
use k8s_openapi::api::{
    authentication::v1::SelfSubjectReview,
    authorization::v1::{
        ResourceAttributes, SelfSubjectAccessReview, SelfSubjectAccessReviewSpec,
        SelfSubjectRulesReview, SelfSubjectRulesReviewSpec,
    },
};
use kube::{
    Client, Config,
    api::{
        Api, DynamicObject, ListParams, Patch, PatchParams, PostParams, WatchEvent, WatchParams,
    },
    client::ClientBuilder,
};
use serde_json::json;
use std::{sync::Arc, time::Duration};

pub use crate::commands::{identity, kubecove_users::UserRecord};
pub use clusters::{ClusterRefresh, ClusterRegistrar, ClusterReport};
pub use workspaces::{WorkspaceClient, WorkspaceSource, check_update, merge};

/// Unix seconds as Kubernetes writes times.
pub fn rfc3339(unix: u64) -> String {
    i64::try_from(unix)
        .ok()
        .and_then(|seconds| chrono::DateTime::from_timestamp(seconds, 0))
        .unwrap_or_default()
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// Short watches bound how long a dead connection can hide a revocation.
const WATCH_SECONDS: u32 = 45;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const PAGE_SIZE: u32 = 500;

pub struct ControlClient {
    client: Client,
    config: Config,
    namespace: String,
    context: String,
}

/// What the watch saw.
#[derive(Debug)]
pub enum UserEvent {
    Changed(UserRecord),
    Deleted {
        name: String,
        /// The version of the deletion, to tell it from a newer object of the same name.
        version: Option<String>,
    },
    /// Nothing changed, but the API server still answers.
    Alive,
}

/// What startup must verify about the server's account.
#[derive(Debug, Clone, Default)]
pub struct SelfCheck {
    /// `None` when the deployment has no impersonation allowlist.
    pub allowed_groups: Option<Vec<String>>,
    pub read_only: Option<ReadOnlyCap>,
    /// For the account in a registered cluster. It must accept every allowed group, because
    /// that cluster has its own allowlist, and a problem never quotes what its server said.
    pub registered: bool,
}

#[derive(Debug)]
pub enum SelfCheckError {
    /// The account has privileges it must not have, or lacks one it needs.
    Violation(String),
    /// Kubernetes did not answer, so nothing is known.
    Unavailable(AppError),
}

impl std::fmt::Display for SelfCheckError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Violation(message) => formatter.write_str(message),
            Self::Unavailable(error) => write!(formatter, "self-check could not run: {error}"),
        }
    }
}

fn build(config: Config, impersonation: Option<&ImpersonationLayer>) -> Result<Client, AppError> {
    let builder = ClientBuilder::try_from(config).map_err(AppError::from)?;
    Ok(match impersonation {
        Some(layer) => builder.with_layer(layer).build(),
        None => builder.build(),
    })
}

/// The answer to one request, whose error the caller still has to read.
async fn answer<T>(
    request: impl Future<Output = Result<T, kube::Error>>,
) -> Result<Result<T, kube::Error>, AppError> {
    tokio::time::timeout(REQUEST_TIMEOUT, request)
        .await
        .map_err(|_| AppError::new("the Kubernetes API did not answer", AppErrorKind::Network))
}

async fn bounded<T>(request: impl Future<Output = Result<T, kube::Error>>) -> Result<T, AppError> {
    answer(request).await?.map_err(|error| {
        // The API server answered: it does not know this credential.
        if matches!(&error, kube::Error::Api(status) if status.code == 401) {
            return AppError::new(
                "the Kubernetes API does not accept KubeCove's own credential",
                AppErrorKind::CredentialUnavailable,
            );
        }
        AppError::from(error)
    })
}

impl ControlClient {
    /// Connects to `context`, or the kubeconfig's current context, as the server's account.
    pub async fn connect(namespace: String, context: Option<&str>) -> Result<Self, AppError> {
        crate::commands::helpers::validate_namespace(Some(&namespace))?;
        let source = KubeconfigSource::from_persisted(None)?;
        let (config, context) = source.control_config(context).await?;
        let client = build(config.clone(), None)?;
        Ok(Self {
            client,
            config,
            namespace,
            context,
        })
    }

    #[cfg(any(feature = "test-support", test))]
    pub fn for_test(client: Client, config: Config, namespace: &str) -> Self {
        Self {
            client,
            config,
            namespace: namespace.to_owned(),
            context: "test".to_owned(),
        }
    }

    pub fn context(&self) -> &str {
        &self.context
    }

    pub fn namespace(&self) -> &str {
        &self.namespace
    }

    fn users(&self) -> Api<DynamicObject> {
        users_api(self.client.clone(), &self.namespace)
    }

    /// The saved workspaces next to the users.
    pub fn workspaces(&self) -> WorkspaceClient {
        WorkspaceClient::new(self.client.clone(), &self.namespace)
    }

    /// Every readable `User` and the version to watch from.
    pub async fn list_users(&self) -> Result<(Vec<UserRecord>, String), AppError> {
        let mut params = ListParams::default().limit(PAGE_SIZE);
        let mut users = Vec::new();
        loop {
            let page = bounded(self.users().list(&params)).await?;
            users.extend(
                page.items
                    .iter()
                    .filter_map(|object| UserRecord::from_object(object).ok()),
            );
            let version = page.metadata.resource_version.unwrap_or_default();
            match page.metadata.continue_.filter(|token| !token.is_empty()) {
                Some(token) => params = params.continue_token(&token),
                None => return Ok((users, version)),
            }
        }
    }

    /// Reports events after `version` until one watch request ends, and returns the version
    /// to continue from. An error means the caller must list again.
    pub async fn watch_users(
        &self,
        version: String,
        mut on_event: impl FnMut(UserEvent),
    ) -> Result<String, AppError> {
        let params = WatchParams::default().timeout(WATCH_SECONDS);
        let mut version = version;
        let mut events = bounded(self.users().watch(&params, &version))
            .await?
            .boxed();
        on_event(UserEvent::Alive);
        let deadline = tokio::time::Instant::now()
            + Duration::from_secs(u64::from(WATCH_SECONDS))
            + REQUEST_TIMEOUT;
        loop {
            let event = tokio::time::timeout_at(deadline, events.try_next())
                .await
                .map_err(|_| {
                    AppError::new("the User watch stopped responding", AppErrorKind::Network)
                })?
                .map_err(AppError::from)?;
            let Some(event) = event else {
                return Ok(version);
            };
            match event {
                WatchEvent::Added(object) | WatchEvent::Modified(object) => {
                    if let Some(next) = &object.metadata.resource_version {
                        version.clone_from(next);
                    }
                    match UserRecord::from_object(&object) {
                        Ok(user) => on_event(UserEvent::Changed(user)),
                        // An unreadable object grants nothing.
                        Err(_) => {
                            if let Some(name) = object.metadata.name {
                                on_event(UserEvent::Deleted {
                                    name,
                                    version: object.metadata.resource_version,
                                });
                            }
                        }
                    }
                }
                WatchEvent::Deleted(object) => {
                    if let Some(next) = &object.metadata.resource_version {
                        version.clone_from(next);
                    }
                    if let Some(name) = object.metadata.name {
                        on_event(UserEvent::Deleted {
                            name,
                            version: object.metadata.resource_version,
                        });
                    }
                }
                WatchEvent::Bookmark(bookmark) => {
                    version = bookmark.metadata.resource_version;
                    on_event(UserEvent::Alive);
                }
                WatchEvent::Error(status) => {
                    return Err(AppError::from(kube::Error::Api(status)));
                }
            }
        }
    }

    pub async fn get_user(&self, name: &str) -> Result<Option<UserRecord>, AppError> {
        bounded(self.users().get_opt(name))
            .await?
            .map(|object| UserRecord::from_object(&object))
            .transpose()
    }

    /// Creates the empty `User` of a sign-in, or reads the one another writer created first.
    /// The caller still checks that it belongs to this sign-in.
    pub async fn create_user(&self, issuer: &str, subject: &str) -> Result<UserRecord, AppError> {
        let name = user_object_name(issuer, subject);
        let object: DynamicObject =
            serde_json::from_value(new_user_object(&name, &self.namespace, issuer, subject))
                .map_err(|error| {
                    AppError::new("failed to build a User", AppErrorKind::Serialization)
                        .with_source(error)
                })?;
        let users = self.users();
        let params = PostParams::default();
        match answer(users.create(&params, &object)).await? {
            Ok(object) => UserRecord::from_object(&object),
            Err(kube::Error::Api(status)) if status.reason == "AlreadyExists" => {
                self.get_user(&name).await?.ok_or_else(|| {
                    AppError::new(
                        "the User was deleted while signing in",
                        AppErrorKind::NotFound,
                    )
                })
            }
            Err(error) => Err(error.into()),
        }
    }

    /// Records display metadata. It never grants anything. `signed_in_unix` is `None` for a
    /// person who has no access yet.
    pub async fn record_sign_in(
        &self,
        name: &str,
        display_name: Option<&str>,
        signed_in_unix: Option<u64>,
    ) -> Result<(), AppError> {
        let mut patch = json!({ "status": { "displayName": display_name } });
        if let Some(time) = signed_in_unix {
            patch["status"]["lastSignInTime"] = json!(rfc3339(time));
        }
        bounded(
            self.users()
                .patch_status(name, &PatchParams::default(), &Patch::Merge(&patch)),
        )
        .await
        .map(|_| ())
    }

    /// Verifies the server account's privileges for impersonation.
    pub async fn self_check(&self, check: &SelfCheck) -> Result<(), SelfCheckError> {
        self.check_no_workload_access().await?;
        if let Some(cap) = &check.read_only {
            self.check_read_only(cap).await?;
        }
        self.probe(check).await
    }

    async fn allowed(
        &self,
        verb: &str,
        group: &str,
        resource: &str,
        subresource: Option<&str>,
        namespace: Option<&str>,
        name: Option<&str>,
    ) -> Result<bool, SelfCheckError> {
        let review = SelfSubjectAccessReview {
            spec: SelfSubjectAccessReviewSpec {
                resource_attributes: Some(ResourceAttributes {
                    group: Some(group.to_owned()),
                    resource: Some(resource.to_owned()),
                    subresource: subresource.map(str::to_owned),
                    namespace: namespace.map(str::to_owned),
                    name: name.map(str::to_owned),
                    verb: Some(verb.to_owned()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            ..Default::default()
        };
        let api = Api::<SelfSubjectAccessReview>::all(self.client.clone());
        let review = bounded(api.create(&PostParams::default(), &review))
            .await
            .map_err(SelfCheckError::Unavailable)?;
        review.status.map(|status| status.allowed).ok_or_else(|| {
            SelfCheckError::Unavailable(AppError::new(
                "an access review returned no status",
                AppErrorKind::Cluster,
            ))
        })
    }

    async fn check_no_workload_access(&self) -> Result<(), SelfCheckError> {
        for namespace in [None, Some(self.namespace.as_str()), Some("default")] {
            for resource in ["pods", "configmaps", "secrets"] {
                if self
                    .allowed("list", "", resource, None, namespace, None)
                    .await?
                {
                    return Err(SelfCheckError::Violation(format!(
                        "KubeCove's own Kubernetes account can list {resource}. Remove its workload permissions, such as a binding to the built-in `view` ClusterRole, before using impersonation."
                    )));
                }
            }
        }
        Ok(())
    }

    /// Constrained impersonation falls back to the unconstrained `impersonate` verb, so any
    /// grant of that verb, or of a bare `*`, removes the cap.
    async fn check_read_only(&self, cap: &ReadOnlyCap) -> Result<(), SelfCheckError> {
        const LEGACY: &str = "KubeCove's own Kubernetes account still holds the unconstrained `impersonate` verb, which bypasses read-only mode. Remove that grant and any `*` verb.";
        for (group, resource, name) in [
            ("", "users", None),
            ("", "groups", None),
            ("", "serviceaccounts", None),
            ("", "users", Some(PLACEHOLDER_USERNAME)),
            ("", "groups", Some("system:masters")),
        ] {
            if self
                .allowed("impersonate", group, resource, None, None, name)
                .await?
            {
                return Err(SelfCheckError::Violation(LEGACY.into()));
            }
        }
        // Reviews by name cannot find a grant for a name nobody guessed; the rules list can.
        let rules = SelfSubjectRulesReview {
            spec: SelfSubjectRulesReviewSpec {
                namespace: Some(self.namespace.clone()),
            },
            ..Default::default()
        };
        let api = Api::<SelfSubjectRulesReview>::all(self.client.clone());
        let rules = bounded(api.create(&PostParams::default(), &rules))
            .await
            .map_err(SelfCheckError::Unavailable)?;
        if rules.status.is_some_and(|status| {
            status.resource_rules.iter().any(|rule| {
                rule.verbs
                    .iter()
                    .any(|verb| verb == "impersonate" || verb == "*")
            })
        }) {
            return Err(SelfCheckError::Violation(LEGACY.into()));
        }

        let mut denied = vec![
            ("get", "", "nodes", Some("proxy")),
            ("create", "", "pods", None),
        ];
        denied.push(("delete", "apps", "deployments", None));
        denied.push(("patch", "rbac.authorization.k8s.io", "clusterroles", None));
        if !cap.secrets {
            denied.extend([("get", "", "secrets", None), ("list", "", "secrets", None)]);
        }
        if !cap.exec {
            denied.extend([
                ("get", "", "pods", Some("exec")),
                ("create", "", "pods", Some("exec")),
                ("get", "", "pods", Some("attach")),
                ("get", "", "pods", Some("portforward")),
            ]);
        }
        for (verb, group, resource, subresource) in denied {
            let constrained = format!("impersonate-on:user-info:{verb}");
            for namespace in [None, Some("default")] {
                if namespace.is_some_and(|namespace| {
                    verb != "get"
                        && cap
                            .write_namespaces
                            .iter()
                            .any(|allowed| allowed == namespace)
                }) {
                    continue;
                }
                if self
                    .allowed(&constrained, group, resource, subresource, namespace, None)
                    .await?
                {
                    let subresource = subresource
                        .map_or_else(String::new, |subresource| format!("/{subresource}"));
                    return Err(SelfCheckError::Violation(format!(
                        "read-only mode is on, but KubeCove's own account may impersonate `{verb} {resource}{subresource}`"
                    )));
                }
            }
        }
        Ok(())
    }

    /// Impersonates harmlessly and compares what Kubernetes saw.
    async fn probe(&self, check: &SelfCheck) -> Result<(), SelfCheckError> {
        let groups = match &check.allowed_groups {
            Some(groups) if check.registered => groups.clone(),
            Some(groups) => groups.iter().take(1).cloned().collect(),
            None => vec!["kubecove:self-check".to_owned()],
        };
        let identity =
            EffectiveIdentity::new(PLACEHOLDER_USERNAME, groups.clone(), "kubecove-self-check")
                .map_err(SelfCheckError::Unavailable)?;
        let layer = ImpersonationLayer::probe(Arc::new(identity));
        let client =
            build(self.config.clone(), Some(&layer)).map_err(SelfCheckError::Unavailable)?;
        let api = Api::<SelfSubjectReview>::all(client);
        let review = match bounded(
            api.create(&PostParams::default(), &SelfSubjectReview::default()),
        )
        .await
        {
            Ok(review) => review,
            Err(error) if error.kind == AppErrorKind::Forbidden && check.registered => {
                return Err(SelfCheckError::Violation(
                    "its credential may not impersonate every user and group that this KubeCove server allows. Use the same impersonation and capabilities options for the account in that cluster.".into(),
                ));
            }
            Err(error) if error.kind == AppErrorKind::Forbidden => {
                let hint = if check.read_only.is_some() {
                    " Read-only mode needs constrained impersonation (Kubernetes 1.36 or later with the ConstrainedImpersonation feature gate on). On other clusters, turn read-only mode off and set the impersonation allowlist to groups that only have read access."
                } else {
                    ""
                };
                return Err(SelfCheckError::Violation(format!(
                    "KubeCove's own account cannot impersonate `{PLACEHOLDER_USERNAME}`: {error}.{hint}"
                )));
            }
            Err(error) => return Err(SelfCheckError::Unavailable(error)),
        };
        let seen = review
            .status
            .and_then(|status| status.user_info)
            .unwrap_or_default();
        let groups_seen = groups.iter().all(|group| {
            seen.groups
                .as_ref()
                .is_some_and(|groups| groups.contains(group))
        });
        let subject_seen = seen.extra.as_ref().is_some_and(|extra| {
            extra
                .get(SUBJECT_EXTRA)
                .is_some_and(|values| values.iter().any(|value| value == "kubecove-self-check"))
        });
        if seen.username.as_deref() == Some(PLACEHOLDER_USERNAME) && groups_seen && subject_seen {
            Ok(())
        } else {
            Err(SelfCheckError::Violation(
                "Kubernetes did not apply KubeCove's impersonated username, group and audit subject; a proxy between them may drop the headers".into(),
            ))
        }
    }
}

#[cfg(test)]
#[path = "control_tests.rs"]
mod tests;
