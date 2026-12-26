//! Controllers whose Pods the API server refused to create.
use super::{Reads, condition, controlled_by, time};
use crate::models::{
    AppError, CreationRefusal, DeliveryGapReason, DeliveryObjectRef, NamedQuota, QuotaLimit,
    ReportedCondition, ReportedEvent,
};
use chrono::{DateTime, FixedOffset};
use k8s_openapi::api::apps::v1::{DaemonSet, Deployment, ReplicaSet, StatefulSet};
use k8s_openapi::api::batch::v1::Job;
use k8s_openapi::api::core::v1::{Pod, ResourceQuota};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::{LabelSelector, ObjectMeta};
use kube::api::ListParams;
use kube::core::Selector;
use kubecove_kube::commands::list_projection;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

const MAX_REPLICA_SETS: usize = 200;
const MAX_PODS: usize = 1000;

#[derive(Clone, Deserialize)]
struct PodCreated {
    #[serde(deserialize_with = "list_projection::metadata")]
    metadata: ObjectMeta,
}

pub(crate) async fn deployment(
    reads: &mut Reads,
    deployment: &Deployment,
) -> Result<Option<CreationRefusal>, AppError> {
    let Some(uid) = deployment.metadata.uid.as_deref() else {
        return Ok(None);
    };
    // Old Pods count in `replicas`, so a refused surge Pod shows only in its ReplicaSet.
    let desired = deployment.spec.replicas.unwrap_or(1);
    let rolled_out = deployment.status.as_ref().is_some_and(|status| {
        status.updated_replicas.unwrap_or(0) >= desired
            && status.observed_generation >= deployment.metadata.generation
    });
    if rolled_out {
        return Ok(None);
    }
    let Ok(selector) = Selector::try_from(deployment.spec.selector.clone()) else {
        return Ok(None);
    };
    let params = ListParams::default().labels_from(&selector);
    let what = "ReplicaSets of the Deployment";
    let api = reads.api::<ReplicaSet>();
    let sets = reads
        .list::<_, ReplicaSet>(api, params, MAX_REPLICA_SETS, what)
        .await?;
    let Some(sets) = sets else {
        return Ok(None);
    };
    if !sets.complete {
        reads.gap(
            DeliveryGapReason::Truncated,
            format!("{what}: only {MAX_REPLICA_SETS} were read."),
            None,
        );
    }
    let mut short: Vec<ReplicaSet> = sets.items;
    short.retain(|set| controlled_by(&set.metadata, uid) && missing(set) > 0);
    // During a rollout the newest ReplicaSet is the one the Deployment is waiting for.
    short.sort_by(|left, right| {
        let created = |set: &ReplicaSet| set.metadata.creation_timestamp.as_ref().map(|at| at.0);
        created(right).cmp(&created(left))
    });
    match short.first() {
        Some(set) => replica_set(reads, set).await,
        None => Ok(None),
    }
}

fn missing(set: &ReplicaSet) -> i32 {
    set.spec.replicas.unwrap_or(1) - set.status.as_ref().map_or(0, |status| status.replicas)
}

pub(crate) async fn replica_set(
    reads: &mut Reads,
    set: &ReplicaSet,
) -> Result<Option<CreationRefusal>, AppError> {
    let status = set.status.as_ref();
    let conditions = status.and_then(|status| status.conditions.as_ref());
    let failure = conditions
        .into_iter()
        .flatten()
        .find(|item| {
            item.type_.as_deref() == Some("ReplicaFailure")
                && item.status.as_deref() == Some("True")
        })
        .map(|item| {
            condition(
                "ReplicaFailure",
                "True",
                item.reason.as_ref(),
                item.message.as_ref(),
                item.last_transition_time.as_ref(),
            )
        });
    let name = set.metadata.name.as_deref().unwrap_or_default();
    let controller = reads.reference("ReplicaSet", name, set.metadata.uid.as_deref());
    let desired = set.spec.replicas.unwrap_or(1);
    refusal(
        reads,
        controller,
        desired,
        desired - missing(set),
        failure,
        Some(&set.spec.selector),
    )
    .await
}

