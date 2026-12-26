//! Where a definition is really changed: here, at the parent that generates it, or in the source
//! that a controller applies it from.
use super::super::delivery::argo::report::application_set_owner;
use super::super::delivery::argo::source::Source;
use super::draft::group_of;
use super::live::Reader;
use super::{plan_ref, title};
use crate::models::{AppError, AppErrorKind, DefinitionRoute, DefinitionRouteKind, PlanObjectRef};
use kube::api::DynamicObject;
use kubecove_kube::commands::helpers::{flux_operator_owner, git_ops_claims};
use serde_json::Value;

const INSTANCE: &str = "app.kubernetes.io/instance";
const HELM_NAME: &str = "meta.helm.sh/release-name";
const HELM_NAMESPACE: &str = "meta.helm.sh/release-namespace";

pub(super) async fn of(
    reader: &Reader,
    object: &DynamicObject,
) -> Result<DefinitionRoute, AppError> {
    let own = plan_ref(object);
    if let Some(route) = generated(object, &own) {
        return Ok(route);
    }
    let applied_by = match applied_by(reader, object, &own).await {
        Ok(found) => found,
        Err(error)
            if matches!(
                error.kind,
                AppErrorKind::Cancelled | AppErrorKind::CredentialUnavailable
            ) =>
        {
            return Err(error);
        }
        Err(_) => {
            let message = format!(
                "This {} has the label {INSTANCE}, which Argo CD can track by. The Applications cannot be read, so its owner is not known.",
                own.kind
            );
            return Ok(route(DefinitionRouteKind::Unknown, message, None));
        }
    };
    if let Some(parent) = applied_by {
        let message = format!(
            "{} applies this {} from its source and can overwrite a direct edit. Change it in the source.",
            title(&parent),
            own.kind
        );
        return Ok(DefinitionRoute {
            source: source(reader, &parent).await?,
            ..route(DefinitionRouteKind::SourceManaged, message, Some(parent))
        });
    }
    let metadata = &object.metadata;
    let annotation = |key: &str| metadata.annotations.as_ref().and_then(|all| all.get(key));
    if let Some(name) = annotation(HELM_NAME) {
        let release = annotation(HELM_NAMESPACE)
            .map_or_else(|| name.clone(), |namespace| format!("{namespace}/{name}"));
        let message = format!(
            "Helm release {release} installs this {}, and an upgrade can overwrite a direct edit. Change it in the release.",
            own.kind
        );
        return Ok(route(DefinitionRouteKind::SourceManaged, message, None));
    }
    if let Some(owner) = metadata.owner_references.iter().flatten().next() {
        let message = format!(
            "{} {} owns this {} but is not named as its controller, so KubeCove cannot tell where to change it.",
            owner.kind, owner.name, own.kind
        );
        return Ok(route(DefinitionRouteKind::Unknown, message, None));
    }
    let message = format!("No controller or Git source claims this {}.", own.kind);
    Ok(route(DefinitionRouteKind::Direct, message, None))
}

fn route(
    kind: DefinitionRouteKind,
    message: String,
    parent: Option<PlanObjectRef>,
) -> DefinitionRoute {
    DefinitionRoute {
        kind,
        message,
        parent,
        source: None,
    }
}

/// The route to the object that generates this one.
fn generated(object: &DynamicObject, own: &PlanObjectRef) -> Option<DefinitionRoute> {
    let metadata = &object.metadata;
    let controller = metadata
        .owner_references
        .iter()
        .flatten()
        .find(|owner| owner.controller == Some(true));
    let (parent, effect) = if let Some(owner) = controller {
        let parent = PlanObjectRef {
            api_version: owner.api_version.clone(),
            kind: owner.kind.clone(),
            namespace: own.namespace.clone(),
            name: owner.name.clone(),
        };
        let effect = if application_set_owner(metadata).is_some() {
            " and resets a direct edit. Change the ApplicationSet."
        } else {
            ". Change it there."
        };
        (parent, effect.to_owned())
    } else {
        let (api_version, kind, namespace, name) = flux_operator_owner(metadata)?;
        let parent = PlanObjectRef {
            api_version: api_version.into(),
            kind: kind.into(),
            namespace,
            name,
        };
        let effect = format!(" and can reset a direct edit. Change the {kind}.");
        (parent, effect)
    };
    let message = format!("{} generates this {}{effect}", title(&parent), own.kind);
    Some(route(DefinitionRouteKind::Generated, message, Some(parent)))
}

