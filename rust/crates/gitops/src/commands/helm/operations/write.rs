//! The only requests an operation can send for objects, hooks and CRDs, each as a server dry run
//! and as one live write.
use super::{
    access::{Access, Refusal},
    objects::{Target, connection_failed},
};
use crate::commands::helpers::{normalize_k8s_yaml_value, resource_json_value};
use crate::models::{AppError, AppErrorKind, PlanItemReviewState, YamlViewMode, kube_error_kind};
use kube::{
    Client, Resource as _,
    api::{
        DeleteParams, DynamicObject, Patch, PatchParams, PostParams, Preconditions,
        PropagationPolicy,
    },
    core::{Request, request::Error as Unsendable},
};
use kubecove_kube::commands::helpers::write_outcome::{plain_error, status_code};
use serde_json::{Value, json};

/// Helm's own manager name, so that a later `helm upgrade` owns the same fields.
pub(super) const FIELD_MANAGER: &str = "helm";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Identity {
    pub(super) uid: String,
    pub(super) resource_version: String,
}

impl Identity {
    pub(super) fn of(object: &DynamicObject) -> Result<Self, AppError> {
        let known = |value: &Option<String>| value.clone().filter(|value| !value.is_empty());
        known(&object.metadata.uid)
            .zip(known(&object.metadata.resource_version))
            .map(|(uid, resource_version)| Self {
                uid,
                resource_version,
            })
            .ok_or_else(|| {
                AppError::new(
                    "Kubernetes returned an object without a UID or resourceVersion.",
                    AppErrorKind::InvalidResource,
                )
            })
    }
}

/// An object as the review saw it. `None` means that it did not exist.
pub(super) struct Expected {
    pub(super) target: Target,
    pub(super) identity: Option<Identity>,
}

/// The reviewed live object.
pub(super) struct Live {
    pub(super) identity: Identity,
    /// Without status and server-owned metadata.
    pub(super) content: Value,
}

pub(super) enum Change {
    /// Fails when the object exists.
    Create(Value),
    /// Like `Create`, with the stored text. The API server reads it as Helm does, so it needs no
    /// engine.
    CreateYaml(String),
    /// Server-side apply, never forced. It also creates, because fields that are created in another
    /// way would stay when a later chart drops them.
    Apply(Value),
    /// Helm's three-way merge for a release without server-side apply.
    Patch {
        patch: Value,
        strategic: bool,
    },
    Delete,
}

pub(super) struct Write {
    pub(super) target: Target,
    pub(super) change: Change,
    /// Absent when the object must not exist yet.
    pub(super) live: Option<Live>,
    /// The dry-run answer for an object that exists, without server-owned fields.
    pub(super) after: Option<Value>,
    /// False when the server cannot check it before an earlier step ran.
    pub(super) checked: bool,
}

/// What the review found out about a write.
pub(super) enum Verdict {
    /// With the object after the dry run, except for a deletion or an unchecked write.
    Ready(Option<Value>),
    Refused(Refusal),
}

impl Write {
    pub(super) fn identity(&self) -> Option<&Identity> {
        self.live.as_ref().map(|live| &live.identity)
    }

    fn accesses(&self) -> Vec<Access> {
        let verbs: &[&'static str] = match &self.change {
            Change::Create(_) | Change::CreateYaml(_) => &["create"],
            Change::Apply(_) if self.live.is_none() => &["create", "patch"],
            Change::Apply(_) | Change::Patch { .. } => &["patch"],
            Change::Delete => &["delete"],
        };
        verbs
            .iter()
            .map(|&verb| Access::new(verb, &self.target))
            .collect()
    }

