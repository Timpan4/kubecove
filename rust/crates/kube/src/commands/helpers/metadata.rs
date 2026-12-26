use crate::commands::flux_catalog::GENERATOR_RECONCILE;
use crate::commands::helpers::k8s_creation_timestamp_to_rfc3339;
use crate::models::{
    HealthAssessment, OwnerReferenceSummary, ResourceFields, ResourceHealth, ResourceSummary,
};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use std::sync::Arc;

mod claims;
mod flux_inventory;
mod ownership;

pub use claims::{GitOpsClaim, flux_operator_owner, git_ops_claims};
pub use flux_inventory::{
    FluxOwnershipIndex, enrich_resource_summaries_with_flux_inventory, fetch_flux_ownership_index,
    filter_flux_ownership_index, parse_inventory_id, read_flux_ownership_index,
};
#[cfg(feature = "bench-support")]
pub use flux_inventory::{
    MAX_FLUX_INVENTORY_ENTRIES, MAX_FLUX_OWNER_OBJECTS, flux_ownership_index_from_fetched_objects,
};
pub use ownership::{argo_app_name, extract_git_ops_owner};

const LABEL_HELM_RELEASE_NAME: &str = "helm.sh/release";

pub fn extract_owner_ref(metadata: &ObjectMeta) -> Option<String> {
    metadata
        .owner_references
        .as_ref()
        .and_then(|refs| refs.iter().next())
        .map(|r| r.name.clone())
}

pub fn extract_owner_ref_summary(metadata: &ObjectMeta) -> Option<OwnerReferenceSummary> {
    metadata
        .owner_references
        .as_ref()
        .and_then(|refs| {
            refs.iter()
                .find(|reference| reference.controller == Some(true))
        })
        .map(|r| OwnerReferenceSummary {
            api_version: r.api_version.clone(),
            kind: r.kind.clone(),
            name: r.name.clone(),
            uid: r.uid.clone(),
        })
}

pub fn extract_helm_release(metadata: &ObjectMeta) -> Option<String> {
    metadata
        .labels
        .as_ref()
        .and_then(|labels| labels.get(LABEL_HELM_RELEASE_NAME))
        .cloned()
}

/// Whether a row reads the label or annotation `key`. Rows keep only ownership evidence and what
/// suspends an `ArtifactGenerator`, so list decoders skip every other label and annotation.
pub fn is_ownership_key(key: &str) -> bool {
    matches!(key, LABEL_HELM_RELEASE_NAME | GENERATOR_RECONCILE) || ownership::is_git_ops_key(key)
}

/// Identity, timestamps and ownership evidence shared by every summary of a typed object.
pub fn base_resource_summary(
    kind: &str,
    api_version: &str,
    cluster: &str,
    metadata: &ObjectMeta,
    age: String,
    health_assessment: HealthAssessment,
) -> ResourceSummary {
    let identity = RowIdentity {
        name: metadata.name.clone(),
        namespace: metadata.namespace.clone(),
        uid: metadata.uid.clone(),
        owner_ref: extract_owner_ref(metadata),
        controller_owner: extract_owner_ref_summary(metadata),
    };

    identity.into_summary(kind, api_version, cluster, metadata, age, health_assessment)
}

/// [`base_resource_summary`] for metadata the caller no longer needs: its strings are moved.
pub fn base_resource_summary_from(
    kind: &str,
    api_version: &str,
    cluster: &str,
    mut metadata: ObjectMeta,
    age: String,
    health_assessment: HealthAssessment,
) -> ResourceSummary {
    let owners = metadata.owner_references.take().unwrap_or_default();
    let identity = RowIdentity {
        name: metadata.name.take(),
        namespace: metadata.namespace.take(),
        uid: metadata.uid.take(),
        owner_ref: owners.first().map(|owner| owner.name.clone()),
        controller_owner: owners
            .into_iter()
            .find(|owner| owner.controller == Some(true))
            .map(|owner| OwnerReferenceSummary {
                api_version: owner.api_version,
                kind: owner.kind,
                name: owner.name,
                uid: owner.uid,
            }),
    };

    identity.into_summary(
        kind,
        api_version,
        cluster,
        &metadata,
        age,
        health_assessment,
    )
}

