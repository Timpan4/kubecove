//! The only requests a Plan can send, each as a server dry run and as one live write.

use super::{
    admitted,
    ownership::OtherOwners,
    sealed::{self, Sealed},
};
use crate::commands::{
    CapAction, cap_refusal,
    helpers::{normalize_k8s_yaml_value, redact_secret_metadata, resource_json_value},
};
use crate::models::{AppError, YamlViewMode};
use k8s_openapi::api::{
    authorization::v1::{ResourceAttributes, SelfSubjectAccessReview, SelfSubjectAccessReviewSpec},
    core::v1::Pod,
};
use kube::{
    Client,
    api::{
        Api, ApiResource, DeleteParams, DynamicObject, EvictParams, Patch, PatchParams, PostParams,
        Preconditions, PropagationPolicy,
    },
};
use serde_json::Value;
use std::time::Duration;

pub(super) const FIELD_MANAGER: &str = "kubecove";

pub(super) struct Write {
    pub(super) resource: ApiResource,
    /// Absent for a cluster-scoped object.
    pub(super) namespace: Option<String>,
    pub(super) name: String,
    pub(super) change: Change,
}

/// `after` is the reviewed dry-run result. The run compares its own dry run with it.
pub(super) enum Change {
    Create {
        object: Box<DynamicObject>,
        /// Absent when the server could not check the object before the Plan started.
        after: Option<Value>,
    },
    /// The patch holds the reviewed UID and resourceVersion, so Kubernetes refuses another object.
    Patch {
        identity: Identity,
        patch: Value,
        after: Value,
    },
    /// Holds the reviewed UID and resourceVersion like a patch.
    Apply {
        identity: Identity,
        manifest: Value,
        after: Value,
        /// Set when the apply is forced, because it conflicts with an earlier write of `KubeCove`.
        /// These managers keep every field they own, or nothing is written.
        forced: Option<OtherOwners>,
    },
    Delete {
        identity: Identity,
        propagation: Option<PropagationPolicy>,
        /// Set only for a Secret: the reviewed value of the label that lets a Plan delete it.
        registration: Option<String>,
    },
    Evict {
        uid: String,
        grace_period_seconds: Option<u32>,
        pod_timeout: Duration,
    },
    /// The only change to a Secret, other than its deletion.
    Sealed(Sealed),
}

impl Change {
    /// Whether the object must not exist yet.
    pub(super) fn creates(&self) -> bool {
        match self {
            Change::Create { .. } => true,
            Change::Sealed(sealed) => sealed.identity.is_none(),
            _ => false,
        }
    }

    /// Whether this change is one that a Plan may make to a Secret.
    pub(super) fn may_reach_secret(&self) -> bool {
        matches!(
            self,
            Change::Sealed(_)
                | Change::Delete {
                    registration: Some(_),
                    ..
                }
        )
    }
}

pub(super) struct Identity {
    pub(super) uid: String,
    pub(super) resource_version: String,
}

pub(super) enum Permission {
    Allowed,
    Denied(String),
    /// Kubernetes gave no clear answer. This never counts as permission.
    Unknown(String),
}

impl Write {
    pub(super) fn api(&self, client: &Client) -> Api<DynamicObject> {
        match &self.namespace {
            Some(namespace) => Api::namespaced_with(client.clone(), namespace, &self.resource),
            None => Api::all_with(client.clone(), &self.resource),
        }
    }

    /// Sends exactly one request. Only a create, patch or apply answers with an object. A sealed
    /// change is always a dry run here: its live write needs the credential, see [`Sealed::write`].
    pub(super) async fn send(
        &self,
        client: &Client,
        dry_run: bool,
    ) -> Result<Option<DynamicObject>, kube::Error> {
        match &self.change {
            Change::Create { object, .. } => {
                let params = PostParams {
                    dry_run,
                    field_manager: Some(FIELD_MANAGER.into()),
                };
                self.api(client).create(&params, object).await.map(Some)
            }
            Change::Patch { patch, .. } => self
                .api(client)
                .patch(
                    &self.name,
                    &patch_params(PatchParams::default(), dry_run),
                    &Patch::Merge(patch),
                )
                .await
                .map(Some),
            Change::Apply {
                manifest, forced, ..
            } => {
                let params = PatchParams {
                    force: forced.is_some(),
                    ..PatchParams::apply(FIELD_MANAGER)
                };
                self.api(client)
                    .patch(
                        &self.name,
                        &patch_params(params, dry_run),
                        &Patch::Apply(manifest),
                    )
                    .await
                    .map(Some)
            }
            Change::Delete {
                identity,
                propagation,
                registration,
            } => {
                let params = DeleteParams {
                    dry_run,
                    grace_period_seconds: None,
                    propagation_policy: propagation.clone(),
                    preconditions: Some(Preconditions {
                        uid: Some(identity.uid.clone()),
                        resource_version: Some(identity.resource_version.clone()),
                    }),
                };
                if registration.is_some() {
                    sealed::delete(client, self, &params).await?;
                } else {
                    self.api(client).delete(&self.name, &params).await?;
                }
                Ok(None)
            }
            Change::Evict {
                uid,
                grace_period_seconds,
                ..
            } => {
                let params = EvictParams {
                    delete_options: Some(DeleteParams {
                        dry_run: false,
                        grace_period_seconds: *grace_period_seconds,
                        propagation_policy: None,
                        preconditions: Some(Preconditions {
                            uid: Some(uid.clone()),
                            resource_version: None,
                        }),
                    }),
                    // The API server passes this on to the delete options.
                    post_options: PostParams {
                        dry_run,
                        field_manager: None,
                    },
                };
                // The reviewer refuses a Pod without a namespace.
                let namespace = self.namespace.as_deref().unwrap_or_default();
                Api::<Pod>::namespaced(client.clone(), namespace)
                    .evict(&self.name, &params)
                    .await?;
                Ok(None)
            }
            Change::Sealed(sealed) => sealed.dry_run(client, self).await.map(Some),
        }
    }