pub(crate) async fn stateful_set(
    reads: &mut Reads,
    set: &StatefulSet,
) -> Result<Option<CreationRefusal>, AppError> {
    let name = set.metadata.name.as_deref().unwrap_or_default();
    let controller = reads.reference("StatefulSet", name, set.metadata.uid.as_deref());
    let desired = set.spec.replicas.unwrap_or(1);
    let observed = set.status.as_ref().map_or(0, |status| status.replicas);
    let selector = Some(&set.spec.selector);
    refusal(reads, controller, desired, observed, None, selector).await
}

pub(crate) async fn daemon_set(
    reads: &mut Reads,
    set: &DaemonSet,
) -> Result<Option<CreationRefusal>, AppError> {
    let Some(status) = &set.status else {
        return Ok(None);
    };
    let name = set.metadata.name.as_deref().unwrap_or_default();
    let controller = reads.reference("DaemonSet", name, set.metadata.uid.as_deref());
    let desired = status.desired_number_scheduled;
    let observed = status.current_number_scheduled;
    let selector = Some(&set.spec.selector);
    refusal(reads, controller, desired, observed, None, selector).await
}

pub(crate) async fn job(reads: &mut Reads, job: &Job) -> Result<Option<CreationRefusal>, AppError> {
    let spec = job.spec.clone().unwrap_or_default();
    let status = job.status.clone().unwrap_or_default();
    let ended = super::jobs::final_condition(&status).is_some();
    if ended || spec.suspend == Some(true) {
        return Ok(None);
    }
    let parallelism = spec.parallelism.unwrap_or(1);
    let remaining = spec.completions.map_or(parallelism, |completions| {
        completions - status.succeeded.unwrap_or(0)
    });
    // Without a completion count, one success stops new Pods.
    let desired = match spec.completions {
        None if status.succeeded.unwrap_or(0) > 0 => 0,
        _ => parallelism.min(remaining),
    };
    let name = job.metadata.name.as_deref().unwrap_or_default();
    let controller = reads.reference("Job", name, job.metadata.uid.as_deref());
    let active = status.active.unwrap_or(0);
    let selector = spec.selector.as_ref();
    refusal(reads, controller, desired, active, None, selector).await
}

/// `None` when the controller has its Pods now, so an old Event never explains the present.
async fn refusal(
    reads: &mut Reads,
    controller: DeliveryObjectRef,
    desired: i32,
    observed: i32,
    condition: Option<ReportedCondition>,
    selector: Option<&LabelSelector>,
) -> Result<Option<CreationRefusal>, AppError> {
    if observed >= desired {
        return Ok(None);
    }
    let mut events = reads.events(&controller, "FailedCreate").await?;
    // The condition is current. Without it, a Pod created after a refusal shows the refusal ended.
    if condition.is_none() && !events.is_empty() {
        drop_ended(reads, &controller, selector, &mut events).await?;
    }
    if events.is_empty() && condition.is_none() {
        return Ok(None);
    }
    let messages = condition.iter().filter_map(|item| item.message.as_deref());
    let messages = messages.chain(events.iter().map(|event| event.message.as_str()));
    let mut named: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    for message in messages {
        if let Some((quota, refused)) = quota_refusal(message) {
            named.entry(quota.into()).or_insert(refused);
        }
    }
    let mut quotas = Vec::new();
    for (name, refused) in named {
        if let Some(quota) = quota(reads, &name, &refused).await? {
            quotas.push(quota);
        }
    }
    Ok(Some(CreationRefusal {
        controller,
        desired,
        observed,
        condition,
        events,
        quotas,
    }))
}

