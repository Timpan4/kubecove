//! Permission to add the container and to attach to it, asked for when it is shown, reviewed and
//! written. A container that nobody can attach to would only leave its mark on the Pod.
use crate::models::{AppError, AppErrorKind, DebugPermission, DebugPodTarget};
use futures_util::future::join_all;
use k8s_openapi::api::authorization::v1::{
    ResourceAttributes, SelfSubjectAccessReview, SelfSubjectAccessReviewSpec,
};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use kube::Client;
use kube::api::{Api, PostParams};
use kubecove_kube::commands::{CapAction, cap_refusal};

/// Attach opens a WebSocket with a GET, which Kubernetes authorizes as `get`. Newer versions
/// check `create` for the same request too.
const REQUIRED: [(&str, &str); 3] = [
    ("patch", "ephemeralcontainers"),
    ("create", "attach"),
    ("get", "attach"),
];

pub(super) async fn permissions(client: &Client, target: &DebugPodTarget) -> Vec<DebugPermission> {
    join_all(REQUIRED.map(|(verb, subresource)| permission(client, target, verb, subresource)))
        .await
}

pub(super) async fn authorize(
    client: &Client,
    target: &DebugPodTarget,
) -> Result<Vec<DebugPermission>, AppError> {
    let permissions = permissions(client, target).await;
    match permissions.iter().find(|permission| !permission.allowed) {
        Some(denied) => Err(AppError::new(
            denied.reason.clone(),
            AppErrorKind::Forbidden,
        )),
        None => Ok(permissions),
    }
}

async fn permission(
    client: &Client,
    target: &DebugPodTarget,
    verb: &str,
    subresource: &str,
) -> DebugPermission {
    let required_permission = format!("{verb} pods/{subresource}");
    if let Some(reason) = cap_refusal(&CapAction {
        verb,
        group: "",
        resource: "pods",
        subresource: Some(subresource),
        namespace: Some(&target.namespace),
    }) {
        return DebugPermission {
            allowed: false,
            reason,
            required_permission,
        };
    }
    // The answer can carry detail from an authorizer, so only the outcome is shown.
    let (allowed, reason) = match review(client, target, verb, subresource).await {
        Some(true) => (true, "Allowed".to_string()),
        Some(false) => (false, format!("Kubernetes denied {required_permission}.")),
        None => (
            false,
            format!("Could not verify permission to {required_permission}."),
        ),
    };
    DebugPermission {
        allowed,
        reason,
        required_permission,
    }
}

/// `None` when Kubernetes gave no clear answer, which never counts as permission.
async fn review(
    client: &Client,
    target: &DebugPodTarget,
    verb: &str,
    subresource: &str,
) -> Option<bool> {
    let review = SelfSubjectAccessReview {
        metadata: ObjectMeta::default(),
        spec: SelfSubjectAccessReviewSpec {
            resource_attributes: Some(ResourceAttributes {
                group: Some(String::new()),
                version: Some("v1".into()),
                resource: Some("pods".into()),
                subresource: Some(subresource.into()),
                verb: Some(verb.into()),
                namespace: Some(target.namespace.clone()),
                name: Some(target.pod_name.clone()),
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
