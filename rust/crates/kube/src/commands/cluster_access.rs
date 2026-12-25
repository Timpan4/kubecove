//! Cluster access by intent (ADR 0026). A request resolves one `ClusterAccess`
//! from its session's source policy and its kubeconfig selector, then asks it
//! for clients named by what they are for. The intent picks the ADR 0009 client
//! path and whether a source whose configured paths fail to load may fall back
//! to the default kubeconfig.

mod clients;
mod credential_identity;
mod fingerprint;
#[cfg(feature = "test-support")]
mod fixed;
mod plugin_path;

use super::{
    ClusterLiveStore,
    helpers::{
        client_cache::CachedClient, credential_mode::impersonation_context,
        session_scope::SessionScope,
    },
    kubeconfig::{
        KubeconfigSource, cluster_contexts_from_kubeconfig, is_source_key, normalize_env_var,
    },
    live_store::context_cache_key,
    shared_list::{ListClient, ListReads},
};
use crate::models::{AppError, AppErrorKind, ClusterContext};
pub use clients::REQUEST_READ_TIMEOUT;
pub use fingerprint::ConnectionFingerprint;
pub(crate) use fingerprint::forwarded_bearer_token_digest;
#[cfg(feature = "test-support")]
pub use fixed::{FIXED_SOURCE_KEY, FixedClusterAccess};
use kube::Client;
use std::{fmt, sync::Arc};

/// What a request wants a Kubernetes client for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientIntent {
    /// A finite read: rotating and cancellable, may fall back to the default kubeconfig.
    Read,
    /// A dry run, preflight or state read before a cluster-changing action:
    /// rotating and cancellable, fails closed.
    Preview,
    /// A confirmed write: not cancelled by workspace rotation, fails closed.
    ConfirmedOperation,
    /// A port-forward, Pod exec or Argo CD Service tunnel: long-lived, fails closed.
    LiveSession,
    /// A view-owned watch or log stream: long-lived, may fall back.
    Stream,
}

/// Which kubeconfig sources a session's requests may select.
#[derive(Clone)]
pub(crate) enum SourcePolicy {
    /// The desktop user's own machine: a selector may name any environment
    /// variable.
    Local,
    /// A server session: a selector may name only the operator's configured
    /// environment variable or source key (ADR 0026).
    Operator,
    /// Every selector resolves to one test adapter.
    #[cfg(feature = "test-support")]
    Fixed(Arc<FixedClusterAccess>),
}

/// One request's resolved Kubernetes access: the source it reads and the
/// clients it hands out by intent. Cloning shares the resolved source.
#[derive(Clone)]
pub struct ClusterAccess {
    source_key: String,
    source_label: Option<String>,
    source: Source,
    list_reads: Option<Arc<ListReads>>,
}

// Shows only the key and label, which never contain paths or credentials.
impl fmt::Debug for ClusterAccess {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ClusterAccess")
            .field("source_key", &self.source_key)
            .field("source_label", &self.source_label)
            .finish_non_exhaustive()
    }
}

#[derive(Clone)]
enum Source {
    Kubeconfig(Arc<KubeconfigSource>),
    #[cfg(feature = "test-support")]
    Fixed(Arc<FixedClusterAccess>),
}

impl ClusterAccess {
    /// Resolves the calling session's access for one request. `selector` is
    /// the request's `kubeconfigEnvVar` argument: an environment variable
    /// name, a source key, or nothing for the configured source.
    pub fn resolve(selector: Option<&str>) -> Result<Self, AppError> {
        match SessionScope::current_or_process().source_policy() {
            SourcePolicy::Local => {
                let env_var = selector.filter(|value| !is_source_key(value));
                Ok(Self::from_kubeconfig(KubeconfigSource::from_persisted(
                    env_var,
                )?))
            }
            SourcePolicy::Operator => Ok(Self::from_kubeconfig(operator_source(selector)?)),
            #[cfg(feature = "test-support")]
            SourcePolicy::Fixed(fixed) => Ok(fixed.access()),
        }
    }

    pub(crate) fn from_kubeconfig(source: KubeconfigSource) -> Self {
        Self {
            source_key: source.key(),
            source_label: source.show_source_labels().then(|| source.label()),
            source: Source::Kubeconfig(Arc::new(source)),
            list_reads: None,
        }
    }

    /// Reads one kubeconfig file, so tests need no process environment.
    #[cfg(any(feature = "test-support", test))]
    pub fn from_kubeconfig_file(path: std::path::PathBuf) -> Self {
        Self::from_kubeconfig(KubeconfigSource::from_e2e_path(path))
    }

    /// Identifies the resolved source in caches, live-session scope and Argo
    /// CD connection scope. It never contains paths or credentials.
    pub fn source_key(&self) -> &str {
        &self.source_key
    }

    /// The source's display label, or `None` when source labels are hidden.
    pub fn source_label(&self) -> Option<&str> {
        self.source_label.as_deref()
    }

    /// The contexts the resolved source defines.
    pub fn contexts(&self) -> Result<Vec<ClusterContext>, AppError> {
        match &self.source {
            Source::Kubeconfig(source) => {
                let mut contexts = cluster_contexts_from_kubeconfig(&source.read_kubeconfig()?);
                // Startup checked the server's privileges on this cluster. Registered ones have
                // their own credential and check.
                if let Some(home) = impersonation_context() {
                    contexts.retain(|context| context.name == home);
                    let registered = super::remote_clusters::names();
                    contexts.extend(registered.into_iter().filter(|name| name != home).map(
                        |name| ClusterContext {
                            name,
                            is_current: false,
                        },
                    ));
                }
                Ok(contexts)
            }
            #[cfg(feature = "test-support")]
            Source::Fixed(_) => Ok(Vec::new()),
        }
    }