/// Removes refusals older than the newest Pod the controller created.
async fn drop_ended(
    reads: &mut Reads,
    controller: &DeliveryObjectRef,
    selector: Option<&LabelSelector>,
    events: &mut Vec<ReportedEvent>,
) -> Result<(), AppError> {
    let parsed = |at: &str| DateTime::parse_from_rfc3339(at).ok();
    let mut keep_since = |created: Option<DateTime<FixedOffset>>| {
        events.retain(|event| {
            let refused = event.last_seen_at.as_deref().and_then(parsed);
            // Pod times have whole seconds, so a refusal in the same second is kept.
            refused.is_none_or(|refused| {
                created.is_none_or(|created| refused.timestamp() >= created.timestamp())
            })
        });
        events.is_empty()
    };
    let successes = reads.events(controller, "SuccessfulCreate").await?;
    let newest = successes.first();
    if keep_since(newest.and_then(|event| parsed(event.last_seen_at.as_deref()?))) {
        return Ok(());
    }
    // The Event is missing when it expired or the API server's Event limits dropped it.
    let selector = selector.cloned().map(Selector::try_from);
    let (Some(uid), Some(Ok(selector))) = (controller.uid.as_deref(), selector) else {
        return Ok(());
    };
    let what = format!("Pods of {} {}", controller.kind, controller.name);
    let params = ListParams::default().labels_from(&selector);
    let api = reads.api::<Pod>();
    let pods = reads
        .list::<_, PodCreated>(api, params, MAX_PODS, &what)
        .await?;
    let Some(pods) = pods else {
        return Ok(());
    };
    let owned = pods.items.iter().map(|pod| &pod.metadata);
    let newest = owned
        .filter(|metadata| controlled_by(metadata, uid))
        .filter_map(|metadata| time(metadata.creation_timestamp.as_ref()))
        .filter_map(|created| parsed(&created))
        .max();
    if !keep_since(newest) && !pods.complete {
        reads.gap(
            DeliveryGapReason::Truncated,
            format!("{what}: only {MAX_PODS} were read. A later Pod may show the refusal ended."),
            None,
        );
    }
    Ok(())
}

/// The quota a refusal names and the amounts it refused. Quota admission writes either
/// `exceeded quota: NAME, requested: a=1,b=2, used: ..., limited: ...` or
/// `failed quota: NAME: must specify a,b`.
pub(super) fn quota_refusal(message: &str) -> Option<(&str, BTreeMap<String, String>)> {
    if let Some((_, rest)) = message.split_once("exceeded quota: ") {
        let (name, rest) = rest.split_once(", requested: ")?;
        let (requested, _) = rest.split_once(", used: ")?;
        let requested = requested
            .split(',')
            .map(|pair| {
                let (resource, amount) = pair.split_once('=')?;
                Some((resource.to_string(), amount.to_string()))
            })
            .collect::<Option<_>>()?;
        return valid_name(name).then_some((name, requested));
    }
    let (_, rest) = message.split_once("failed quota: ")?;
    let (name, _) = rest.split_once(": must specify ")?;
    valid_name(name).then(|| (name, BTreeMap::new()))
}

/// The name goes into a request path, so only an object name passes.
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 253
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'-'))
}

async fn quota(
    reads: &mut Reads,
    name: &str,
    refused: &BTreeMap<String, String>,
) -> Result<Option<NamedQuota>, AppError> {
    let mut object = reads.reference("ResourceQuota", name, None);
    let quota = match reads.api::<ResourceQuota>().get(name).await {
        Ok(quota) => quota,
        Err(error) => {
            reads.failed(error, &format!("ResourceQuota {name}"), Some(object))?;
            return Ok(None);
        }
    };
    object.uid = quota.metadata.uid;
    let status = quota.status.unwrap_or_default();
    let (used, hard) = (
        status.used.unwrap_or_default(),
        status.hard.unwrap_or_default(),
    );
    // The refusal names what was over the limit. Without amounts, every limit is relevant.
    let resources: BTreeSet<&String> = if refused.is_empty() {
        hard.keys().collect()
    } else {
        refused.keys().collect()
    };
    let limits = resources
        .into_iter()
        .map(|resource| QuotaLimit {
            resource: resource.clone(),
            used: used.get(resource).map(|amount| amount.0.clone()),
            hard: hard.get(resource).map(|amount| amount.0.clone()),
            refused: refused.get(resource).cloned(),
        })
        .collect();
    Ok(Some(NamedQuota { object, limits }))
}
