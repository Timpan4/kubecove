//! Whether the user may see the administration of a provider. Reading Applications, Kustomizations
//! or Helm releases never answers yes.
use crate::models::GitOpsAdminAccess;
use k8s_openapi::api::authorization::v1::{
    ResourceAttributes, SelfSubjectAccessReview, SelfSubjectAccessReviewSpec,
};
use kube::Client;
use kube::api::{Api, PostParams};
use kubecove_kube::commands::{CapAction, cap_refusal};

/// One permission that only an administrator of the provider has.
pub(super) struct Required<'a> {
    pub(super) verb: &'a str,
    /// Empty for the core group.
    pub(super) group: &'a str,
    pub(super) resource: &'a str,
    pub(super) namespace: &'a str,
}

/// Listing Secrets where Argo CD runs already shows every credential it has, so it is the
/// permission of someone who administers that instance.
pub(super) async fn argo(client: &Client, namespace: &str) -> GitOpsAdminAccess {
    check(
        client,
        &Required {
            verb: "list",
            group: "",
            resource: "secrets",
            namespace,
        },
    )
    .await
}

/// Any answer but a clear yes keeps the administration closed.
pub(super) async fn check(client: &Client, required: &Required<'_>) -> GitOpsAdminAccess {
    let resource = if required.group.is_empty() {
        required.resource.to_owned()
    } else {
        format!("{}.{}", required.resource, required.group)
    };
    let required_permission = format!("{} {resource} in {}", required.verb, required.namespace);
    let refusal = cap_refusal(&CapAction {
        verb: required.verb,
        group: required.group,
        resource: required.resource,
        subresource: None,
        namespace: Some(required.namespace),
    });
    if refusal.is_some() {
        return GitOpsAdminAccess {
            allowed: false,
            required_permission,
            reason: refusal,
        };
    }
    let reason = match review(client, required).await {
        Some(true) => None,
        Some(false) => Some(format!(
            "Administration needs {required_permission}. Access to Applications does not include it."
        )),
        None => Some(format!(
            "Could not verify permission to {required_permission}."
        )),
    };
    GitOpsAdminAccess {
        allowed: reason.is_none(),
        required_permission,
        reason,
    }
}

/// `None` when Kubernetes gave no clear answer, which never counts as permission.
async fn review(client: &Client, required: &Required<'_>) -> Option<bool> {
    let review = SelfSubjectAccessReview {
        spec: SelfSubjectAccessReviewSpec {
            resource_attributes: Some(ResourceAttributes {
                group: Some(required.group.to_owned()),
                resource: Some(required.resource.to_owned()),
                verb: Some(required.verb.to_owned()),
                namespace: Some(required.namespace.to_owned()),
                ..Default::default()
            }),
            non_resource_attributes: None,
        },
        ..Default::default()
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
