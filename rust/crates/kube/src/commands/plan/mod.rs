//! Multi-object reviewed Plans (ADR 0045).
//!
//! A domain crate adds items through [`PlanReviewer`], which checks each one and stores the whole
//! Plan as one review. [`start_plan`] takes that review and runs its items one by one in the
//! session that owns it. `write` holds the only requests a Plan can send.

mod admitted;
mod checks;
mod ownership;
mod reviewer;
mod run;
mod sealed;
mod store;
#[cfg(all(test, feature = "test-support"))]
mod tests;
mod write;

pub use ownership::OtherOwners;
pub use reviewer::{PlanGuard, PlanItemMeta, PlanReviewer};
pub use sealed::{SealedBuild, SealedValues};
pub use store::{PlanRunRegistry, get_plan_run, list_plan_runs, start_plan, stop_plan_run};

use super::{ConnectionFingerprint, ReviewStore, ReviewedOperation};
use crate::models::{
    PlanFailurePolicy, PlanItemReviewState, PlanKind, PlanObjectRef, PlanOperation,
};
use kube::api::DynamicObject;
use write::Write;

/// What Rust reviewed. Public only as the parameter of [`PlanReviewStore`].
pub struct ReviewedPlan {
    cluster_context: String,
    kubeconfig_env_var: Option<String>,
    source_key: String,
    connection_fingerprint: ConnectionFingerprint,
    kind: PlanKind,
    on_failure: PlanFailurePolicy,
    input_digest: String,
    items: Vec<ReviewedItem>,
    guard: Option<PlanGuard>,
}

struct ReviewedItem {
    id: String,
    operation: PlanOperation,
    target: PlanObjectRef,
    review: PlanItemReviewState,
    reason: Option<String>,
    /// No later item starts when this one fails.
    required: bool,
    /// Present only when the item is ready.
    write: Option<Write>,
}

impl ReviewedOperation for ReviewedPlan {
    const LABEL: &'static str = "Plan";
}

/// The one pending, single-use Plan review owned by a backend session.
pub type PlanReviewStore = ReviewStore<ReviewedPlan>;

/// The order in which manifests are sent: Namespace, CRD, configuration, Service, workload,
/// other. A stable sort by this rank keeps the file order inside a rank.
pub fn manifest_rank(api_version: &str, kind: &str) -> u8 {
    let group = api_version.split_once('/').map_or("", |(group, _)| group);
    match (group, kind) {
        ("", "Namespace") => 0,
        ("apiextensions.k8s.io", "CustomResourceDefinition") => 1,
        ("", "ConfigMap" | "PersistentVolume" | "PersistentVolumeClaim")
        | ("storage.k8s.io", "StorageClass") => 2,
        ("", "Service") => 3,
        ("", "Pod")
        | ("apps", "Deployment" | "StatefulSet" | "DaemonSet")
        | ("batch", "Job" | "CronJob") => 4,
        _ => 5,
    }
}

fn cordoned(node: Option<&DynamicObject>) -> bool {
    node.and_then(|node| node.data.pointer("/spec/unschedulable"))
        .and_then(serde_json::Value::as_bool)
        == Some(true)
}

/// Names the object from its own type and metadata. Missing values read as empty.
pub fn object_ref(object: &DynamicObject) -> PlanObjectRef {
    let (api_version, kind) = object
        .types
        .as_ref()
        .map_or_else(Default::default, |types| {
            (types.api_version.clone(), types.kind.clone())
        });
    PlanObjectRef {
        api_version,
        kind,
        namespace: object.metadata.namespace.clone(),
        name: object.metadata.name.clone().unwrap_or_default(),
    }
}

#[cfg(test)]
mod rank_tests {
    use super::manifest_rank;

    #[test]
    fn manifests_are_sent_after_what_they_need() {
        let mut manifests = [
            ("networking.k8s.io/v1", "Ingress"),
            ("apps/v1", "Deployment"),
            ("v1", "ConfigMap"),
            ("batch/v1", "Job"),
            ("v1", "Service"),
            ("v1", "PersistentVolumeClaim"),
            ("example.com/v1", "Service"),
            ("v1", "Namespace"),
        ];
        manifests.sort_by_key(|(version, kind)| manifest_rank(version, kind));
        assert_eq!(
            manifests.map(|(_, kind)| kind),
            [
                "Namespace",
                "ConfigMap",
                "PersistentVolumeClaim",
                "Service",
                "Deployment",
                "Job",
                "Ingress",
                "Service",
            ]
        );
    }
}
