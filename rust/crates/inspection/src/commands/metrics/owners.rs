//! What the workload rollup reads from Pods and `ReplicaSets`.
use k8s_openapi::apimachinery::pkg::apis::meta::v1::OwnerReference;
use kubecove_kube::commands::list_projection::Typed;
use serde::{Deserialize, Deserializer, de::IgnoredAny};
use std::marker::PhantomData;

fn controller_owner(owners: &[OwnerReference]) -> Option<&OwnerReference> {
    owners
        .iter()
        .find(|owner| owner.controller == Some(true))
        .or_else(|| owners.first())
}

#[derive(Clone)]
pub(crate) struct OwnerIdentity<Name> {
    pub(crate) kind: Name,
    pub(crate) name: Name,
}

/// An object the workload rollup reads: its identity and its owner's kind and name.
pub(crate) trait OwnedObject {
    fn namespace(&self) -> Option<&str>;
    fn name(&self) -> Option<&str>;
    fn owner(&self) -> Option<OwnerIdentity<&str>>;
}

impl<K: kube::Resource> OwnedObject for K {
    fn namespace(&self) -> Option<&str> {
        self.meta().namespace.as_deref()
    }

    fn name(&self) -> Option<&str> {
        self.meta().name.as_deref()
    }

    fn owner(&self) -> Option<OwnerIdentity<&str>> {
        let owner = controller_owner(self.meta().owner_references.as_deref()?)?;
        Some(OwnerIdentity {
            kind: owner.kind.as_str(),
            name: owner.name.as_str(),
        })
    }
}

/// A listed `K` reduced to what [`OwnedObject`] reads.
#[derive(Clone)]
pub(super) struct OwnerRow<K> {
    namespace: Option<String>,
    name: Option<String>,
    owner: Option<OwnerIdentity<String>>,
    kind: PhantomData<fn() -> K>,
}

impl<'de, K: k8s_openapi::Resource> Deserialize<'de> for OwnerRow<K> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let metadata = Typed::<K, IgnoredAny, IgnoredAny>::deserialize(deserializer)?.metadata;
        let owner = metadata
            .owner_references
            .as_deref()
            .and_then(controller_owner)
            .map(|owner| OwnerIdentity {
                kind: owner.kind.clone(),
                name: owner.name.clone(),
            });

        Ok(Self {
            owner,
            namespace: metadata.namespace,
            name: metadata.name,
            kind: PhantomData,
        })
    }
}

impl<K> OwnedObject for OwnerRow<K> {
    fn namespace(&self) -> Option<&str> {
        self.namespace.as_deref()
    }

    fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    fn owner(&self) -> Option<OwnerIdentity<&str>> {
        let owner = self.owner.as_ref()?;
        Some(OwnerIdentity {
            kind: owner.kind.as_str(),
            name: owner.name.as_str(),
        })
    }
}
