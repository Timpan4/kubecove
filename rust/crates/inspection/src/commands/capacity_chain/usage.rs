//! Measured use of the running Pods, kept apart from what they request.
use super::{Reads, matching, pod_requests, scheduling};
use crate::commands::quantity::Quantity;
use crate::commands::resources::workload_diagnosis::requests::{Amounts, display};
use crate::models::{AppError, AppErrorKind, DeliveryGapReason, MeasuredAmount, MeasuredUse};
use k8s_openapi::api::core::v1::Pod;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::LabelSelector;
use kube::api::{Api, ApiResource, DynamicObject, ObjectMeta};
use kubecove_kube::commands::list_projection;
use serde::Deserialize;
use std::collections::BTreeMap;

const WHAT: &str = "Measured use";
const RESOURCES: [&str; 2] = ["cpu", "memory"];

#[derive(Clone, Deserialize)]
struct Sample {
    #[serde(deserialize_with = "list_projection::metadata")]
    metadata: ObjectMeta,
    timestamp: Option<String>,
    #[serde(default)]
    containers: Vec<ContainerSample>,
}

#[derive(Clone, Deserialize)]
struct ContainerSample {
    #[serde(default)]
    usage: BTreeMap<String, String>,
}

pub(super) async fn read(
    reads: &mut Reads,
    running: &[&Pod],
    selector: Option<&LabelSelector>,
) -> Result<Option<MeasuredUse>, AppError> {
    let Some(params) = matching(selector).filter(|_| !running.is_empty()) else {
        return Ok(None);
    };
    let resource = ApiResource {
        group: "metrics.k8s.io".into(),
        version: "v1beta1".into(),
        api_version: "metrics.k8s.io/v1beta1".into(),
        kind: "PodMetrics".into(),
        plural: "pods".into(),
    };
    let api: Api<DynamicObject> =
        Api::namespaced_with(reads.client.clone(), &reads.namespace, &resource);
    let samples = match list_projection::list::<_, Sample>(api, &params).await {
        Ok(samples) => samples.items,
        Err(error) => {
            let error = AppError::from(error);
            if error.kind == AppErrorKind::NotFound {
                reads.gap(
                    DeliveryGapReason::Missing,
                    format!("{WHAT}: the metrics API is not installed."),
                    None,
                );
            } else {
                reads.failed(error, WHAT, None)?;
            }
            return Ok(None);
        }
    };
    let measured = add_up(running, &samples)?;
    let covered = measured.as_ref().map_or(0, |measured| measured.pods);
    let missing = running.len() - covered;
    if missing > 0 {
        let pods = match (covered, running.len()) {
            (0, 1) => "the running Pod".to_string(),
            (0, all) => format!("the {all} running Pods"),
            (_, all) => format!("{missing} of the {all} running Pods"),
        };
        reads.gap(
            DeliveryGapReason::Missing,
            format!("{WHAT}: the metrics API has no sample of {pods}."),
            None,
        );
    }
    Ok(measured)
}

/// Use and requests of the same Pods. A Pod counts only with a value for every resource, so a
/// total never mixes in a missing sample as zero.
fn add_up(running: &[&Pod], samples: &[Sample]) -> Result<Option<MeasuredUse>, AppError> {
    let samples: BTreeMap<&str, &Sample> = samples
        .iter()
        .filter_map(|sample| Some((sample.metadata.name.as_deref()?, sample)))
        .collect();
    let mut used = Amounts::new();
    let mut requested = Some(Amounts::new());
    let mut oldest: Option<&str> = None;
    let mut pods = 0;
    for pod in running {
        let name = pod.metadata.name.as_deref().unwrap_or_default();
        let Some((sample, own)) = samples
            .get(name)
            .and_then(|sample| Some((*sample, total(sample)?)))
        else {
            continue;
        };
        pods += 1;
        add(&mut used, own);
        let spec = pod.spec.clone().unwrap_or_default();
        let own = pod_requests(&scheduling::request_spec(&spec)?);
        requested = requested.zip(own).map(|(mut sum, own)| {
            add(&mut sum, own.amounts);
            sum
        });
        // The API writes UTC times of one format, which sort as text.
        let at = sample.timestamp.as_deref();
        oldest = match (oldest, at) {
            (Some(oldest), Some(at)) => Some(oldest.min(at)),
            (oldest, at) => oldest.or(at),
        };
    }
    Ok((pods > 0).then(|| MeasuredUse {
        pods,
        sampled_at: oldest.map(str::to_string),
        amounts: used
            .iter()
            .map(|(resource, amount)| MeasuredAmount {
                resource: resource.clone(),
                used: display(resource, *amount),
                requested: requested
                    .as_ref()
                    .and_then(|sum| sum.get(resource))
                    .map(|amount| display(resource, *amount)),
            })
            .collect(),
    }))
}

fn total(sample: &Sample) -> Option<Amounts> {
    if sample.containers.is_empty() {
        return None;
    }
    let mut total = Amounts::new();
    for container in &sample.containers {
        for resource in RESOURCES {
            let amount = Quantity::parse(container.usage.get(resource)?)?;
            add(&mut total, [(resource.to_string(), amount)]);
        }
    }
    Some(total)
}

fn add(total: &mut Amounts, more: impl IntoIterator<Item = (String, Quantity)>) {
    for (resource, amount) in more {
        let sum = total.entry(resource).or_default();
        *sum = *sum + amount;
    }
}
