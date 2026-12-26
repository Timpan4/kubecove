//! The Flux or Argo CD object that manages a release, from the metadata these tools leave on its
//! objects. The generic `app.kubernetes.io/instance` label is no evidence: most charts set it.
use super::objects::{label, title};
use crate::commands::gitops_crd::{find_api_resource, get_crd_object};
use crate::commands::helpers::extract_git_ops_owner;
use crate::models::{AppErrorKind, HelmOwnerController, HelmReleaseOwner, PlanObjectRef};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use kube::Client;
use serde_json::Value;
use std::collections::BTreeSet;

const FLUX_GROUP: &str = "helm.toolkit.fluxcd.io";
/// Each `HelmRelease` costs a read. A release has one, so more of them already say enough.
const MAX_FLUX_READS: usize = 3;

#[derive(Default)]
pub(super) struct Owners {
    pub(super) found: Vec<HelmReleaseOwner>,
    pub(super) gap: Option<String>,
}

/// `objects` are the stored and the live objects. `gap` says which of them could not be read.
pub(super) async fn find(
    client: &Client,
    objects: impl IntoIterator<Item = &Value>,
    gap: Option<String>,
) -> Owners {
    let mut releases = BTreeSet::new();
    let mut applications = BTreeSet::new();
    for object in objects {
        if let Some(name) = known(label(object, &format!("{FLUX_GROUP}/name"))) {
            let namespace = known(label(object, &format!("{FLUX_GROUP}/namespace")));
            releases.insert((namespace.map(str::to_owned), name.to_owned()));
        }
        applications.extend(application(object));
    }
    let mut owners = Owners {
        found: Vec::new(),
        gap,
    };
    for (index, (namespace, name)) in releases.into_iter().enumerate() {
        if index < MAX_FLUX_READS {
            flux_owner(client, namespace, name, &mut owners).await;
        }
    }
    owners.found.extend(applications.into_iter().map(|name| {
        let object = PlanObjectRef {
            api_version: "argoproj.io/v1alpha1".into(),
            kind: "Application".into(),
            // The tracking metadata does not say where the Application is.
            namespace: None,
            name,
        };
        HelmReleaseOwner {
            controller: HelmOwnerController::ArgoCd,
            message: "Argo CD manages objects of this release and can overwrite a direct change at its next sync.".into(),
            durable_source: format!("{}: the source in its spec", title(&object)),
            object,
        }
    }));
    owners
}

fn known(value: Option<&str>) -> Option<&str> {
    value.filter(|value| !value.trim().is_empty())
}

fn application(object: &Value) -> Option<String> {
    let strings = |field: &str| {
        let map = object.get("metadata")?.get(field)?.as_object()?;
        Some(
            map.iter()
                .filter_map(|(key, value)| Some((key.clone(), value.as_str()?.to_owned())))
                .collect(),
        )
    };
    let owner = extract_git_ops_owner(&ObjectMeta {
        annotations: strings("annotations"),
        labels: strings("labels"),
        ..ObjectMeta::default()
    })?;
    (owner.provider == "argo").then_some(owner.name)
}

async fn flux_owner(client: &Client, namespace: Option<String>, name: String, owners: &mut Owners) {
    let mut object = PlanObjectRef {
        api_version: format!("{FLUX_GROUP}/v2"),
        kind: "HelmRelease".into(),
        namespace,
        name,
    };
    let described = title(&object);
    let live = match find_api_resource(client, FLUX_GROUP, "HelmRelease").await {
        Ok(Some(resource)) => {
            object.api_version.clone_from(&resource.api_version);
            get_crd_object(
                client.clone(),
                &resource,
                &object.name,
                object.namespace.as_deref(),
            )
            .await
            .map(Some)
        }
        Ok(None) => Ok(None),
        Err(error) => Err(error),
    };
    let spec = match live {
        Ok(Some(live)) => live.data.get("spec").cloned().unwrap_or_default(),
        Err(error) if error.kind != AppErrorKind::NotFound => {
            owners.gap.get_or_insert_with(|| {
                format!("Could not read {described}, so its chart and values are not shown.")
            });
            Value::Null
        }
        Ok(None) | Err(_) => {
            // A leftover label. Nothing reconciles the release through it.
            owners.gap.get_or_insert_with(|| {
                format!(
                    "Labels name {described} as the manager of this release, but it does not exist."
                )
            });
            return;
        }
    };
    owners.found.push(HelmReleaseOwner {
        controller: HelmOwnerController::Flux,
        message:
            "Flux manages this release and can overwrite a direct change at its next reconcile."
                .into(),
        durable_source: durable_source(&described, &spec),
        object,
    });
}

/// Names references only. The values themselves can hold credentials.
fn durable_source(label: &str, spec: &Value) -> String {
    let text = |pointer: &str| known(spec.pointer(pointer).and_then(Value::as_str));
    let chart = text("/chart/spec/chart")
        .map(|chart| format!("chart {chart}"))
        .or_else(|| {
            let kind = text("/chartRef/kind")?;
            Some(format!("chart from {kind} {}", text("/chartRef/name")?))
        });
    let inline = spec
        .get("values")
        .is_some_and(|values| !values.is_null())
        .then(|| "spec.values".to_owned());
    let from = spec
        .get("valuesFrom")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|source| {
            let field = |name: &str| known(source.get(name).and_then(Value::as_str));
            Some(format!("{} {}", field("kind")?, field("name")?))
        });
    let values: Vec<_> = inline.into_iter().chain(from).collect();
    let values = (!values.is_empty()).then(|| format!("values in {}", values.join(", ")));
    let parts: Vec<_> = chart.into_iter().chain(values).collect();
    if parts.is_empty() {
        label.to_owned()
    } else {
        format!("{label}: {}", parts.join(", "))
    }
}