    /// Sends exactly one request. `identity` binds it to one live object.
    pub(super) async fn send(
        &self,
        client: &Client,
        identity: Option<&Identity>,
        dry_run: bool,
    ) -> Result<Option<DynamicObject>, kube::Error> {
        let api = self.target.api(client);
        let name = &self.target.name;
        let create = PostParams {
            dry_run,
            field_manager: Some(FIELD_MANAGER.into()),
        };
        let patch = PatchParams {
            dry_run,
            ..PatchParams::apply(FIELD_MANAGER)
        };
        match &self.change {
            Change::Create(manifest) => {
                // Nothing was sent then, and the error has to say so.
                let object: DynamicObject = serde_json::from_value(manifest.clone())
                    .map_err(|error| kube::Error::BuildRequest(Unsendable::SerializeBody(error)))?;
                api.create(&create, &object).await.map(Some)
            }
            Change::CreateYaml(manifest) => {
                let url = DynamicObject::url_path(
                    &self.target.resource,
                    self.target.namespace.as_deref(),
                );
                let mut request = Request::new(url)
                    .create(&create, manifest.clone().into_bytes())
                    .map_err(kube::Error::BuildRequest)?;
                if let Ok(yaml) = "application/yaml".parse() {
                    request.headers_mut().insert("content-type", yaml);
                }
                client.request(request).await.map(Some)
            }
            Change::Apply(manifest) => {
                let manifest = bound(manifest, identity);
                let params = patch.validation_strict();
                api.patch(name, &params, &Patch::Apply(&manifest))
                    .await
                    .map(Some)
            }
            Change::Patch {
                patch: change,
                strategic,
            } => {
                let change = bound(change, identity);
                if *strategic {
                    api.patch(name, &patch, &Patch::Strategic(&change)).await
                } else {
                    api.patch(name, &patch, &Patch::Merge(&change)).await
                }
                .map(Some)
            }
            Change::Delete => {
                let params = DeleteParams {
                    dry_run,
                    grace_period_seconds: None,
                    propagation_policy: Some(PropagationPolicy::Background),
                    // The resourceVersion moves with every status update, also because of the
                    // deletions before this one. The run compares it before its first write.
                    preconditions: identity.map(|identity| Preconditions {
                        uid: Some(identity.uid.clone()),
                        resource_version: None,
                    }),
                };
                api.delete(name, &params).await?;
                Ok(None)
            }
        }
    }

    /// Permission and the server dry run. `Err` when the connection itself failed.
    pub(super) async fn examine(&self, client: &Client) -> Result<Verdict, AppError> {
        for access in self.accesses() {
            if let Err(mut refusal) = access.check(client).await {
                refusal.reason.push('.');
                return Ok(Verdict::Refused(refusal));
            }
        }
        if !self.checked {
            return Ok(Verdict::Ready(None));
        }
        match self.send(client, self.identity(), true).await {
            Ok(object) => Ok(Verdict::Ready(object.as_ref().map(content).transpose()?)),
            Err(error) => self.dry_run_refusal(error).map(Verdict::Refused),
        }
    }

    fn dry_run_refusal(&self, error: kube::Error) -> Result<Refusal, AppError> {
        let kind = kube_error_kind(&error);
        let code = status_code(&error).unwrap_or_default();
        if connection_failed(kind) {
            return Err(plain_error(error));
        }
        let state = match (code, kind) {
            (_, AppErrorKind::Forbidden | AppErrorKind::AdmissionDenied) => {
                PlanItemReviewState::Denied
            }
            (408 | 429, _) => PlanItemReviewState::Unavailable,
            (400..=499, _) => PlanItemReviewState::Blocked,
            _ => PlanItemReviewState::Unavailable,
        };
        Ok(Refusal {
            state,
            reason: self.refusal(error),
        })
    }

    /// The sentence for a request that Kubernetes refused. It can quote values.
    pub(super) fn refusal(&self, error: kube::Error) -> String {
        let conflict = status_code(&error) == Some(409);
        let error = plain_error(error);
        if error.kind == AppErrorKind::FieldManagerConflict {
            return format!(
                "Another field manager owns fields that this chart sets, and KubeCove does not take them over. {}",
                error.message
            );
        }
        if !conflict {
            error.message
        } else if self.live.is_none() {
            "An object with this name exists now. It was not changed.".into()
        } else {
            CHANGED.into()
        }
    }
}

pub(super) const CHANGED: &str =
    "The object changed since it was read for the review, so this step left it alone.";

/// Makes the API server refuse the write when the object is not the expected one.
fn bound(body: &Value, identity: Option<&Identity>) -> Value {
    let mut body = body.clone();
    if let Some(identity) = identity
        && let Some(root) = body.as_object_mut()
    {
        let metadata = root.entry("metadata").or_insert_with(|| json!({}));
        metadata["uid"] = json!(identity.uid);
        metadata["resourceVersion"] = json!(identity.resource_version);
    }
    body
}

/// The object as it is compared: without status and server-owned metadata.
pub(super) fn content(object: &DynamicObject) -> Result<Value, AppError> {
    let mut value = resource_json_value(object)?;
    normalize_k8s_yaml_value(&mut value, YamlViewMode::ApplyClean);
    Ok(value)
}
