//! Drafts and reviewed changes of Argo CD and Flux definitions (ADR 0051).
//!
//! `draft` parses and exports, `live` reads and dry-runs, `route` finds the durable source, and
//! `argo` and `flux` find what a change reaches. Those parts only read. `review` turns one preview
//! into a Plan, which the shared engine runs.
mod argo;
mod draft;
mod flux;
mod live;
mod review;
mod route;
mod size;
mod templates;
#[cfg(test)]
mod tests;

pub use review::review_gitops_definition;
pub use templates::list_gitops_definition_templates;

use super::argo::connected::ConnectedArgo;
use super::argo::scope::scoped_connection;
use super::{BackendCancellationRegistry, ClusterAccess, FiniteRead, diagnostic_field};
use crate::commands::ArgoConnectionStore;
use crate::models::{
    AppError, AppErrorKind, DefinitionDifference, DefinitionEffect, DefinitionFact,
    DefinitionGeneration, DefinitionIntent, DefinitionIssue, DefinitionIssueSeverity,
    DefinitionPartial, DefinitionPreview, DefinitionRelation, DefinitionRequest,
    DefinitionRetirement, DefinitionRetirementMode, DefinitionRoute, DefinitionRouteKind,
    DefinitionState, DefinitionStateRequest, DefinitionTarget, DeliveryProvider, PlanObjectRef,
    PlanSelectedObject,
};
use crate::runtime::State;
use draft::Draft;
use kube::api::{ApiResource, DynamicObject, PropagationPolicy};
use kubecove_kube::commands::helpers::{sha256_hex, validate_namespace, validate_path_segment};
use live::Reader;
use serde_json::{Value, json};
use std::sync::{Arc, Weak};

/// The connected Argo CD server the user chose for this request. Weak, so that a disconnect also
/// ends its use by a review that still waits for a confirmation.
#[derive(Clone)]
struct Server(Weak<ConnectedArgo>);

impl Server {
    fn connection(&self) -> Result<Arc<ConnectedArgo>, AppError> {
        self.0.upgrade().ok_or_else(|| {
            AppError::new(
                "The Argo CD connection was closed. Connect again or preview without it.",
                AppErrorKind::ArgoConnection,
            )
        })
    }
}

/// One definition of the draft beside its live object.
struct Subject {
    draft: Draft,
    resource: ApiResource,
    live: Option<DynamicObject>,
}

/// What a provider finds. `mod` adds the definitions themselves and the digests.
#[derive(Default)]
struct Reach {
    issues: Vec<DefinitionIssue>,
    /// Children, consumers and delivered objects, without the definitions.
    targets: Vec<DefinitionTarget>,
    /// Destination, rollout group and reason of a definition itself. The effect and UID in here
    /// are not used.
    described: Vec<DefinitionTarget>,
    /// Targets may be missing, so no direct change is offered.
    incomplete: bool,
    generation: Option<DefinitionGeneration>,
    differences: Vec<DefinitionDifference>,
    inputs: Vec<DefinitionFact>,
    partial: Vec<DefinitionPartial>,
    steps: Vec<String>,
    /// Why no direct change is offered, beside errors and an incomplete target set.
    blocked: Option<String>,
    /// More values that must not change until the Plan starts, such as the spec of a target.
    pinned: Vec<Value>,
}

/// The one write that retires a definition. A Plan changes an object once, so a retirement that
/// first has to change a policy or finalizer is two reviews.
enum RetireWrite {
    Delete {
        propagation: PropagationPolicy,
        effect: String,
    },
    Patch {
        patch: Value,
        effect: String,
    },
}

struct Retired {
    reach: Reach,
    retirement: DefinitionRetirement,
    write: RetireWrite,
}

/// A preview with what a review needs to write it.
struct Prepared {
    preview: DefinitionPreview,
    subjects: Vec<Subject>,
    /// Set for a retirement of the only subject.
    retire: Option<RetireWrite>,
}

pub async fn get_gitops_definition(
    request: DefinitionStateRequest,
) -> Result<DefinitionState, AppError> {
    let target = request.target;
    let provider = validate(&request.cluster_context, &target)?;
    let client = ClusterAccess::resolve(request.kubeconfig_env_var.as_deref())?
        .read_client(&request.cluster_context)
        .await?;
    let reader = Reader { client };
    let (_, object) = selected(&reader, &target).await?;
    let route = route::of(&reader, &object).await?;
    let files = draft::export_live(&object)?;
    Ok(DefinitionState {
        provider,
        resource_version: object.metadata.resource_version.unwrap_or_default(),
        target,
        route,
        files,
        unsupported_reason: None,
    })
}

