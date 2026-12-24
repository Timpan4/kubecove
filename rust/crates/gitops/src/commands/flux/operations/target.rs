//! The kinds and versions ADR 0039 allows, and the exact live object an operation is for.
use crate::commands::gitops_crd::{find_api_resource, get_crd_object};
use crate::models::{AppError, AppErrorKind, DeliveryObjectRef, FluxOperationTarget};
use kube::Client;
use kube::api::{ApiResource, DynamicObject};
use kubecove_kube::commands::flux_catalog::FLUX_KINDS;
use kubecove_kube::commands::helpers::validate_path_segment;
use serde_json::Value;

/// A new version belongs here only after its Flux documentation was checked. The inspection
/// catalogue can move ahead of it.
const SUPPORTED: &[(&str, &str, &[&str])] = &[
    ("kustomize.toolkit.fluxcd.io", "v1", &["Kustomization"]),
    ("helm.toolkit.fluxcd.io", "v2", &["HelmRelease"]),
    (
        "source.toolkit.fluxcd.io",
        "v1",
        &[
            "GitRepository",
            "OCIRepository",
            "HelmRepository",
            "HelmChart",
            "Bucket",
        ],
    ),
];

/// Why a Flux kind or version has no operations.
pub(super) struct Unsupported(pub(super) String);

impl From<Unsupported> for AppError {
    fn from(unsupported: Unsupported) -> Self {
        Self::new(unsupported.0, AppErrorKind::UnsupportedOperation)
    }
}

/// Checks the request itself. No cluster is contacted for a kind without operations.
pub(super) fn validate(target: &FluxOperationTarget) -> Result<Result<(), Unsupported>, AppError> {
    if target.cluster_context.trim().is_empty() || target.uid.trim().is_empty() {
        return Err(AppError::new(
            "A Flux operation requires an exact context and object UID.",
            AppErrorKind::Validation,
        ));
    }
    validate_path_segment(&target.namespace, "namespace")?;
    validate_path_segment(&target.name, "resource name")?;

    let (group, version) = split(&target.api_version);
    let Some((.., category)) = FLUX_KINDS
        .iter()
        .find(|(known, _, kind, ..)| *known == group && *kind == target.kind)
    else {
        return Err(AppError::new(
            format!(
                "{} {} is not a Flux kind that KubeCove knows.",
                target.api_version, target.kind
            ),
            AppErrorKind::UnsupportedOperation,
        ));
    };
    Ok(match supported_version(group, &target.kind) {
        Some(supported) if supported == version => Ok(()),
        Some(supported) => Err(Unsupported(format!(
            "KubeCove supports {} operations only at {group}/{supported}, and this object is {}.",
            target.kind, target.api_version
        ))),
        None if *category == "Image Automation" => Err(Unsupported(
            "KubeCove has no operations for Flux image objects, because image automation can commit to Git."
                .into(),
        )),
        None => Err(Unsupported(
            "KubeCove has no operations for Flux notification objects.".into(),
        )),
    })
}

/// The API resource the cluster serves, when it is the supported version.
pub(super) async fn discover(
    client: &Client,
    target: &FluxOperationTarget,
) -> Result<Result<ApiResource, Unsupported>, AppError> {
    let (group, version) = split(&target.api_version);
    Ok(
        match find_api_resource(client, group, &target.kind).await? {
            Some(resource) if resource.version == version => Ok(resource),
            Some(resource) => Err(Unsupported(format!(
                "KubeCove supports {} operations only at {}, and this cluster serves {}.",
                target.kind, target.api_version, resource.api_version
            ))),
            None => Err(Unsupported(format!(
                "This cluster does not serve {}.",
                target.kind
            ))),
        },
    )
}

/// Reads the object and refuses another one with the same name.
pub(super) async fn read(
    client: &Client,
    resource: &ApiResource,
    target: &FluxOperationTarget,
) -> Result<Live, AppError> {
    let object = get_crd_object(
        client.clone(),
        resource,
        &target.name,
        Some(&target.namespace),
    )
    .await?;
    if object.metadata.uid.as_deref() != Some(target.uid.as_str()) {
        return Err(AppError::new(
            format!(
                "{} was replaced by another object with the same name. Open it again.",
                title(target)
            ),
            AppErrorKind::Validation,
        ));
    }
    let resource_version = object
        .metadata
        .resource_version
        .clone()
        .filter(|version| !version.is_empty())
        .ok_or_else(|| {
            AppError::new(
                format!("{} has no resourceVersion.", title(target)),
                AppErrorKind::InvalidResource,
            )
        })?;
    Ok(Live {
        title: title(target),
        kind: target.kind.clone(),
        resource_version,
        object,
    })
}

pub(super) struct Live {
    pub(super) title: String,
    pub(super) kind: String,
    pub(super) resource_version: String,
    pub(super) object: DynamicObject,
}

impl Live {
    pub(super) fn suspended(&self) -> bool {
        self.at("/spec/suspend") == Some(&Value::Bool(true))
    }

    pub(super) fn at(&self, pointer: &str) -> Option<&Value> {
        crate::commands::json::at(&self.object.data, pointer)
    }

    pub(super) fn text(&self, pointer: &str) -> Option<&str> {
        self.at(pointer)?.as_str()
    }

    pub(super) fn annotation(&self, key: &str) -> Option<&str> {
        self.object
            .metadata
            .annotations
            .as_ref()?
            .get(key)
            .map(String::as_str)
    }

    /// False for a source, which only fetches.
    pub(super) fn applies(&self) -> bool {
        matches!(self.kind.as_str(), "Kustomization" | "HelmRelease")
    }
}

/// `Kind namespace/name`.
pub(super) fn title(target: &FluxOperationTarget) -> String {
    format!("{} {}/{}", target.kind, target.namespace, target.name)
}

pub(super) fn reference(target: &FluxOperationTarget) -> DeliveryObjectRef {
    DeliveryObjectRef {
        cluster: target.cluster_context.clone(),
        api_version: Some(target.api_version.clone()),
        kind: target.kind.clone(),
        namespace: Some(target.namespace.clone()),
        name: target.name.clone(),
        uid: Some(target.uid.clone()),
    }
}

fn supported_version(group: &str, kind: &str) -> Option<&'static str> {
    SUPPORTED
        .iter()
        .find(|(known, _, kinds)| *known == group && kinds.contains(&kind))
        .map(|(_, version, _)| *version)
}

fn split(api_version: &str) -> (&str, &str) {
    api_version.split_once('/').unwrap_or(("", api_version))
}
