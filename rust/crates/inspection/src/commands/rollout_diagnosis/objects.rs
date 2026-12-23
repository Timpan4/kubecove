//! Object identity shared by the rollout read.

use crate::models::RolloutObjectRef;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;

pub(super) const REVISION_ANNOTATION: &str = "deployment.kubernetes.io/revision";

pub(super) struct Scope {
    pub(super) cluster: String,
    pub(super) namespace: String,
}

pub(super) fn live_uid(metadata: &ObjectMeta) -> Option<&str> {
    metadata.uid.as_deref().filter(|uid| !uid.is_empty())
}

pub(super) fn revision_number(metadata: &ObjectMeta) -> Option<u64> {
    metadata
        .annotations
        .as_ref()?
        .get(REVISION_ANNOTATION)?
        .parse()
        .ok()
}

pub(super) fn object_ref<K>(scope: &Scope, object: &K) -> RolloutObjectRef
where
    K: kube::Resource,
    K::DynamicType: Default,
{
    let dynamic = K::DynamicType::default();
    RolloutObjectRef {
        cluster: scope.cluster.clone(),
        api_version: K::api_version(&dynamic).into_owned(),
        kind: K::kind(&dynamic).into_owned(),
        namespace: scope.namespace.clone(),
        name: object.meta().name.clone().unwrap_or_default(),
        uid: object.meta().uid.clone().unwrap_or_default(),
    }
}

/// The controlling owner, when it is an `apps/v1` object of this kind.
pub(super) fn controller(
    scope: &Scope,
    metadata: &ObjectMeta,
    kind: &str,
) -> Option<RolloutObjectRef> {
    metadata
        .owner_references
        .iter()
        .flatten()
        .find(|owner| {
            owner.controller == Some(true) && owner.kind == kind && owner.api_version == "apps/v1"
        })
        .map(|owner| RolloutObjectRef {
            cluster: scope.cluster.clone(),
            api_version: owner.api_version.clone(),
            kind: owner.kind.clone(),
            namespace: scope.namespace.clone(),
            name: owner.name.clone(),
            uid: owner.uid.clone(),
        })
}