pub async fn preview_gitops_definition(
    request: DefinitionRequest,
    request_id: Option<String>,
    cancel_scope: Option<String>,
    connections: State<'_, ArgoConnectionStore>,
    cancellations: State<'_, BackendCancellationRegistry>,
) -> Result<DefinitionPreview, AppError> {
    FiniteRead::new("preview_gitops_definition")
        .label("context", &request.cluster_context)
        .cancellable(&cancellations, cancel_scope, request_id)
        .run(
            Box::pin(async move {
                let access = ClusterAccess::resolve(request.kubeconfig_env_var.as_deref())?;
                let server = server(&request, &connections, access.source_key())?;
                let client = access.preview_client(&request.cluster_context).await?;
                let prepared = prepare(&Reader { client }, server.as_ref(), &request).await?;
                Ok(prepared.preview)
            }),
            summary,
        )
        .await
}

fn summary(preview: &DefinitionPreview) -> Vec<crate::models::BackendDiagnosticField> {
    vec![
        diagnostic_field("targets", preview.targets.len()),
        diagnostic_field("partial", preview.partial.len()),
    ]
}

/// The connection that the request names. Rust never picks one by itself.
fn server(
    request: &DefinitionRequest,
    connections: &ArgoConnectionStore,
    source_key: &str,
) -> Result<Option<Server>, AppError> {
    request
        .argo_connection_id
        .as_deref()
        .map(|id| {
            scoped_connection(
                connections,
                id,
                &request.cluster_context,
                request.workspace_id.as_deref(),
                source_key,
            )
            .map(|connection| Server(Arc::downgrade(&connection)))
        })
        .transpose()
}

async fn prepare(
    reader: &Reader,
    server: Option<&Server>,
    request: &DefinitionRequest,
) -> Result<Prepared, AppError> {
    if request.cluster_context.trim().is_empty() {
        return Err(AppError::new(
            "A definition needs a cluster context.",
            AppErrorKind::Validation,
        ));
    }
    let mut prepared = match &request.intent {
        DefinitionIntent::Change { files } => change(reader, server, draft::parse(files)?).await?,
        DefinitionIntent::Retire { target, mode } => retire(reader, request, target, *mode).await?,
    };
    let preview = &mut prepared.preview;
    preview.cluster_context.clone_from(&request.cluster_context);
    // The normalized draft, so that formatting alone is not another input.
    let input = match &request.intent {
        DefinitionIntent::Change { .. } => json!([preview.files]),
        DefinitionIntent::Retire { target, mode } => json!([target, mode]),
    };
    preview.input_digest = sha256_hex(&bytes(&input)?);
    if preview.direct_blocked_reason.is_none() {
        preview.direct_blocked_reason = blocked(preview);
    }
    Ok(prepared)
}

/// The first reason that rules out a direct change.
fn blocked(preview: &DefinitionPreview) -> Option<String> {
    if let Some(route) = preview
        .route
        .as_ref()
        .filter(|route| route.kind != DefinitionRouteKind::Direct)
    {
        return Some(route.message.clone());
    }
    if preview
        .issues
        .iter()
        .any(|issue| issue.severity == DefinitionIssueSeverity::Error)
    {
        return Some("Fix the validation errors first. The draft can still be exported.".into());
    }
    if !preview.targets_complete {
        return Some(
            "The affected objects are not all known, so this change can only be exported.".into(),
        );
    }
    let nothing = preview.retirement.is_none()
        && !preview.targets.iter().any(|target| {
            target.relation == DefinitionRelation::Definition
                && target.effect != DefinitionEffect::Unchanged
        });
    nothing.then(|| "The draft changes nothing.".into())
}