/// The Argo CD or Flux object that applies this one from a source.
async fn applied_by(
    reader: &Reader,
    object: &DynamicObject,
    own: &PlanObjectRef,
) -> Result<Option<PlanObjectRef>, AppError> {
    let claims = git_ops_claims(&object.metadata, group_of(&own.api_version), &own.kind).claims;
    let Some(claim) = claims.into_iter().next() else {
        return labelled_application(reader, object, own).await;
    };
    let api_version = match claim.kind {
        "Kustomization" => "kustomize.toolkit.fluxcd.io/v1",
        "HelmRelease" => "helm.toolkit.fluxcd.io/v2",
        _ => "argoproj.io/v1alpha1",
    };
    Ok(Some(PlanObjectRef {
        api_version: api_version.into(),
        kind: claim.kind.into(),
        // An Argo CD label names no namespace. Its Applications usually share one.
        namespace: claim.namespace.or_else(|| own.namespace.clone()),
        name: claim.name,
    }))
}

/// The Application that tracks this object by the instance label alone. Most charts set that label
/// too, so only an Application that reports the object as its own counts.
async fn labelled_application(
    reader: &Reader,
    object: &DynamicObject,
    own: &PlanObjectRef,
) -> Result<Option<PlanObjectRef>, AppError> {
    let labels = object.metadata.labels.as_ref();
    if labels.is_none_or(|labels| !labels.contains_key(INSTANCE)) {
        return Ok(None);
    }
    let applications = reader.list("argoproj.io", "Application", None).await?;
    let delivers = |application: &&DynamicObject| {
        let resources = application.data.pointer("/status/resources");
        resources
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .any(|entry| {
                let text = |key: &str| entry.get(key).and_then(Value::as_str);
                text("kind") == Some(own.kind.as_str())
                    && text("name") == Some(own.name.as_str())
                    && text("group").unwrap_or_default() == group_of(&own.api_version)
                    && text("namespace") == own.namespace.as_deref()
            })
    };
    Ok(applications.iter().find(delivers).map(plan_ref))
}

/// Repository and path of the parent. A parent that cannot be read leaves it out.
async fn source(reader: &Reader, parent: &PlanObjectRef) -> Result<Option<String>, AppError> {
    let read = async {
        let resource = reader.resource(&parent.api_version, &parent.kind).await?;
        reader.find(&resource, parent).await
    };
    let object = match read.await {
        Ok(Some(object)) => object,
        Ok(None) => return Ok(None),
        Err(error)
            if matches!(
                error.kind,
                AppErrorKind::Cancelled | AppErrorKind::CredentialUnavailable
            ) =>
        {
            return Err(error);
        }
        Err(_) => return Ok(None),
    };
    let spec = object.data.get("spec").unwrap_or(&Value::Null);
    let text = |pointer: &str| spec.pointer(pointer).and_then(Value::as_str);
    Ok(match parent.kind.as_str() {
        "Application" => Source::all(spec).first().map(|source| {
            let repository = super::super::delivery::argo::source::repository(source.repo());
            match source.path() {
                "" => repository,
                path => format!("{repository}, path {path}"),
            }
        }),
        "Kustomization" => text("/sourceRef/name").map(|name| {
            format!(
                "{} {name}, path {}",
                text("/sourceRef/kind").unwrap_or("source"),
                text("/path").unwrap_or("./")
            )
        }),
        _ => None,
    })
}
