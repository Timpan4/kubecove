//! Reads and dry runs of definitions. Nothing here writes.
use super::draft::{Draft, clean, group_of, shown};
use super::{error_at, title};
use crate::commands::gitops_crd::find_api_resource;
use crate::models::{
    AppError, AppErrorKind, DefinitionBasis, DefinitionDifference, DefinitionIssue,
    DefinitionPartial, DefinitionPartialKind, PlanObjectRef,
};
use kube::Client;
use kube::api::{Api, ApiResource, DynamicObject, Patch, PatchParams, PostParams, TypeMeta};
use kubecove_kube::commands::address_secrets::hide_in_error;
use kubecove_kube::commands::helpers::list_params;
use serde_json::{Map, Value, json};

/// One context, for as long as one preview or guard runs.
pub(super) struct Reader {
    pub(super) client: Client,
}

impl Reader {
    pub(super) async fn resource(
        &self,
        api_version: &str,
        kind: &str,
    ) -> Result<ApiResource, AppError> {
        let resource = find_api_resource(&self.client, group_of(api_version), kind).await?;
        let resource = resource.ok_or_else(|| {
            AppError::new(
                format!("This cluster does not serve {kind} of {api_version}."),
                AppErrorKind::UnsupportedOperation,
            )
        })?;
        if resource.api_version != api_version {
            return Err(AppError::new(
                format!(
                    "This cluster prefers {kind} in {}. Change the apiVersion {api_version} in the draft.",
                    resource.api_version
                ),
                AppErrorKind::Validation,
            ));
        }
        Ok(resource)
    }

    pub(super) fn api(
        &self,
        resource: &ApiResource,
        namespace: Option<&str>,
    ) -> Api<DynamicObject> {
        match namespace {
            Some(namespace) => Api::namespaced_with(self.client.clone(), namespace, resource),
            None => Api::all_with(self.client.clone(), resource),
        }
    }

    pub(super) async fn find(
        &self,
        resource: &ApiResource,
        reference: &PlanObjectRef,
    ) -> Result<Option<DynamicObject>, AppError> {
        self.api(resource, reference.namespace.as_deref())
            .get_opt(&reference.name)
            .await
            .map_err(AppError::from)
    }

    /// Every object of the kind, with its types set. Empty when the kind is not served.
    pub(super) async fn list(
        &self,
        group: &str,
        kind: &str,
        namespace: Option<&str>,
    ) -> Result<Vec<DynamicObject>, AppError> {
        let Some(resource) = find_api_resource(&self.client, group, kind).await? else {
            return Ok(Vec::new());
        };
        let mut items = self
            .api(&resource, namespace)
            .list(&list_params())
            .await
            .map_err(AppError::from)?
            .items;
        for item in &mut items {
            item.types.get_or_insert_with(|| TypeMeta {
                api_version: resource.api_version.clone(),
                kind: resource.kind.clone(),
            });
        }
        Ok(items)
    }
}

/// What a failed read leaves open. Cancellation and an expired sign-in stay errors.
pub(super) fn unread(
    error: AppError,
    what: &str,
    object: Option<PlanObjectRef>,
) -> Result<DefinitionPartial, AppError> {
    let why = match error.kind {
        AppErrorKind::Cancelled | AppErrorKind::CredentialUnavailable => return Err(error),
        AppErrorKind::Forbidden => "you have no permission to read it",
        AppErrorKind::NotFound => "it does not exist",
        _ => "the read failed",
    };
    Ok(DefinitionPartial {
        kind: DefinitionPartialKind::Unreadable,
        message: format!("{what}: {why}."),
        object,
    })
}

