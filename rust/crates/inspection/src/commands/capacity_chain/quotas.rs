//! Quotas and limit ranges of the namespace, next to what one more Pod counts.
use super::{PodAmounts, Reads};
use crate::commands::quantity::Quantity;
use crate::commands::resources::workload_diagnosis::requests::display;
use crate::models::{
    AppError, CapacityLimitRange, CapacityQuota, CapacityQuotaLimit, DeliveryGapReason,
    LimitRangeAmount,
};
use k8s_openapi::api::core::v1::{LimitRange, LimitRangeItem, ResourceQuota};
use kube::api::ListParams;
use std::collections::BTreeSet;

const MAX_OBJECTS: usize = 100;

pub(super) async fn quotas(
    reads: &mut Reads,
    pod: &PodAmounts,
) -> Result<Option<Vec<CapacityQuota>>, AppError> {
    let api = reads.api::<ResourceQuota>();
    let what = "ResourceQuotas";
    let list = reads
        .list::<_, ResourceQuota>(api, ListParams::default(), MAX_OBJECTS, what)
        .await?;
    let Some(list) = list else {
        return Ok(None);
    };
    truncated(reads, list.complete, what);
    let quotas = list.items.into_iter().map(|quota| {
        let name = quota.metadata.name.as_deref().unwrap_or_default();
        let object = reads.reference("ResourceQuota", name, quota.metadata.uid.as_deref());
        let spec = quota.spec.unwrap_or_default();
        let selected = spec
            .scope_selector
            .and_then(|scope| scope.match_expressions);
        let selected = selected.into_iter().flatten().map(|scope| {
            let values = scope.values.unwrap_or_default();
            if values.is_empty() {
                format!("{} {}", scope.scope_name, scope.operator)
            } else {
                format!(
                    "{} {} {}",
                    scope.scope_name,
                    scope.operator,
                    values.join(", ")
                )
            }
        });
        let scopes: Vec<_> = spec.scopes.into_iter().flatten().chain(selected).collect();
        let status = quota.status.unwrap_or_default();
        let used = status.used.unwrap_or_default();
        let limits = status
            .hard
            .into_iter()
            .flatten()
            .map(|(resource, hard)| {
                let used = used.get(&resource).map(|amount| amount.0.clone());
                let per_pod = per_pod(&resource, pod);
                // A scoped quota may not count this Pod, so it is never called short.
                let left = used.as_deref().and_then(|used| left(used, &hard.0));
                let short = scopes.is_empty()
                    && left
                        .zip(per_pod)
                        .is_some_and(|(left, wanted)| left < wanted);
                CapacityQuotaLimit {
                    used,
                    hard: hard.0,
                    per_pod: per_pod.map(|amount| display(base(&resource), amount)),
                    short,
                    resource,
                }
            })
            .collect();
        CapacityQuota {
            object,
            scopes,
            limits,
        }
    });
    Ok(Some(quotas.collect()))
}

/// The amount left under a limit. `None` when either text is not a quantity.
pub(super) fn left(used: &str, hard: &str) -> Option<Quantity> {
    Some(Quantity::parse(hard)? - Quantity::parse(used)?)
}

/// The Pod resource a quota resource counts, such as `cpu` for `requests.cpu`.
pub(super) fn base(resource: &str) -> &str {
    let resource = resource.strip_prefix("requests.").unwrap_or(resource);
    resource.strip_prefix("limits.").unwrap_or(resource)
}

/// `None` for a resource that Pods do not count toward or that this Pod does not declare.
fn per_pod(resource: &str, pod: &PodAmounts) -> Option<Quantity> {
    if matches!(resource, "pods" | "count/pods") {
        return Quantity::parse("1");
    }
    let declared = if resource.starts_with("limits.") {
        &pod.limits
    } else {
        &pod.requests
    };
    declared.as_ref()?.get(base(resource)).copied()
}

pub(super) async fn limit_ranges(
    reads: &mut Reads,
) -> Result<Option<Vec<CapacityLimitRange>>, AppError> {
    let api = reads.api::<LimitRange>();
    let what = "LimitRanges";
    let list = reads
        .list::<_, LimitRange>(api, ListParams::default(), MAX_OBJECTS, what)
        .await?;
    let Some(list) = list else {
        return Ok(None);
    };
    truncated(reads, list.complete, what);
    let ranges = list.items.into_iter().map(|range| {
        let name = range.metadata.name.as_deref().unwrap_or_default();
        CapacityLimitRange {
            object: reads.reference("LimitRange", name, range.metadata.uid.as_deref()),
            limits: range
                .spec
                .iter()
                .flat_map(|spec| &spec.limits)
                .flat_map(amounts)
                .collect(),
        }
    });
    Ok(Some(ranges.collect()))
}

fn amounts(item: &LimitRangeItem) -> Vec<LimitRangeAmount> {
    let maps = [&item.min, &item.max, &item.default_request, &item.default];
    let resources: BTreeSet<&String> = maps
        .iter()
        .flat_map(|map| map.iter().flatten())
        .map(|(resource, _)| resource)
        .collect();
    resources
        .into_iter()
        .map(|resource| {
            let [min, max, default_request, default_limit] = maps.map(|map| {
                let amount = map.as_ref().and_then(|map| map.get(resource));
                amount.map(|amount| amount.0.clone())
            });
            LimitRangeAmount {
                applies_to: item.type_.clone(),
                resource: resource.clone(),
                min,
                max,
                default_request,
                default_limit,
            }
        })
        .collect()
}

fn truncated(reads: &mut Reads, complete: bool, what: &str) {
    if !complete {
        reads.gap(
            DeliveryGapReason::Truncated,
            format!("{what}: only the first {MAX_OBJECTS} were read."),
            None,
        );
    }
}
