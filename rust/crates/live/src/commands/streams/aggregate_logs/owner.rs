//! Decides whether a Pod that matches a workload's selector belongs to it.
//! Labels alone also match Pods of another workload, or of a deleted one with
//! the same name, so controller UIDs decide.
use crate::commands::helpers::StatefulSetTarget;
use k8s_openapi::{
    api::{apps::v1::ReplicaSet, core::v1::Pod},
    apimachinery::pkg::apis::meta::v1::{ObjectMeta, OwnerReference},
};
use kube::{Client, api::Api};
use std::collections::HashMap;

/// What a `ReplicaSet` read said about its owner.
pub(super) enum ReplicaSetOwner {
    Deployment,
    Other,
    /// Not readable with these permissions. It is not read again.
    Denied(String),
    /// The read failed. The next Pod event reads it again.
    Unread(String),
}

#[derive(Default)]
pub(super) enum PodOwner {
    /// A Service owns no Pods; its selector is the whole definition.
    #[default]
    Selector,
    StatefulSet(StatefulSetTarget),
    Deployment {
        uid: String,
        /// By `ReplicaSet` UID.
        replica_sets: HashMap<String, ReplicaSetOwner>,
    },
}

fn controller<'a>(
    metadata: &'a ObjectMeta,
    api_version: &str,
    kind: &str,
) -> Option<&'a OwnerReference> {
    metadata.owner_references.iter().flatten().find(|owner| {
        owner.controller == Some(true) && owner.api_version == api_version && owner.kind == kind
    })
}

impl PodOwner {
    pub(super) fn deployment(uid: String) -> Self {
        Self::Deployment {
            uid,
            replica_sets: HashMap::new(),
        }
    }

    /// An unverified Pod counts as owned: its labels match, and `unverified` says so.
    pub(super) fn owns(&self, metadata: &ObjectMeta) -> bool {
        match self {
            Self::Selector => true,
            Self::StatefulSet(target) => target.owns(metadata),
            Self::Deployment { replica_sets, .. } => controller(metadata, "apps/v1", "ReplicaSet")
                .is_some_and(|set| {
                    !matches!(replica_sets.get(&set.uid), Some(ReplicaSetOwner::Other))
                }),
        }
    }

    pub(super) fn unverified(&self) -> Option<&str> {
        let Self::Deployment { replica_sets, .. } = self else {
            return None;
        };
        replica_sets.values().find_map(|owner| match owner {
            ReplicaSetOwner::Denied(message) | ReplicaSetOwner::Unread(message) => {
                Some(message.as_str())
            }
            ReplicaSetOwner::Deployment | ReplicaSetOwner::Other => None,
        })
    }

    /// Reads each `ReplicaSet` that owns one of `pods` and was not read before.
    pub(super) async fn verify(&mut self, client: &Client, namespace: &str, pods: &[Pod]) {
        let Self::Deployment { uid, replica_sets } = self else {
            return;
        };
        let sets: Api<ReplicaSet> = Api::namespaced(client.clone(), namespace);
        // A failed read is tried once per call, however many Pods share the ReplicaSet.
        let mut read = Vec::new();
        for pod in pods {
            let Some(set) = controller(&pod.metadata, "apps/v1", "ReplicaSet") else {
                continue;
            };
            let settled = !matches!(
                replica_sets.get(&set.uid),
                None | Some(ReplicaSetOwner::Unread(_))
            );
            if settled || read.contains(&set.uid) {
                continue;
            }
            read.push(set.uid.clone());
            let result =
                tokio::time::timeout(kubecove_kube::REQUEST_READ_TIMEOUT, sets.get(&set.name))
                    .await;
            let owner = match result {
                Ok(Ok(found)) => {
                    let owned = found.metadata.uid.as_deref() == Some(set.uid.as_str())
                        && controller(&found.metadata, "apps/v1", "Deployment")
                            .is_some_and(|deployment| deployment.uid == *uid);
                    if owned {
                        ReplicaSetOwner::Deployment
                    } else {
                        ReplicaSetOwner::Other
                    }
                }
                Ok(Err(kube::Error::Api(status))) if status.code == 404 => ReplicaSetOwner::Other,
                Ok(Err(kube::Error::Api(status))) if status.code == 403 => {
                    ReplicaSetOwner::Denied("ReplicaSets cannot be read".into())
                }
                Ok(Err(_)) => ReplicaSetOwner::Unread("the ReplicaSet read failed".into()),
                Err(_) => ReplicaSetOwner::Unread("the ReplicaSet read timed out".into()),
            };
            replica_sets.insert(set.uid.clone(), owner);
        }
    }
}
