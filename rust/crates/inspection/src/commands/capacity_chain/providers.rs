//! Optional KEDA and Karpenter objects, read only when discovery serves their kinds.
//!
//! Trigger metadata, node classes and user data are never copied, because they can hold secrets.
use super::nodes::Pools;
use crate::commands::resources::workload_diagnosis::{Reads, condition};
use crate::models::{
    AppError, CapacityFact, CapacityProvider, CapacityProviderKind, CapacityProviderObject,
    CapacityProviderState, DeliveryGapReason, DeliveryObjectRef, ReportedCondition,
};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::Time;
use kube::api::{Api, ApiResource, DynamicObject, ListParams};
use kubecove_kube::commands::discover_resources;
use serde::Deserialize;
use serde_json::Value;

const MAX_OBJECTS: usize = 500;
const SHOWN_OBJECTS: usize = 20;
const KEDA: &str = "keda.sh";
const KARPENTER: &str = "karpenter.sh";

pub(super) async fn read(
    reads: &mut Reads,
    workload: &DeliveryObjectRef,
    pools: &Pools,
) -> Result<Vec<CapacityProvider>, AppError> {
    let discovered = match discover_resources(&reads.client, &[KEDA, KARPENTER]).await {
        Ok(discovered) => discovered,
        Err(error) => {
            reads.failed(error, "KEDA and Karpenter discovery", None)?;
            return Ok(vec![
                provider(CapacityProviderKind::Keda, None),
                provider(CapacityProviderKind::Karpenter, None),
            ]);
        }
    };
    for version in &discovered.unavailable_versions {
        reads.gap(
            DeliveryGapReason::Unavailable,
            format!("{version}: its API server does not answer."),
            None,
        );
    }
    let down = |group: &str| {
        let mut versions = discovered.unavailable_versions.iter();
        versions.any(|version| version.split('/').next() == Some(group))
    };
    let find = |group: &str, kind: &str| {
        let mut resources = discovered.resources.iter().map(|(resource, _)| resource);
        resources
            .find(|resource| resource.group == group && resource.kind == kind)
            .cloned()
    };
    let absent = |kind, group: &str| CapacityProvider {
        provider: kind,
        state: if down(group) {
            CapacityProviderState::Unreadable
        } else {
            CapacityProviderState::NotInstalled
        },
        objects: Vec::new(),
    };

    let keda = match find(KEDA, "ScaledObject") {
        Some(resource) => {
            let objects = scaled_objects(reads, &resource, workload).await?;
            provider(CapacityProviderKind::Keda, objects)
        }
        None => absent(CapacityProviderKind::Keda, KEDA),
    };
    let node_pools = find(KARPENTER, "NodePool");
    let node_claims = find(KARPENTER, "NodeClaim");
    let karpenter = if node_pools.is_none() && node_claims.is_none() {
        absent(CapacityProviderKind::Karpenter, KARPENTER)
    } else {
        let mut objects = None;
        if let Some(resource) = node_pools
            && let Some(found) = self::node_pools(reads, &resource, pools).await?
        {
            objects = Some(found);
        }
        if let Some(resource) = node_claims
            && let Some(found) = self::node_claims(reads, &resource).await?
        {
            objects.get_or_insert_default().extend(found);
        }
        provider(CapacityProviderKind::Karpenter, objects)
    };
    Ok(vec![keda, karpenter])
}

/// `None` when nothing of the provider could be read.
fn provider(
    kind: CapacityProviderKind,
    objects: Option<Vec<CapacityProviderObject>>,
) -> CapacityProvider {
    CapacityProvider {
        provider: kind,
        state: if objects.is_some() {
            CapacityProviderState::Read
        } else {
            CapacityProviderState::Unreadable
        },
        objects: objects.unwrap_or_default(),
    }
}

async fn list(
    reads: &mut Reads,
    api: Api<DynamicObject>,
    what: &str,
) -> Result<Option<Vec<DynamicObject>>, AppError> {
    let list = reads
        .list::<_, DynamicObject>(api, ListParams::default(), MAX_OBJECTS, what)
        .await?;
    let Some(list) = list else {
        return Ok(None);
    };
    if !list.complete {
        reads.gap(
            DeliveryGapReason::Truncated,
            format!("{what}: only the first {MAX_OBJECTS} were read."),
            None,
        );
    }
    Ok(Some(list.items))
}

fn shown(
    reads: &mut Reads,
    mut objects: Vec<CapacityProviderObject>,
    what: &str,
) -> Vec<CapacityProviderObject> {
    if objects.len() > SHOWN_OBJECTS {
        reads.gap(
            DeliveryGapReason::Truncated,
            format!("{what}: showing {SHOWN_OBJECTS} of {}.", objects.len()),
            None,
        );
        objects.truncate(SHOWN_OBJECTS);
    }
    objects
}

fn reference(reads: &Reads, resource: &ApiResource, object: &DynamicObject) -> DeliveryObjectRef {
    DeliveryObjectRef {
        cluster: reads.cluster.clone(),
        api_version: Some(resource.api_version.clone()),
        kind: resource.kind.clone(),
        namespace: object.metadata.namespace.clone(),
        name: object.metadata.name.clone().unwrap_or_default(),
        uid: object.metadata.uid.clone(),
    }
}

fn fact(label: impl Into<String>, value: impl Into<String>) -> CapacityFact {
    CapacityFact {
        label: label.into(),
        value: value.into(),
    }
}

