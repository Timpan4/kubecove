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

    /// An unverified Pod counts as owned: its labels match. `unverified` tells them apart.
    pub(super) fn owns(&self, metadata: &ObjectMeta) -> bool {
        match self {
            Self::Selector => true,
            Self::StatefulSet(target) => target.owns(metadata),
            Self::Deployment { .. } => self
                .replica_set(metadata)
                .is_some_and(|set| !self.disowns(Some(set))),
        }
    }

    /// Whether a read proved that the `ReplicaSet` belongs to something else.
    pub(super) fn disowns(&self, replica_set: Option<&str>) -> bool {
        let (Self::Deployment { replica_sets, .. }, Some(set)) = (self, replica_set) else {
            return false;
        };
        matches!(replica_sets.get(set), Some(ReplicaSetOwner::Other))
    }

    /// The UID that decides who owns the Pod, when that takes a read.
    pub(super) fn replica_set<'a>(&self, metadata: &'a ObjectMeta) -> Option<&'a str> {
        matches!(self, Self::Deployment { .. })
            .then(|| controller(metadata, "apps/v1", "ReplicaSet"))
            .flatten()
            .map(|set| set.uid.as_str())
    }

    /// Why nobody could tell who owns the Pods of this `ReplicaSet`.
    pub(super) fn unverified(&self, replica_set: Option<&str>) -> Option<&str> {
        let Self::Deployment { replica_sets, .. } = self else {
            return None;
        };
        match replica_sets.get(replica_set?) {
            Some(ReplicaSetOwner::Denied(message) | ReplicaSetOwner::Unread(message)) => {
                Some(message)
            }
            Some(ReplicaSetOwner::Deployment | ReplicaSetOwner::Other) => None,
            None => Some("the ReplicaSet was not read"),
        }
    }

    /// Reads each `ReplicaSet` that owns one of `pods` and was not read before. True when a
    /// read that had failed now gave an answer, which can change what known Pods are.
    pub(super) async fn verify(&mut self, client: &Client, namespace: &str, pods: &[Pod]) -> bool {
        let Self::Deployment { uid, replica_sets } = self else {
            return false;
        };
        let mut settled = false;
        let sets: Api<ReplicaSet> = Api::namespaced(client.clone(), namespace);
        // A failed read is tried once per call, however many Pods share the ReplicaSet.
        let mut read = Vec::new();
        for pod in pods {
            let Some(set) = controller(&pod.metadata, "apps/v1", "ReplicaSet") else {
                continue;
            };
            let answered = !matches!(
                replica_sets.get(&set.uid),
                None | Some(ReplicaSetOwner::Unread(_))
            );
            if answered || read.contains(&set.uid) {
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
            let answered = !matches!(owner, ReplicaSetOwner::Unread(_));
            let known = replica_sets.insert(set.uid.clone(), owner).is_some();
            settled |= known && answered;
        }
        settled
    }
}
