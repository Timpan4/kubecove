//! Test adapter for the source-policy seam: every selector resolves to one
//! mock client, and each client request records its intent.

use super::{ClientIntent, ClusterAccess, Source, SourcePolicy};
use crate::commands::helpers::{client_cache::CachedClient, session_scope::SessionScope};
use kube::Client;
use std::sync::{Arc, Mutex};

pub const FIXED_SOURCE_KEY: &str = "kubeconfigSource=fixed";
pub(super) const DEFAULT_FIXED_CONNECTION_TAG: &str = "fixed-v1";

pub struct FixedClusterAccess {
    client: CachedClient,
    intents: Mutex<Vec<ClientIntent>>,
    connection_tag: Mutex<String>,
}

impl FixedClusterAccess {
    pub fn new(client: Client) -> Arc<Self> {
        Arc::new(Self {
            client: client.into(),
            intents: Mutex::default(),
            connection_tag: Mutex::new(DEFAULT_FIXED_CONNECTION_TAG.to_string()),
        })
    }

    /// The connection fingerprint produced by a freshly created `FixedClusterAccess`.
    pub fn default_connection_fingerprint(cluster_context: &str) -> super::ConnectionFingerprint {
        super::fingerprint::fixed_fingerprint(
            FIXED_SOURCE_KEY,
            cluster_context,
            DEFAULT_FIXED_CONNECTION_TAG,
        )
    }

    /// Simulates a resolved endpoint or principal change under the same fixed source.
    pub fn set_connection_tag(&self, tag: impl Into<String>) {
        *self.connection_tag.lock().expect("connection tag lock") = tag.into();
    }

    pub(super) fn connection_tag(&self) -> String {
        self.connection_tag
            .lock()
            .expect("connection tag lock")
            .clone()
    }

    /// A session whose requests resolve every selector to this adapter.
    pub fn scope(self: &Arc<Self>) -> Arc<SessionScope> {
        SessionScope::with_source_policy(None, SourcePolicy::Fixed(Arc::clone(self)))
    }

    pub fn access(self: &Arc<Self>) -> ClusterAccess {
        ClusterAccess {
            source_key: FIXED_SOURCE_KEY.to_string(),
            source_label: Some("fixed".to_string()),
            source: Source::Fixed(Arc::clone(self)),
            list_reads: None,
        }
    }

    /// The intents requested so far, in order.
    pub fn intents(&self) -> Vec<ClientIntent> {
        self.intents.lock().expect("intent log lock").clone()
    }

    pub(super) fn client(&self, intent: ClientIntent) -> CachedClient {
        self.intents.lock().expect("intent log lock").push(intent);
        self.client.clone()
    }
}