async fn change(
    reader: &Reader,
    server: Option<&Server>,
    drafts: draft::Drafts,
) -> Result<Prepared, AppError> {
    let provider = drafts.provider;
    let files = draft::export(&drafts.items)?;
    let mut issues = draft::issues(&drafts.items);
    let mut subjects = Vec::with_capacity(drafts.items.len());
    let mut targets = Vec::new();
    let mut route: Option<DefinitionRoute> = None;
    let mut differences = Vec::new();
    let mut partial = Vec::new();
    let mut pinned = Vec::new();
    let written = issues.is_empty();
    for draft in drafts.items {
        let resource = reader
            .resource(&draft.reference.api_version, &draft.reference.kind)
            .await?;
        // A placeholder is no name to ask the cluster for.
        let live = if draft.is_named() {
            reader.find(&resource, &draft.reference).await?
        } else {
            None
        };
        if let Some(live) = &live {
            pinned.push(pin(live));
            let found = route::of(reader, live).await?;
            // The first definition that has to change elsewhere decides for the whole draft.
            if route
                .as_ref()
                .is_none_or(|known| known.kind == DefinitionRouteKind::Direct)
            {
                route = Some(found);
            }
            if live.metadata.deletion_timestamp.is_some() {
                issues.push(error_at(
                    &draft.reference,
                    "metadata.deletionTimestamp",
                    "This definition is being deleted.".into(),
                ));
            }
            // Finalizers decide what a deletion removes, so only a retirement changes them.
            if live.metadata.finalizers.as_deref().unwrap_or_default()
                != draft
                    .object
                    .metadata
                    .finalizers
                    .as_deref()
                    .unwrap_or_default()
            {
                issues.push(error_at(
                    &draft.reference,
                    "metadata.finalizers",
                    "A change does not touch finalizers. Use Retire to change what a deletion removes."
                        .into(),
                ));
            }
        }
        let effect = match &live {
            None => DefinitionEffect::Added,
            Some(live) if live::merge_patch(live, &draft)? == json!({}) => {
                DefinitionEffect::Unchanged
            }
            Some(_) => DefinitionEffect::Changed,
        };
        targets.push(DefinitionTarget {
            uid: live.as_ref().and_then(|live| live.metadata.uid.clone()),
            ..target(
                effect,
                DefinitionRelation::Definition,
                draft.reference.clone(),
            )
        });
        if written {
            let checked = live::check(reader, &resource, live.as_ref(), &draft).await?;
            differences.extend(checked.difference);
            issues.extend(checked.issue);
            partial.extend(checked.partial);
        }
        subjects.push(Subject {
            draft,
            resource,
            live,
        });
    }
    // Placeholders would only lead to misleading matches.
    let reach = if written {
        match provider {
            DeliveryProvider::Argo => argo::change(reader, server, &subjects).await?,
            DeliveryProvider::Flux => flux::change(reader, &subjects).await?,
        }
    } else {
        Reach {
            incomplete: true,
            ..Reach::default()
        }
    };
    let mut preview = assemble(provider, reach, targets, pinned)?;
    preview.issues.splice(0..0, issues);
    preview.differences.splice(0..0, differences);
    preview.partial.splice(0..0, partial);
    preview.files = files;
    preview.route = route;
    Ok(Prepared {
        preview,
        subjects,
        retire: None,
    })
}

async fn retire(
    reader: &Reader,
    request: &DefinitionRequest,
    selection: &PlanSelectedObject,
    mode: DefinitionRetirementMode,
) -> Result<Prepared, AppError> {
    let provider = validate(&request.cluster_context, selection)?;
    let (resource, live) = selected(reader, selection).await?;
    let subject = Subject {
        draft: draft::from_live(&live),
        resource,
        live: Some(live.clone()),
    };
    let mut retired = match provider {
        DeliveryProvider::Argo => argo::retire(reader, &live, mode).await?,
        DeliveryProvider::Flux => flux::retire(reader, &live, mode).await?,
    };
    let route = route::of(reader, &live).await?;
    if route.kind != DefinitionRouteKind::Direct {
        retired
            .retirement
            .regeneration
            .get_or_insert_with(|| match &route.parent {
                Some(parent) => format!(
                    "{} can create it again after it is deleted. Remove it there first.",
                    title(parent)
                ),
                None => route.message.clone(),
            });
    }
    if live.metadata.deletion_timestamp.is_some() {
        retired.reach.blocked = Some(format!(
            "{} is already being deleted.",
            title(&subject.draft.reference)
        ));
    }
    let selected_outcome = retired
        .retirement
        .outcomes
        .iter()
        .find(|outcome| outcome.mode == mode);
    if let Some(reason) = selected_outcome.and_then(|outcome| outcome.blocked_reason.clone()) {
        retired.reach.blocked.get_or_insert(reason);
    }
    let own = DefinitionTarget {
        uid: live.metadata.uid.clone(),
        ..target(
            match retired.write {
                RetireWrite::Delete { .. } => DefinitionEffect::Removed,
                RetireWrite::Patch { .. } => DefinitionEffect::Changed,
            },
            DefinitionRelation::Definition,
            subject.draft.reference.clone(),
        )
    };
    let mut preview = assemble(provider, retired.reach, vec![own], vec![pin(&live)])?;
    preview.retirement = Some(retired.retirement);
    preview.route = Some(route);
    Ok(Prepared {
        preview,
        subjects: vec![subject],
        retire: Some(retired.write),
    })
}