struct RowIdentity {
    name: Option<String>,
    namespace: Option<String>,
    uid: Option<String>,
    owner_ref: Option<String>,
    controller_owner: Option<OwnerReferenceSummary>,
}

impl RowIdentity {
    /// Reads only labels, annotations and the creation time from `metadata`.
    fn into_summary(
        self,
        kind: &str,
        api_version: &str,
        cluster: &str,
        metadata: &ObjectMeta,
        age: String,
        health_assessment: HealthAssessment,
    ) -> ResourceSummary {
        let git_ops_owner = extract_git_ops_owner(metadata);
        let argo_app = argo_app_name(git_ops_owner.as_ref());

        ResourceSummary::from(ResourceFields {
            kind: kind.to_string(),
            cluster: cluster.to_string(),
            name: self.name.unwrap_or_default(),
            namespace: self.namespace,
            age,
            api_version: Some(api_version.to_string()),
            group: None,
            version: None,
            plural: None,
            namespaced: None,
            dynamic: None,
            health: ResourceHealth::Unknown,
            health_assessment,
            created_at: k8s_creation_timestamp_to_rfc3339(&metadata.creation_timestamp),
            status: None,
            ready: None,
            restarts: None,
            owner_ref: self.owner_ref,
            uid: self.uid,
            controller_owner: self.controller_owner.map(Arc::new),
            argo_app,
            helm_release: extract_helm_release(metadata),
            git_ops_owner,
            git_ops_ownership_partial: false,
            printer: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use k8s_openapi::apimachinery::pkg::apis::meta::v1::OwnerReference;

    #[test]
    fn owner_ref_summary_is_absent_without_owner_references() {
        let metadata = ObjectMeta {
            name: Some("api".to_string()),
            ..Default::default()
        };

        assert_eq!(extract_owner_ref_summary(&metadata), None);
    }

    #[test]
    fn owner_ref_summary_selects_controller_reference() {
        let metadata = ObjectMeta {
            owner_references: Some(vec![
                OwnerReference {
                    api_version: "example/v1".to_string(),
                    kind: "Observer".to_string(),
                    name: "audit".to_string(),
                    uid: "uid-observer".to_string(),
                    controller: Some(false),
                    ..Default::default()
                },
                OwnerReference {
                    api_version: "apps/v1".to_string(),
                    kind: "ReplicaSet".to_string(),
                    name: "api-abc".to_string(),
                    uid: "uid-controller".to_string(),
                    controller: Some(true),
                    ..Default::default()
                },
            ]),
            ..Default::default()
        };

        assert_eq!(extract_owner_ref(&metadata), Some("audit".to_string()));
        assert_eq!(
            extract_owner_ref_summary(&metadata),
            Some(crate::models::OwnerReferenceSummary {
                api_version: "apps/v1".to_string(),
                kind: "ReplicaSet".to_string(),
                name: "api-abc".to_string(),
                uid: "uid-controller".to_string(),
            })
        );
    }

    #[test]
    fn owner_ref_summary_is_absent_without_controller_reference() {
        let metadata = ObjectMeta {
            owner_references: Some(vec![OwnerReference {
                api_version: "example/v1".to_string(),
                kind: "Observer".to_string(),
                name: "audit".to_string(),
                uid: "uid-observer".to_string(),
                controller: Some(false),
                ..Default::default()
            }]),
            ..Default::default()
        };

        assert_eq!(extract_owner_ref(&metadata), Some("audit".to_string()));
        assert_eq!(extract_owner_ref_summary(&metadata), None);
    }
}
