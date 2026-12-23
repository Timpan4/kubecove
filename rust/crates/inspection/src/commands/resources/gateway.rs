//! Typed inspection of Gateway API objects.
//!
//! Three kinds of evidence stay apart: what the spec configures, what a
//! controller reported in status, and what live lookups found. None of them
//! proves that traffic flows, so no verdict here claims reachability.

mod backends;
mod gateway_detail;
mod lookup;
mod route;
mod spec;
mod status;
#[cfg(test)]
mod tests;

use self::lookup::{Lookup, resource_kinds};
use super::dynamic::api_resource_from_discovered;
use crate::commands::helpers::{validate_namespace, validate_path_segment};
use crate::commands::{BackendCancellationRegistry, ClusterAccess, FiniteRead, diagnostic_field};
use crate::models::{AppError, AppErrorKind, GatewayInspection};
use crate::runtime::State;
use chrono::{SecondsFormat, Utc};
use kube::api::{Api, DynamicObject};
use kubecove_kube::commands::discover_resources;
use serde::de::DeserializeOwned;
use serde_json::Value;

const GATEWAY_GROUP: &str = "gateway.networking.k8s.io";
const INSPECTED_KINDS: [&str; 3] = ["Gateway", "HTTPRoute", "GRPCRoute"];

fn decoded<T: DeserializeOwned + Default>(data: &Value, field: &str) -> Result<T, AppError> {
    let Some(value) = data.get(field).filter(|value| !value.is_null()) else {
        return Ok(T::default());
    };
    serde_json::from_value(value.clone()).map_err(|error| {
        AppError::new(
            format!("could not read the {field} of this Gateway API object: {error}"),
            AppErrorKind::Serialization,
        )
        .with_source(error)
    })
}

async fn gateway_inspection_from(
    access: &ClusterAccess,
    cluster: String,
    kind: String,
    name: String,
    namespace: String,
) -> Result<GatewayInspection, AppError> {
    if !INSPECTED_KINDS.contains(&kind.as_str()) {
        return Err(AppError::new(
            "unsupported Gateway API kind",
            AppErrorKind::UnsupportedOperation,
        ));
    }
    validate_path_segment(&name, "resource name")?;
    validate_namespace(Some(&namespace))?;

    let client = access.read_client(&cluster).await?;
    let discovered = discover_resources(&client, &[GATEWAY_GROUP]).await?;
    let kinds = resource_kinds(&discovered.resources);
    let served = kinds.iter().find(|served| served.kind == kind).cloned();
    let undiscovered = (!discovered.unavailable_versions.is_empty()).then(|| {
        format!(
            "discovery is unavailable for {}",
            discovered.unavailable_versions.join(", ")
        )
    });
    if served.is_none()
        && let Some(message) = undiscovered
    {
        return Err(AppError::new(message, AppErrorKind::Cluster));
    }

    let mut inspection = GatewayInspection {
        cluster,
        kind,
        namespace,
        name,
        installed: served.is_some(),
        api_version: served.as_ref().map(|served| served.api_version.clone()),
        uid: None,
        generation: None,
        read_at: String::new(),
        route: None,
        gateway: None,
    };
    if let Some(served) = served {
        let api: Api<DynamicObject> = Api::namespaced_with(
            client.clone(),
            &inspection.namespace,
            &api_resource_from_discovered(&served)?,
        );
        let object = api.get(&inspection.name).await.map_err(AppError::from)?;
        inspection.uid = object.metadata.uid.clone();
        inspection.generation = object.metadata.generation;
        let lookup = Lookup::new(client, kinds, undiscovered);
        if inspection.kind == "Gateway" {
            inspection.gateway =
                Some(gateway_detail::inspect(&lookup, &object, &inspection.namespace).await?);
        } else {
            inspection.route = Some(route::inspect(&lookup, &object, &inspection).await?);
        }
    }
    inspection.read_at = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    Ok(inspection)
}

pub async fn get_gateway_inspection(
    cluster_context: String,
    kind: String,
    name: String,
    namespace: String,
    kubeconfig_env_var: Option<String>,
    request_id: Option<String>,
    cancel_scope: Option<String>,
    cancellations: State<'_, BackendCancellationRegistry>,
) -> Result<GatewayInspection, AppError> {
    FiniteRead::new("get_gateway_inspection")
        .label("context", &cluster_context)
        .label("kind", &kind)
        .label("namespace", &namespace)
        .label("name", &name)
        .cancellable(&cancellations, cancel_scope, request_id)
        .run(
            Box::pin(async move {
                let access = ClusterAccess::resolve(kubeconfig_env_var.as_deref())?;
                gateway_inspection_from(&access, cluster_context, kind, name, namespace).await
            }),
            |inspection| {
                vec![
                    diagnostic_field("kind", &inspection.kind),
                    diagnostic_field("installed", inspection.installed),
                ]
            },
        )
        .await
}
