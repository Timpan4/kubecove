//! Permission to patch the exact object, asked for when it is shown, reviewed and written.
use crate::models::{AppError, AppErrorKind, FluxOperationPermission, FluxOperationTarget};
use k8s_openapi::api::authorization::v1::{
    ResourceAttributes, SelfSubjectAccessReview, SelfSubjectAccessReviewSpec,
};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use kube::Client;
use kube::api::{Api, ApiResource, PostParams};
use kubecove_kube::commands::{CapAction, cap_refusal};

pub(super) async fn permission(
    client: &Client,
    resource: &ApiResource,
    target: &FluxOperationTarget,
) -> FluxOperationPermission {
    let required_permission = format!("patch {}.{}", resource.plural, resource.group);
    // The deployment's cap refuses what the user's own RBAC may allow (ADR 0056).
    if let Some(reason) = cap_refusal(&CapAction {
        verb: "patch",
        group: &resource.group,
        resource: &resource.plural,
        subresource: None,
        namespace: Some(&target.namespace),
    }) {
        return FluxOperationPermission {
            allowed: false,
            reason,
            required_permission,
        };
    }
    // The answer can carry detail from an authorizer, so only the outcome is shown.
    let (allowed, reason) = match review(client, resource, target).await {
        Some(true) => (true, "Allowed".to_string()),
        Some(false) => (false, format!("Kubernetes denied {required_permission}.")),
        None => (
            false,
            format!("Could not verify permission to {required_permission}."),
        ),
    };
    FluxOperationPermission {
        allowed,
        reason,
        required_permission,
    }
}

pub(super) async fn authorize(
    client: &Client,
    resource: &ApiResource,
    target: &FluxOperationTarget,
) -> Result<(), AppError> {
    let permission = permission(client, resource, target).await;
    if permission.allowed {
        Ok(())
    } else {
        Err(AppError::new(permission.reason, AppErrorKind::Forbidden))
    }
}

/// `None` when Kubernetes gave no clear answer, which never counts as permission.
async fn review(
    client: &Client,
    resource: &ApiResource,
    target: &FluxOperationTarget,
) -> Option<bool> {
    let review = SelfSubjectAccessReview {
        metadata: ObjectMeta::default(),
        spec: SelfSubjectAccessReviewSpec {
            resource_attributes: Some(ResourceAttributes {
                group: Some(resource.group.clone()),
                version: Some(resource.version.clone()),
                resource: Some(resource.plural.clone()),
                verb: Some("patch".into()),
                namespace: Some(target.namespace.clone()),
                name: Some(target.name.clone()),
                ..ResourceAttributes::default()
            }),
            non_resource_attributes: None,
        },
        status: None,
    };
    let status = Api::<SelfSubjectAccessReview>::all(client.clone())
        .create(&PostParams::default(), &review)
        .await
        .ok()?
        .status?;
    if status
        .evaluation_error
        .is_some_and(|error| !error.is_empty())
    {
        return None;
    }
    Some(status.allowed && status.denied != Some(true))
}