async fn scaled_objects(
    reads: &mut Reads,
    resource: &ApiResource,
    workload: &DeliveryObjectRef,
) -> Result<Option<Vec<CapacityProviderObject>>, AppError> {
    let what = "KEDA ScaledObjects";
    let api = Api::namespaced_with(reads.client.clone(), &reads.namespace, resource);
    let Some(objects) = list(reads, api, what).await? else {
        return Ok(None);
    };
    let related = objects
        .iter()
        .filter(|object| targets(&object.data["spec"]["scaleTargetRef"], workload))
        .map(|object| {
            let spec = &object.data["spec"];
            let count = |field: &str, default| spec[field].as_i64().unwrap_or(default);
            let triggers = spec["triggers"].as_array().into_iter().flatten();
            let triggers: Vec<_> = triggers.filter_map(|item| item["type"].as_str()).collect();
            // KEDA's own defaults.
            let (min, max) = (count("minReplicaCount", 0), count("maxReplicaCount", 100));
            CapacityProviderObject {
                object: reference(reads, resource, object),
                relation: "Targets this workload".into(),
                facts: vec![
                    fact("Replicas", format!("{min} to {max} allowed")),
                    fact("Triggers", or_none(&triggers.join(", "))),
                ],
                conditions: conditions(
                    object,
                    &[
                        ("Ready", "True"),
                        ("Fallback", "False"),
                        ("Paused", "False"),
                    ],
                ),
            }
        })
        .collect();
    Ok(Some(shown(reads, related, what)))
}

fn or_none(text: &str) -> &str {
    if text.is_empty() { "none" } else { text }
}

/// Whether `scaleTargetRef` names the workload. KEDA defaults it to an `apps/v1` Deployment.
fn targets(target: &Value, workload: &DeliveryObjectRef) -> bool {
    let text = |field: &str, default| {
        let value = target[field].as_str().filter(|value| !value.is_empty());
        value.unwrap_or(default)
    };
    let group = |version: &str| {
        let group = version.split_once('/').map_or("", |(group, _)| group);
        group.to_string()
    };
    let api_version = workload.api_version.as_deref().unwrap_or_default();
    text("kind", "Deployment") == workload.kind
        && text("name", "") == workload.name
        && group(text("apiVersion", "apps/v1")) == group(api_version)
}

async fn node_pools(
    reads: &mut Reads,
    resource: &ApiResource,
    pools: &Pools,
) -> Result<Option<Vec<CapacityProviderObject>>, AppError> {
    let what = "Karpenter NodePools";
    let api = Api::all_with(reads.client.clone(), resource);
    let Some(objects) = list(reads, api, what).await? else {
        return Ok(None);
    };
    let found = objects
        .iter()
        .map(|object| {
            let name = object.metadata.name.as_deref().unwrap_or_default();
            let limits = object.data["spec"]["limits"].as_object();
            let used = &object.data["status"]["resources"];
            CapacityProviderObject {
                object: reference(reads, resource, object),
                relation: match pools.get(name) {
                    Some(1) => "Owns 1 of the nodes".into(),
                    Some(count) => format!("Owns {count} of the nodes"),
                    None => "Owns none of the nodes that were read".into(),
                },
                facts: limits
                    .into_iter()
                    .flatten()
                    .map(|(resource, limit)| {
                        let used = amount(&used[resource.as_str()]);
                        let used = used.unwrap_or_else(|| "not reported".into());
                        let limit = amount(limit).unwrap_or_else(|| "not reported".into());
                        fact(
                            format!("{resource} limit"),
                            format!("{used} of {limit} in use"),
                        )
                    })
                    .collect(),
                conditions: conditions(object, &[("Ready", "True")]),
            }
        })
        .collect();
    Ok(Some(shown(reads, found, what)))
}

/// A quantity, which YAML also allows as a number.
fn amount(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

/// Only claims that are not ready. A ready one is a node, which is read already.
async fn node_claims(
    reads: &mut Reads,
    resource: &ApiResource,
) -> Result<Option<Vec<CapacityProviderObject>>, AppError> {
    let what = "Karpenter NodeClaims";
    let api = Api::all_with(reads.client.clone(), resource);
    let Some(objects) = list(reads, api, what).await? else {
        return Ok(None);
    };
    let good = [
        ("Launched", "True"),
        ("Registered", "True"),
        ("Initialized", "True"),
        ("Ready", "True"),
    ];
    let found = objects
        .iter()
        .filter(|object| {
            let mut all = reported(object).into_iter();
            !all.any(|item| item.condition_type == "Ready" && item.status == "True")
        })
        .map(|object| {
            let labels = object.metadata.labels.as_ref();
            let pool = labels.and_then(|labels| labels.get("karpenter.sh/nodepool"));
            CapacityProviderObject {
                object: reference(reads, resource, object),
                relation: match pool {
                    Some(pool) => format!("Not ready, requested by NodePool {pool}"),
                    None => "Not ready".into(),
                },
                facts: Vec::new(),
                conditions: conditions(object, &good),
            }
        })
        .collect();
    Ok(Some(shown(reads, found, what)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reported {
    r#type: String,
    status: String,
    reason: Option<String>,
    message: Option<String>,
    last_transition_time: Option<Time>,
}

/// `status.conditions`. A condition of another shape is left out.
fn reported(object: &DynamicObject) -> Vec<ReportedCondition> {
    let all = object.data["status"]["conditions"].as_array();
    all.into_iter()
        .flatten()
        .filter_map(|item| Reported::deserialize(item).ok())
        .map(|item| {
            condition(
                &item.r#type,
                &item.status,
                item.reason.as_ref(),
                item.message.as_ref(),
                item.last_transition_time.as_ref(),
            )
        })
        .collect()
}

/// The listed conditions that are not in their good state.
fn conditions(object: &DynamicObject, good: &[(&str, &str)]) -> Vec<ReportedCondition> {
    let mut found = reported(object);
    found.retain(|item| {
        good.iter()
            .any(|(name, status)| item.condition_type == *name && item.status != *status)
    });
    found
}