    /// The part of a dry-run answer that has to stay the same between review and run.
    pub(super) fn after_value(&self, after: &DynamicObject) -> Result<Value, AppError> {
        let mut value = clean_value(after)?;
        if let Change::Create { object, .. } = &self.change {
            admitted::mask_assigned(
                &mut value,
                after.metadata.uid.as_deref(),
                &resource_json_value(object)?,
            );
        }
        Ok(value)
    }

    /// Whether a forced apply takes nothing from another manager. Any other change takes nothing.
    pub(super) fn spares_other_managers(&self, after: Option<&DynamicObject>) -> bool {
        match &self.change {
            Change::Apply {
                forced: Some(others),
                ..
            } => after.is_some_and(|after| others.keep_everything(&after.metadata)),
            _ => true,
        }
    }

    pub(super) fn reviewed_after(&self) -> Option<&Value> {
        match &self.change {
            Change::Create { after, .. } => after.as_ref(),
            Change::Patch { after, .. } | Change::Apply { after, .. } => Some(after),
            Change::Sealed(sealed) => Some(&sealed.after),
            Change::Delete { .. } | Change::Evict { .. } => None,
        }
    }

    /// The live object this write is bound to. A create has none, an eviction binds the UID only.
    pub(super) fn identity(&self) -> Option<&Identity> {
        match &self.change {
            Change::Patch { identity, .. }
            | Change::Apply { identity, .. }
            | Change::Delete { identity, .. } => Some(identity),
            Change::Sealed(sealed) => sealed.identity.as_ref(),
            Change::Create { .. } | Change::Evict { .. } => None,
        }
    }

    pub(super) async fn permission(&self, client: &Client) -> Permission {
        let (verb, subresource) = match self.change {
            _ if self.change.creates() => ("create", None),
            Change::Create { .. }
            | Change::Patch { .. }
            | Change::Apply { .. }
            | Change::Sealed(_) => ("patch", None),
            Change::Delete { .. } => ("delete", None),
            Change::Evict { .. } => ("create", Some("eviction")),
        };
        // The deployment's cap refuses what the user's own RBAC may allow (ADR 0056).
        if let Some(refusal) = cap_refusal(&CapAction {
            verb,
            group: &self.resource.group,
            resource: &self.resource.plural,
            subresource,
            namespace: self.namespace.as_deref(),
        }) {
            return Permission::Denied(refusal);
        }
        // Kubernetes authorizes a create before it reads the name.
        let name = (!self.change.creates()).then(|| self.name.clone());
        let review = SelfSubjectAccessReview {
            spec: SelfSubjectAccessReviewSpec {
                resource_attributes: Some(ResourceAttributes {
                    group: Some(self.resource.group.clone()),
                    version: Some(self.resource.version.clone()),
                    resource: Some(self.resource.plural.clone()),
                    subresource: subresource.map(str::to_owned),
                    verb: Some(verb.into()),
                    namespace: self.namespace.clone(),
                    name,
                    ..Default::default()
                }),
                non_resource_attributes: None,
            },
            ..Default::default()
        };
        let status = Api::<SelfSubjectAccessReview>::all(client.clone())
            .create(&PostParams::default(), &review)
            .await
            .ok()
            .and_then(|review| review.status)
            .filter(|status| status.evaluation_error.as_deref().is_none_or(str::is_empty));

        let resource = match subresource {
            Some(subresource) => format!("{}/{subresource}", self.resource.plural),
            None => self.resource.plural.clone(),
        };
        let place = match &self.namespace {
            Some(namespace) => format!("in namespace {namespace}"),
            None => "in the cluster".into(),
        };
        // The answer can carry detail from an authorizer, so only the outcome is shown.
        match status {
            Some(status) if status.allowed && status.denied != Some(true) => Permission::Allowed,
            Some(_) => Permission::Denied(format!("Kubernetes denied {verb} {resource} {place}.")),
            None => Permission::Unknown(format!(
                "Could not verify permission to {verb} {resource} {place}."
            )),
        }
    }
}

/// The object as it is shown and compared: without server-owned metadata and status, and with the
/// last-applied copy redacted.
pub(super) fn clean_value(object: &DynamicObject) -> Result<Value, AppError> {
    let mut object = object.clone();
    redact_secret_metadata(&mut object.metadata);
    let mut value = resource_json_value(&object)?;
    normalize_k8s_yaml_value(&mut value, YamlViewMode::ApplyClean);
    Ok(value)
}

pub(super) fn patch_params(params: PatchParams, dry_run: bool) -> PatchParams {
    if dry_run { params.dry_run() } else { params }
}
