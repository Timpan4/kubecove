//! Clusters that an operator registered next to `KubeCove`'s own (ADR 0056). The server's
//! control client publishes them here once it has verified each credential. Sessions reach
//! them only by impersonation, and never see the credential.

use super::helpers::{
    credential_mode::{CredentialMode, credential_mode, impersonation_context},
    impersonation::configure_server_account,
};
use super::identity::digest;
use crate::models::{AppError, AppErrorKind};
use kube::{
    Config,
    config::{KubeConfigOptions, Kubeconfig},
};
use std::{
    collections::BTreeMap,
    fmt,
    sync::{Arc, RwLock},
};

static CLUSTERS: RwLock<BTreeMap<String, Arc<RemoteCluster>>> = RwLock::new(BTreeMap::new());

/// Tests that publish share the clusters of the process.
#[cfg(test)]
pub(crate) static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// One version of one registration. A client works only while it is the published one.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Registration {
    pub(crate) name: String,
    /// Covers what decides where requests go and as whom, but not the credential, so that
    /// renewing one ends no session.
    pub(crate) digest: [u8; 32],
}

impl Registration {
    pub(crate) fn is_current(&self) -> bool {
        CLUSTERS
            .read()
            .expect("cluster registry lock")
            .get(&self.name)
            .is_some_and(|cluster| {
                cluster.registration.digest == self.digest && cluster.connection.is_ok()
            })
    }
}

pub struct RemoteCluster {
    registration: Registration,
    use_assigned_identity: bool,
    /// The verified connection, or why there is none. It has one context.
    connection: Result<Kubeconfig, String>,
    credential: [u8; 32],
}

// Never shows the credential.
impl fmt::Debug for RemoteCluster {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteCluster")
            .field("name", &self.registration.name)
            .field("available", &self.connection.is_ok())
            .finish_non_exhaustive()
    }
}

impl RemoteCluster {
    pub(crate) fn new(
        registration: Registration,
        use_assigned_identity: bool,
        credential: [u8; 32],
        connection: Result<Kubeconfig, String>,
    ) -> Self {
        Self {
            registration,
            use_assigned_identity,
            connection,
            credential,
        }
    }

    pub(crate) fn registration(&self) -> &Registration {
        &self.registration
    }

    pub(crate) fn credential(&self) -> &[u8; 32] {
        &self.credential
    }

    pub(crate) fn is_available(&self) -> bool {
        self.connection.is_ok()
    }

    /// Whether the username and groups that `KubeCove` assigns count here, and not only what
    /// the sign-in provider says.
    pub(crate) fn uses_assigned_identity(&self) -> bool {
        self.use_assigned_identity
    }

    /// Separates cached clients of different registrations and credentials.
    pub(crate) fn fingerprint(&self) -> u64 {
        let bytes = digest(
            b"remote-cluster",
            &[&self.registration.digest, &self.credential],
        );
        u64::from_be_bytes(std::array::from_fn(|index| bytes[index]))
    }

    pub(crate) fn kubeconfig(&self) -> Result<Kubeconfig, AppError> {
        self.connection.clone().map_err(|reason| {
            AppError::new(
                format!(
                    "The cluster {} is not available: {reason}",
                    self.registration.name
                ),
                AppErrorKind::Cluster,
            )
        })
    }

    pub(crate) async fn config(&self) -> Result<Config, AppError> {
        config(self.kubeconfig()?, &self.registration.name).await
    }
}

/// A client configuration that can only use what the registration names.
pub(crate) async fn config(kubeconfig: Kubeconfig, context: &str) -> Result<Config, AppError> {
    let options = KubeConfigOptions {
        context: Some(context.to_owned()),
        ..Default::default()
    };
    let mut config = Config::from_custom_kubeconfig(kubeconfig, &options)
        .await
        .map_err(AppError::from)?;
    configure_server_account(&mut config)?;
    Ok(config)
}

/// Replaces the published clusters.
pub(crate) fn publish(clusters: BTreeMap<String, Arc<RemoteCluster>>) {
    *CLUSTERS.write().expect("cluster registry lock") = clusters;
}

/// The registered cluster that `context` names. `KubeCove`'s own cluster is never one.
pub(crate) fn find(mode: CredentialMode, context: &str) -> Option<Arc<RemoteCluster>> {
    if mode != CredentialMode::Impersonation || impersonation_context() == Some(context) {
        return None;
    }
    CLUSTERS
        .read()
        .expect("cluster registry lock")
        .get(context)
        .cloned()
}

/// Names this version of the registered cluster `context`. `None` for any other cluster.
pub fn registered_cluster_id(context: &str) -> Option<String> {
    use fmt::Write;

    let cluster = find(credential_mode(), context)?;
    let mut id = String::with_capacity(64);
    for byte in cluster.registration.digest {
        let _ = write!(id, "{byte:02x}");
    }
    Some(id)
}

/// Every registered cluster, also those that are not available, so people see why.
pub(crate) fn names() -> Vec<String> {
    CLUSTERS
        .read()
        .expect("cluster registry lock")
        .keys()
        .cloned()
        .collect()
}
