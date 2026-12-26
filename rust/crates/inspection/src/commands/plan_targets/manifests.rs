//! Local manifests or one Kustomize entry as create and apply items (ADR 0047).
use crate::commands::builtin_kinds::{manifest_can_apply, manifest_can_create};
use crate::commands::helpers::{git_ops_claims, validate_namespace, validate_path_segment};
use crate::commands::manifest_projects::cluster::{ServedKind, served_kind};
use crate::commands::manifest_projects::objects::{group_of, is_secret, object_ref, title};
use crate::commands::manifest_projects::render::without_server_fields;
use crate::commands::manifest_projects::render_for_plan;
use crate::models::{
    AppError, AppErrorKind, PlanInputFile, PlanItemOrigin, PlanItemReviewState, PlanObjectRef,
    PlanOperation, redact_sensitive_detail,
};
use kube::Error as KubeError;
use kube::api::DynamicObject;
use kubecove_kube::commands::plan::{PlanItemMeta, PlanReviewer, manifest_rank};
use serde_json::Value;
use std::collections::BTreeMap;

const MAX_ITEMS: usize = 200;
const NAMESPACE_KEPT: &str = "This Namespace already exists. KubeCove does not change Namespaces, so the edits in the file are not applied.";

struct Item {
    target: PlanObjectRef,
    value: Value,
    origin: PlanItemOrigin,
}

pub(super) async fn review(
    reviewer: &mut PlanReviewer,
    files: &[PlanInputFile],
    kustomize_entry: Option<&str>,
    default_namespace: Option<&str>,
) -> Result<(), AppError> {
    validate_namespace(default_namespace)?;
    let (rendered, error) = render_for_plan(files, kustomize_entry).await?;
    if let Some(error) = error {
        let place = error.origin.map_or_else(String::new, |origin| {
            origin.line.map_or_else(
                || format!("{}: ", origin.path),
                |line| format!("{}:{line}: ", origin.path),
            )
        });
        reviewer.block(format!("{place}{}", error.message));
        return Ok(());
    }
    let mut items: Vec<Item> = rendered
        .objects
        .into_iter()
        .filter_map(|object| {
            Some(Item {
                target: object_ref(&object.value)?,
                value: without_server_fields(object.value),
                origin: object.origin,
            })
        })
        .collect();
    if items.is_empty() {
        reviewer.block("This entry renders no objects.".to_owned());
        return Ok(());
    }
    if items.len() > MAX_ITEMS {
        return Err(AppError::new(
            format!("A Plan can have at most {MAX_ITEMS} objects"),
            AppErrorKind::Validation,
        ));
    }
    items.sort_by_key(|item| manifest_rank(&item.target.api_version, &item.target.kind));

    let mut review = Review {
        reviewer,
        default_namespace,
        kinds: BTreeMap::new(),
    };
    for item in items {
        review.item(item).await?;
    }
    Ok(())
}

struct Review<'a> {
    reviewer: &'a mut PlanReviewer,
    default_namespace: Option<&'a str>,
    kinds: BTreeMap<(String, String), Option<ServedKind>>,
}

