//! Permission for each request, asked for when it is reviewed and again before the first write.
use super::objects::{Target, place};
use crate::models::{HelmStorageKind, PlanItemReviewState};
use k8s_openapi::api::authorization::v1::{
    ResourceAttributes, SelfSubjectAccessReview, SelfSubjectAccessReviewSpec,
};
use kube::{
    Client,
    api::{Api, PostParams},
};
use kubecove_kube::commands::{CapAction, cap_refusal};

pub(super) struct Access {
    verb: &'static str,
    group: String,
    version: String,
    plural: String,
    namespace: Option<String>,
    name: Option<String>,
}

/// `state` is `Denied`, or `Unavailable` when Kubernetes gave no clear answer. Neither counts as
/// permission.
pub(super) struct Refusal {
    pub(super) state: PlanItemReviewState,
    pub(super) reason: String,
}

impl Access {
    pub(super) fn new(verb: &'static str, target: &Target) -> Self {
        Self {
            verb,
            group: target.resource.group.clone(),
            version: target.resource.version.clone(),
            plural: target.resource.plural.clone(),
            namespace: target.namespace.clone(),
            // Kubernetes authorizes a create before it reads the name.
            name: (verb != "create").then(|| target.name.clone()),
        }
    }

    pub(super) fn records(verb: &'static str, storage: HelmStorageKind, namespace: &str) -> Self {
        Self {
            verb,
            group: String::new(),
            version: "v1".into(),
            plural: match storage {
                HelmStorageKind::Secret => "secrets",
                HelmStorageKind::ConfigMap => "configmaps",
            }
            .into(),
            namespace: Some(namespace.into()),
            name: None,
        }
    }

    /// Such as `create secrets in apps`.
    pub(super) fn label(&self) -> String {
        let place = place(self.namespace.as_deref());
        format!("{} {} {place}", self.verb, self.plural)
    }

    pub(super) async fn check(&self, client: &Client) -> Result<(), Refusal> {
        // The deployment's cap refuses what the user's own RBAC may allow (ADR 0056).
        if let Some(reason) = cap_refusal(&CapAction {
            verb: self.verb,
            group: &self.group,
            resource: &self.plural,
            subresource: None,
            namespace: self.namespace.as_deref(),
        }) {
            return Err(Refusal {
                state: PlanItemReviewState::Denied,
                reason: reason.trim_end_matches('.').to_owned(),
            });
        }
        let review = SelfSubjectAccessReview {
            spec: SelfSubjectAccessReviewSpec {
                resource_attributes: Some(ResourceAttributes {
                    group: Some(self.group.clone()),
                    version: Some(self.version.clone()),
                    resource: Some(self.plural.clone()),
                    verb: Some(self.verb.into()),
                    namespace: self.namespace.clone(),
                    name: self.name.clone(),
                    ..ResourceAttributes::default()
                }),
                non_resource_attributes: None,
            },
            ..SelfSubjectAccessReview::default()
        };
        let status = Api::<SelfSubjectAccessReview>::all(client.clone())
            .create(&PostParams::default(), &review)
            .await
            .ok()
            .and_then(|review| review.status)
            .filter(|status| status.evaluation_error.as_deref().is_none_or(str::is_empty));
        // The answer can carry detail from an authorizer, so only the outcome is shown.
        match status {
            Some(status) if status.allowed && status.denied != Some(true) => Ok(()),
            Some(_) => Err(Refusal {
                state: PlanItemReviewState::Denied,
                reason: format!("Kubernetes denied {}", self.label()),
            }),
            None => Err(Refusal {
                state: PlanItemReviewState::Unavailable,
                reason: format!("Could not verify permission to {}", self.label()),
            }),
        }
    }
}

/// The writes of a release record that the operation needs.
pub(super) async fn check_records(
    client: &Client,
    verbs: &[&'static str],
    storage: HelmStorageKind,
    namespace: &str,
) -> Result<(), Refusal> {
    for &verb in verbs {
        Access::records(verb, storage, namespace)
            .check(client)
            .await
            .map_err(|refusal| Refusal {
                reason: format!("{}, and a release record needs it.", refusal.reason),
                ..refusal
            })?;
    }
    Ok(())
}