fn assemble(
    provider: DeliveryProvider,
    reach: Reach,
    mut targets: Vec<DefinitionTarget>,
    pinned: Vec<Value>,
) -> Result<DefinitionPreview, AppError> {
    for described in reach.described {
        if let Some(own) = targets
            .iter_mut()
            .find(|own| own.object == described.object)
        {
            own.destination = described.destination;
            own.new_destination = described.new_destination;
            own.rollout_group = described.rollout_group;
            own.reason = described.reason;
        }
    }
    targets.extend(reach.targets);
    let target_digest = sha256_hex(&bytes(&json!([
        pinned,
        reach.pinned,
        targets,
        reach.incomplete,
        reach.generation,
        reach.inputs,
    ]))?);
    Ok(DefinitionPreview {
        provider,
        cluster_context: String::new(),
        input_digest: String::new(),
        target_digest,
        issues: reach.issues,
        targets,
        targets_complete: !reach.incomplete,
        generation: reach.generation,
        differences: reach.differences,
        inputs: reach.inputs,
        partial: reach.partial,
        retirement: None,
        steps: reach.steps,
        files: Vec::new(),
        direct_blocked_reason: reach.blocked,
        route: None,
    })
}

/// What of a live object must stay the same until the Plan starts. Controllers write the status all
/// the time, and Argo CD has no status subresource, so the resourceVersion would never hold.
fn pin(object: &DynamicObject) -> Value {
    json!([
        object.metadata.uid,
        object.metadata.finalizers,
        object.metadata.deletion_timestamp.is_some(),
        object.metadata.labels,
        object.metadata.owner_references,
        object.data.get("spec"),
    ])
}

fn bytes(value: &Value) -> Result<Vec<u8>, AppError> {
    serde_json::to_vec(value)
        .map_err(|error| AppError::new(error.to_string(), AppErrorKind::Serialization))
}

fn validate(cluster: &str, target: &PlanSelectedObject) -> Result<DeliveryProvider, AppError> {
    let object = &target.object;
    if cluster.trim().is_empty() || target.uid.trim().is_empty() || object.namespace.is_none() {
        return Err(AppError::new(
            "A definition needs an exact context, namespace, name and UID.",
            AppErrorKind::Validation,
        ));
    }
    validate_path_segment(&object.name, "resource name")?;
    validate_namespace(object.namespace.as_deref())?;
    draft::provider_of(&object.api_version, &object.kind).ok_or_else(|| {
        AppError::new(
            format!("KubeCove has no definition changes for {}.", object.kind),
            AppErrorKind::UnsupportedOperation,
        )
    })
}

/// The live object the user is looking at. Another one with its name is refused.
async fn selected(
    reader: &Reader,
    target: &PlanSelectedObject,
) -> Result<(ApiResource, DynamicObject), AppError> {
    let resource = reader
        .resource(&target.object.api_version, &target.object.kind)
        .await?;
    let object = reader.find(&resource, &target.object).await?;
    match object {
        Some(object) if object.metadata.uid.as_ref() == Some(&target.uid) => Ok((resource, object)),
        found => Err(AppError::new(
            format!(
                "{} {}.",
                title(&target.object),
                if found.is_some() {
                    "was replaced by another object with its name"
                } else {
                    "no longer exists"
                }
            ),
            AppErrorKind::NotFound,
        )),
    }
}

fn title(object: &PlanObjectRef) -> String {
    match object.namespace.as_deref() {
        Some(namespace) => format!("{} {namespace}/{}", object.kind, object.name),
        None => format!("{} {}", object.kind, object.name),
    }
}

/// From the object's own type and metadata.
fn plan_ref(object: &DynamicObject) -> PlanObjectRef {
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

fn target(
    effect: DefinitionEffect,
    relation: DefinitionRelation,
    object: PlanObjectRef,
) -> DefinitionTarget {
    DefinitionTarget {
        effect,
        relation,
        object,
        uid: None,
        destination: None,
        new_destination: None,
        rollout_group: None,
        reason: None,
    }
}

fn issue(
    severity: DefinitionIssueSeverity,
    object: &PlanObjectRef,
    field: &str,
    message: String,
) -> DefinitionIssue {
    DefinitionIssue {
        severity,
        message,
        object: Some(object.clone()),
        field: (!field.is_empty()).then(|| field.to_owned()),
    }
}

fn error_at(object: &PlanObjectRef, field: &str, message: String) -> DefinitionIssue {
    issue(DefinitionIssueSeverity::Error, object, field, message)
}

fn warning(object: &PlanObjectRef, field: &str, message: String) -> DefinitionIssue {
    issue(DefinitionIssueSeverity::Warning, object, field, message)
}

fn fact(label: &str, value: impl Into<String>) -> DefinitionFact {
    DefinitionFact {
        label: label.into(),
        value: value.into(),
    }
}