/// The merge patch from the live object to the draft. Labels, annotations and the spec can change.
pub(super) fn merge_patch(live: &DynamicObject, draft: &Draft) -> Result<Value, AppError> {
    let (before, after) = (clean(live)?, clean(&draft.object)?);
    let mut patch = Map::new();
    let mut metadata = Map::new();
    for field in ["labels", "annotations"] {
        let pointer = format!("/metadata/{field}");
        let empty = json!({});
        if let Some(change) = difference(
            before.pointer(&pointer).unwrap_or(&empty),
            after.pointer(&pointer).unwrap_or(&empty),
        ) {
            metadata.insert(field.into(), change);
        }
    }
    if !metadata.is_empty() {
        patch.insert("metadata".into(), Value::Object(metadata));
    }
    let roots = |value: &Value| -> Vec<String> {
        value
            .as_object()
            .into_iter()
            .flat_map(Map::keys)
            .filter(|key| !matches!(key.as_str(), "apiVersion" | "kind" | "metadata"))
            .cloned()
            .collect()
    };
    let mut keys = roots(&before);
    keys.extend(roots(&after));
    keys.sort();
    keys.dedup();
    for key in keys {
        match (before.get(&key), after.get(&key)) {
            (Some(before), Some(after)) => {
                if let Some(change) = difference(before, after) {
                    patch.insert(key, change);
                }
            }
            (Some(_), None) => {
                patch.insert(key, Value::Null);
            }
            (None, Some(after)) => {
                patch.insert(key, after.clone());
            }
            (None, None) => {}
        }
    }
    Ok(Value::Object(patch))
}

/// RFC 7386. `None` when the values are the same.
fn difference(before: &Value, after: &Value) -> Option<Value> {
    let (Value::Object(old), Value::Object(new)) = (before, after) else {
        return (before != after).then(|| after.clone());
    };
    let mut patch = Map::new();
    for key in old.keys().filter(|key| !new.contains_key(*key)) {
        patch.insert(key.clone(), Value::Null);
    }
    for (key, value) in new {
        match old.get(key) {
            Some(known) => {
                if let Some(change) = difference(known, value) {
                    patch.insert(key.clone(), change);
                }
            }
            None => {
                patch.insert(key.clone(), value.clone());
            }
        }
    }
    (!patch.is_empty()).then_some(Value::Object(patch))
}

/// What the API server makes of one definition.
pub(super) struct Checked {
    pub(super) difference: Option<DefinitionDifference>,
    pub(super) issue: Option<DefinitionIssue>,
    pub(super) partial: Option<DefinitionPartial>,
}

/// A server dry run of the exact write that a review would make. When Kubernetes does not allow
/// it, the draft itself is compared and the difference says so.
pub(super) async fn check(
    reader: &Reader,
    resource: &ApiResource,
    live: Option<&DynamicObject>,
    draft: &Draft,
) -> Result<Checked, AppError> {
    let mut none = Checked {
        difference: None,
        issue: None,
        partial: None,
    };
    let api = reader.api(resource, draft.reference.namespace.as_deref());
    let answer = if let Some(live) = live {
        let mut patch = merge_patch(live, draft)?;
        if patch.as_object().is_none_or(Map::is_empty) {
            return Ok(none);
        }
        patch["metadata"]["uid"] = json!(live.metadata.uid);
        patch["metadata"]["resourceVersion"] = json!(live.metadata.resource_version);
        api.patch(
            &draft.reference.name,
            &PatchParams::default().dry_run(),
            &Patch::Merge(&patch),
        )
        .await
    } else {
        let params = PostParams {
            dry_run: true,
            ..PostParams::default()
        };
        api.create(&params, &draft.object).await
    };
    let before = live.map(clean).transpose()?;
    let (basis, after) = match answer {
        Ok(after) => (DefinitionBasis::ServerDryRun, clean(&after)?),
        Err(error) => {
            let refused = matches!(&error, kube::Error::Api(status) if matches!(status.code, 400 | 409 | 422));
            let error = AppError::from(error);
            if refused {
                let target = &draft.reference;
                let why = hide_in_error(&target.api_version, &target.kind, error.message);
                let message = format!("Kubernetes refuses the draft: {why}");
                none.issue = Some(error_at(target, "", message));
            } else {
                let what = format!("The server dry run of {}", title(&draft.reference));
                let mut partial = unread(error, &what, Some(draft.reference.clone()))?;
                partial.message =
                    format!("{what} was not possible, so the draft is compared as written.");
                none.partial = Some(partial);
            }
            (DefinitionBasis::LocalRender, clean(&draft.object)?)
        }
    };
    none.difference = Some(DefinitionDifference {
        basis,
        object: draft.reference.clone(),
        before_yaml: before
            .as_ref()
            .map(|before| shown(before, None))
            .transpose()?,
        after_yaml: Some(shown(&after, before.as_ref())?),
        withheld_reason: None,
    });
    Ok(none)
}