impl Review<'_> {
    async fn item(&mut self, item: Item) -> Result<(), AppError> {
        let Item {
            mut target,
            mut value,
            origin,
        } = item;
        let mut meta = PlanItemMeta::new(PlanOperation::Apply, format!("Apply {}", title(&target)));
        meta.origin = Some(origin);
        if is_secret(&value) {
            let reason = "KubeCove does not apply Secrets. Create it in another way.";
            self.note(target, PlanItemReviewState::Excluded, reason, meta);
            return Ok(());
        }
        let group = group_of(&target.api_version).to_owned();
        let can_create = manifest_can_create(&group, &target.kind);
        let can_apply = manifest_can_apply(&group, &target.kind);
        if !can_create && !can_apply {
            let reason = format!("A Plan does not create or change {} objects.", target.kind);
            self.note(target, PlanItemReviewState::Blocked, &reason, meta);
            return Ok(());
        }
        if validate_path_segment(&target.name, "name").is_err()
            || validate_namespace(target.namespace.as_deref()).is_err()
        {
            let reason = "The name or namespace is not valid in Kubernetes.";
            self.note(target, PlanItemReviewState::Blocked, reason, meta);
            return Ok(());
        }
        let client = self.reviewer.client();
        let key = (target.api_version.clone(), target.kind.clone());
        if !self.kinds.contains_key(&key) {
            match served_kind(&client, &target).await {
                Ok(kind) => {
                    self.kinds.insert(key.clone(), kind);
                }
                Err(error) => {
                    self.unreadable(target, &error, meta);
                    return Ok(());
                }
            }
        }
        let Some(Some(kind)) = self.kinds.get(&key) else {
            let reason = format!(
                "This cluster does not serve {} {}.",
                target.api_version, target.kind
            );
            self.note(target, PlanItemReviewState::Blocked, &reason, meta);
            return Ok(());
        };
        if !kind.namespaced {
            target.namespace = None;
        } else if target.namespace.is_none() {
            target.namespace = self.default_namespace.map(str::to_owned);
        }
        let Some(api) = kind.api(client, target.namespace.as_deref()) else {
            let reason = "This object names no namespace. Set a default namespace.";
            self.note(target, PlanItemReviewState::Blocked, reason, meta);
            return Ok(());
        };
        set_namespace(&mut value, target.namespace.as_deref());
        let (resource, namespaced) = (kind.resource.clone(), kind.namespaced);
        let live = match api.get_opt(&target.name).await {
            Ok(live) => live,
            Err(error) => {
                self.unreadable(target, &error, meta);
                return Ok(());
            }
        };
        if let Some(live) = &live
            && group.is_empty()
            && target.kind == "Namespace"
        {
            let live = serde_json::to_value(live)
                .map_err(|error| AppError::new(error.to_string(), AppErrorKind::Serialization))?;
            let (state, reason) = if adds_nothing(&value, &live) {
                (
                    PlanItemReviewState::Unchanged,
                    "The object already matches.",
                )
            } else {
                (PlanItemReviewState::Excluded, NAMESPACE_KEPT)
            };
            self.note(target, state, reason, meta);
            return Ok(());
        }
        let refused = match &live {
            None if !can_create => Some(format!(
                "It does not exist, and a Plan does not create {} objects.",
                target.kind
            )),
            Some(_) if !can_apply => Some(format!(
                "It already exists, and a Plan does not change {} objects.",
                target.kind
            )),
            _ => None,
        };
        if let Some(reason) = refused {
            self.note(target, PlanItemReviewState::Blocked, &reason, meta);
            return Ok(());
        }
        let Ok(object) = serde_json::from_value::<DynamicObject>(value) else {
            let reason = "The metadata of this object is not valid.";
            self.note(target, PlanItemReviewState::Blocked, reason, meta);
            return Ok(());
        };
        meta.effect = format!("Apply {}", title(&target));
        let Some(live) = live else {
            meta.operation = PlanOperation::Create;
            meta.effect = format!("Create {}", title(&target));
            return self
                .reviewer
                .create(&resource, namespaced, object, meta)
                .await;
        };
        let claims = git_ops_claims(&live.metadata, &resource.group, &resource.kind);
        if let Some(claim) = claims.claims.first() {
            let (api_version, provider) = match claim.kind {
                "Application" => ("argoproj.io/v1alpha1", "Argo CD"),
                "HelmRelease" => ("helm.toolkit.fluxcd.io/v2", "Flux"),
                _ => ("kustomize.toolkit.fluxcd.io/v1", "Flux"),
            };
            meta.notices.push(format!(
                "{provider} {} {} manages this object and can overwrite the change. Change its source instead.",
                claim.kind, claim.name
            ));
            meta.managed_by = Some(PlanObjectRef {
                api_version: api_version.to_owned(),
                kind: claim.kind.to_owned(),
                namespace: claim.namespace.clone(),
                name: claim.name.clone(),
            });
        }
        self.reviewer.apply(&resource, &live, object, meta).await
    }

    fn unreadable(&mut self, target: PlanObjectRef, error: &KubeError, meta: PlanItemMeta) {
        let (state, reason) = match error {
            KubeError::Api(status) if status.code == 403 => (
                PlanItemReviewState::Denied,
                redact_sensitive_detail(&status.message),
            ),
            KubeError::Api(status) => (
                PlanItemReviewState::Unavailable,
                redact_sensitive_detail(&status.message),
            ),
            _ => (
                PlanItemReviewState::Unavailable,
                "The cluster did not answer, so this object was not checked.".to_owned(),
            ),
        };
        self.note(target, state, &reason, meta);
    }

    fn note(
        &mut self,
        target: PlanObjectRef,
        state: PlanItemReviewState,
        reason: &str,
        meta: PlanItemMeta,
    ) {
        self.reviewer.note(target, state, reason.to_owned(), meta);
    }
}

/// Whether `live` already has every field that `file` sets. A null or an empty map sets nothing that
/// an absent field does not have. Lists have to be equal.
fn adds_nothing(file: &Value, live: &Value) -> bool {
    match file {
        Value::Null => live.is_null(),
        Value::Object(fields) => {
            (live.is_object() || live.is_null())
                && fields
                    .iter()
                    .all(|(key, value)| adds_nothing(value, live.get(key).unwrap_or(&Value::Null)))
        }
        _ => file == live,
    }
}

fn set_namespace(value: &mut Value, namespace: Option<&str>) {
    if let Some(Value::Object(metadata)) = value.get_mut("metadata") {
        match namespace {
            Some(namespace) => metadata.insert("namespace".into(), namespace.into()),
            None => metadata.remove("namespace"),
        };
    }
}

#[cfg(test)]
#[path = "manifests_tests.rs"]
mod tests;