    pub async fn read_client(&self, cluster_context: &str) -> Result<Client, AppError> {
        self.client(ClientIntent::Read, cluster_context).await
    }

    /// Lets the lists of [`Self::list_client`] share downloads with the other
    /// readers of `live_store`.
    #[must_use]
    pub fn sharing_lists(mut self, live_store: &ClusterLiveStore) -> Self {
        self.list_reads = Some(Arc::clone(live_store.list_reads()));
        self
    }

    /// The read client, for whole lists that other readers may load too.
    pub async fn list_client(&self, cluster_context: &str) -> Result<ListClient, AppError> {
        let CachedClient { client, id } = self
            .cached_client(ClientIntent::Read, cluster_context)
            .await?;
        let Some(reads) = &self.list_reads else {
            return Ok(client.into());
        };

        let context = context_cache_key(&self.source_key, cluster_context);
        // The source key names files, not what they hold. Only the client knows
        // the endpoint and credentials, and whether its workspace was left.
        let key_prefix = format!("{context}|{id}|");

        Ok(ListClient::sharing(client, Arc::clone(reads), key_prefix))
    }

    pub async fn preview_client(&self, cluster_context: &str) -> Result<Client, AppError> {
        self.client(ClientIntent::Preview, cluster_context).await
    }

    /// Resolves one kubeconfig snapshot, computes its `ConnectionFingerprint`,
    /// and builds a preview client directly from that same snapshot.
    pub async fn preview_client_bound(
        &self,
        cluster_context: &str,
    ) -> Result<(Client, ConnectionFingerprint), AppError> {
        self.bound_client(ClientIntent::Preview, cluster_context, None)
            .await
    }

    pub async fn confirmed_operation_client(
        &self,
        cluster_context: &str,
    ) -> Result<Client, AppError> {
        self.client(ClientIntent::ConfirmedOperation, cluster_context)
            .await
    }

    /// Resolves one kubeconfig snapshot, verifies its `ConnectionFingerprint`
    /// matches `expected` before building any client or invoking exec plugins,
    /// and returns a confirmed-operation client built from that exact snapshot.
    pub async fn confirmed_operation_client_bound(
        &self,
        cluster_context: &str,
        expected: &ConnectionFingerprint,
    ) -> Result<Client, AppError> {
        let (client, _) = self
            .bound_client(
                ClientIntent::ConfirmedOperation,
                cluster_context,
                Some(expected),
            )
            .await?;
        Ok(client)
    }

    pub async fn live_session_client(&self, cluster_context: &str) -> Result<Client, AppError> {
        self.client(ClientIntent::LiveSession, cluster_context)
            .await
    }

    pub async fn stream_client(&self, cluster_context: &str) -> Result<Client, AppError> {
        self.client(ClientIntent::Stream, cluster_context).await
    }

    async fn client(
        &self,
        intent: ClientIntent,
        cluster_context: &str,
    ) -> Result<Client, AppError> {
        let cached = self.cached_client(intent, cluster_context).await?;
        Ok(cached.client)
    }

    async fn cached_client(
        &self,
        intent: ClientIntent,
        cluster_context: &str,
    ) -> Result<CachedClient, AppError> {
        match &self.source {
            Source::Kubeconfig(source) => {
                clients::client(source, &self.source_key, intent, cluster_context).await
            }
            #[cfg(feature = "test-support")]
            Source::Fixed(fixed) => Ok(fixed.client(intent)),
        }
    }

    async fn bound_client(
        &self,
        intent: ClientIntent,
        cluster_context: &str,
        expected: Option<&ConnectionFingerprint>,
    ) -> Result<(Client, ConnectionFingerprint), AppError> {
        match &self.source {
            Source::Kubeconfig(source) => {
                clients::bound_client(
                    Arc::clone(source),
                    &self.source_key,
                    intent,
                    cluster_context,
                    expected,
                )
                .await
            }
            #[cfg(feature = "test-support")]
            Source::Fixed(fixed) => {
                let mode = super::helpers::credential_mode::credential_mode();
                let scope = SessionScope::current();
                let fingerprint = fingerprint::fixed_connection_fingerprint(
                    &self.source_key,
                    cluster_context,
                    &fixed.connection_tag(),
                    mode,
                    scope.as_deref(),
                )?;
                if let Some(expected) = expected
                    && &fingerprint != expected
                {
                    return Err(AppError::new(
                        "resolved cluster connection changed since the action was reviewed; review the action again",
                        AppErrorKind::Validation,
                    ));
                }
                Ok((fixed.client(intent).client, fingerprint))
            }
        }
    }
}

/// The operator's configured source, when `selector` names it. The check reads
/// only the operator's settings, never the environment variable or files a
/// client named.
fn operator_source(selector: Option<&str>) -> Result<KubeconfigSource, AppError> {
    let configured = KubeconfigSource::from_persisted(None)?;
    let Some(selector) = selector else {
        return Ok(configured);
    };
    let names_configured = if is_source_key(selector) {
        selector == configured.key()
    } else {
        normalize_env_var(Some(selector)) == configured.env_var()
    };
    if names_configured {
        Ok(configured)
    } else {
        Err(AppError::new(
            "this kubeconfig source is not configured on the server; the server operator sets its kubeconfig sources",
            AppErrorKind::Kubeconfig,
        ))
    }
}

#[cfg(test)]
mod tests;
