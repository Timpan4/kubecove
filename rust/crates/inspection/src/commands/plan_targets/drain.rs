//! Cordon one Node, then evict its Pods one by one (ADR 0046).

use super::bulk::controlling_owner;
use crate::commands::helpers::validate_path_segment;
use crate::commands::resource_actions::kind_api_resource;
use crate::models::{
    AppError, AppErrorKind, NodeDrainOptions, PlanItemReviewState, PlanObjectRef, PlanOperation,
};
use k8s_openapi::api::core::v1::Pod;
use k8s_openapi::api::policy::v1::PodDisruptionBudget;
use kube::api::{Api, DynamicObject, ListParams, TypeMeta};
use kube::core::{Selector, SelectorExt};
use kubecove_kube::commands::plan::{PlanItemMeta, PlanReviewer, object_ref};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fmt::Debug;

const PAGE: u32 = 500;
const MAX_PAGES: usize = 4;
const MIRROR_ANNOTATION: &str = "kubernetes.io/config.mirror";

pub(super) async fn review(
    reviewer: &mut PlanReviewer,
    node: &str,
    uid: &str,
    options: &NodeDrainOptions,
) -> Result<(), AppError> {
    validate_path_segment(node, "node")?;
    validate_options(options)?;
    let client = reviewer.client();
    let node_resource = kind_api_resource("Node")?;
    let live = Api::<DynamicObject>::all_with(client.clone(), &node_resource)
        .get(node)
        .await?;
    if uid.is_empty() || live.metadata.uid.as_deref() != Some(uid) {
        return Err(invalid(format!(
            "Node {node} was replaced since it was selected"
        )));
    }

    let pod_resource = kind_api_resource("Pod")?;
    let pods = Api::<DynamicObject>::all_with(client.clone(), &pod_resource);
    let budgets = Api::<PodDisruptionBudget>::all(client);
    let on_node = ListParams::default().fields(&format!("spec.nodeName={node}"));
    let (pods, budgets) = tokio::join!(
        list_all(&pods, on_node),
        list_all(&budgets, ListParams::default())
    );
    let (pods, budgets) = (pods?, budgets?);
    if let Some(gap) = &pods.gap {
        reviewer.block(format!(
            "The Pods on this Node are not all known, so it cannot be drained. {gap}"
        ));
    }
    if let Some(gap) = &budgets.gap {
        reviewer.block(format!(
            "The PodDisruptionBudgets in all namespaces are not all known, so this Node cannot be drained. {gap}"
        ));
    }

    cordon(reviewer, &live, node).await?;
    reviewer.notice(
        "The Node stays cordoned after the drain, and also when you stop it or an eviction fails."
            .into(),
    );
    reviewer.notice(
        "Only the Pods listed here are evicted. A Pod that reaches the Node after this review stays."
            .into(),
    );

    let known_budgets = budgets.gap.is_none().then_some(budgets.items.as_slice());
    let mut evictions = vec![0_usize; budgets.items.len()];
    let mut objects = pods.items;
    objects.sort_by(|left, right| {
        (&left.metadata.namespace, &left.metadata.name)
            .cmp(&(&right.metadata.namespace, &right.metadata.name))
    });
    for mut object in objects {
        // Items of a list carry no type of their own.
        object.types = Some(TypeMeta {
            api_version: pod_resource.api_version.clone(),
            kind: pod_resource.kind.clone(),
        });
        let target = object_ref(&object);
        let mut meta = PlanItemMeta::new(
            PlanOperation::Evict,
            format!("Evict Pod {}", pod_label(&target)),
        );
        meta.managed_by = controlling_owner(&object.metadata);
        let decision = object.clone().try_parse::<Pod>().map_or_else(
            |error| Decision::Unknown(format!("This Pod could not be read: {error}")),
            |pod| classify(&pod, known_budgets, options),
        );
        match decision {
            Decision::Evict { notices, budget } => {
                if let Some(index) = budget {
                    evictions[index] += 1;
                }
                meta.notices = notices;
                reviewer.evict(&object, options, meta).await?;
            }
            Decision::Leave(reason) => {
                reviewer.note(target, PlanItemReviewState::Excluded, reason, meta);
            }
            Decision::Block(reason) => {
                reviewer.note(target, PlanItemReviewState::Blocked, reason, meta);
            }
            Decision::Unknown(reason) => {
                reviewer.note(target, PlanItemReviewState::Unavailable, reason, meta);
            }
        }
    }
    for (budget, wanted) in budgets.items.iter().zip(evictions) {
        if let Some(notice) = shared_budget_notice(budget, wanted) {
            reviewer.notice(notice);
        }
    }
    Ok(())
}

fn validate_options(options: &NodeDrainOptions) -> Result<(), AppError> {
    // Zero would remove the Pod object without waiting for its containers, which is a force delete.
    if options
        .grace_period_seconds
        .is_some_and(|seconds| seconds < 1)
    {
        return Err(invalid("the grace period must be at least 1 second"));
    }
    if options.pod_timeout_seconds == Some(0) {
        return Err(invalid("the Pod timeout must be at least 1 second"));
    }
    Ok(())
}

async fn cordon(
    reviewer: &mut PlanReviewer,
    live: &DynamicObject,
    node: &str,
) -> Result<(), AppError> {
    let meta = PlanItemMeta::new(
        PlanOperation::Cordon,
        format!("Cordon Node {node}, so no new Pods are scheduled on it"),
    );
    // Moves to `resource_actions::node::{is_cordoned, schedule_patch}` when that is on main.
    if is_cordoned(live) {
        // No item cordons this Node, so the start checks that it still is, before any eviction.
        let (name, uid) = (node.to_owned(), live.metadata.uid.clone());
        reviewer.guard(Box::new(move |client| {
            let (name, uid) = (name.clone(), uid.clone());
            Box::pin(async move {
                let node = kind_api_resource("Node")?;
                let live = Api::<DynamicObject>::all_with(client, &node)
                    .get(&name)
                    .await?;
                still_cordoned(&live, uid.as_deref())
            })
        }));
        reviewer.note(
            object_ref(live),
            PlanItemReviewState::Unchanged,
            "This Node is already cordoned.".into(),
            meta,
        );
        return Ok(());
    }
    let patch = json!({ "spec": { "unschedulable": true } });
    reviewer
        .patch(&kind_api_resource("Node")?, live, patch, meta)
        .await
}

fn is_cordoned(node: &DynamicObject) -> bool {
    node.data
        .pointer("/spec/unschedulable")
        .and_then(Value::as_bool)
        == Some(true)
}

/// Pods that are evicted from a Node that takes Pods again can come straight back to it.
fn still_cordoned(node: &DynamicObject, reviewed_uid: Option<&str>) -> Result<(), AppError> {
    if node.metadata.uid.as_deref() != reviewed_uid {
        return Err(invalid("the Node was replaced since the review"));
    }
    if !is_cordoned(node) {
        return Err(invalid(
            "the Node was cordoned at the review and is not any more. Review the drain again",
        ));
    }
    Ok(())
}

struct Listing<K> {
    items: Vec<K>,
    /// Why `items` is not everything.
    gap: Option<String>,
}

async fn list_all<K>(api: &Api<K>, mut params: ListParams) -> Result<Listing<K>, AppError>
where
    K: Clone + Debug + DeserializeOwned,
{
    params.limit = Some(PAGE);
    let mut items = Vec::new();
    for _ in 0..MAX_PAGES {
        let page = match api.list(&params).await.map_err(AppError::from) {
            Ok(page) => page,
            Err(error)
                if matches!(
                    error.kind,
                    AppErrorKind::Cancelled | AppErrorKind::CredentialUnavailable
                ) =>
            {
                return Err(error);
            }
            Err(error) => {
                let gap = Some(format!("The list failed: {}", error.message));
                return Ok(Listing { items, gap });
            }
        };
        items.extend(page.items);
        match page.metadata.continue_.filter(|token| !token.is_empty()) {
            Some(token) => params = params.continue_token(&token),
            None => return Ok(Listing { items, gap: None }),
        }
    }
    let gap = Some(format!("Only the first {} were read.", items.len()));
    Ok(Listing { items, gap })
}

#[derive(Debug, PartialEq)]
enum Decision {
    Evict {
        notices: Vec<String>,
        /// The budget whose allowance this eviction uses, by index.
        budget: Option<usize>,
    },
    Leave(String),
    Block(String),
    Unknown(String),
}

/// `budgets` is `None` when they are not all known. The Plan is blocked then.
fn classify(
    pod: &Pod,
    budgets: Option<&[PodDisruptionBudget]>,
    options: &NodeDrainOptions,
) -> Decision {
    let metadata = &pod.metadata;
    if metadata
        .annotations
        .as_ref()
        .is_some_and(|annotations| annotations.contains_key(MIRROR_ANNOTATION))
    {
        return Decision::Leave(
            "It is a static Pod. The kubelet runs it from the Node itself, so an eviction does not stop it."
                .into(),
        );
    }
    if metadata.deletion_timestamp.is_some() {
        return Decision::Leave("It is already terminating.".into());
    }
    if matches!(phase(pod), Some("Succeeded" | "Failed")) {
        return Decision::Leave("It has finished and runs nothing on this Node.".into());
    }
    let owner = controlling_owner(metadata);
    if owner
        .as_ref()
        .is_some_and(|owner| owner.kind == "DaemonSet" && owner.api_version.starts_with("apps/"))
    {
        return if options.ignore_daemon_sets {
            Decision::Leave("A DaemonSet runs it on every matching Node. It stays.".into())
        } else {
            Decision::Block(
                "A DaemonSet runs it and would start it here again. Allow leaving DaemonSet Pods in place."
                    .into(),
            )
        };
    }

    let mut blockers = Vec::new();
    let mut notices = Vec::new();
    if owner.is_none() {
        if options.evict_unmanaged {
            notices.push("No controller manages it, so nothing creates it again.".to_string());
        } else {
            blockers.push(
                "No controller manages it, so nothing creates it again. Allow evicting unmanaged Pods."
                    .to_string(),
            );
        }
    }
    let volumes = empty_dirs(pod);
    if !volumes.is_empty() {
        let lost = format!("The data in its emptyDir volumes is lost: {volumes}.");
        if options.delete_empty_dir_data {
            notices.push(lost);
        } else {
            blockers.push(format!("{lost} Allow deleting emptyDir data."));
        }
    }
    let mut uses = None;
    match budgets.map(|budgets| check_budgets(pod, budgets)) {
        None => notices.push("Its PodDisruptionBudget is not known.".into()),
        Some(Ok((index, notice))) => {
            uses = index;
            notices.extend(notice);
        }
        Some(Err(reason)) => blockers.push(reason),
    }
    if blockers.is_empty() {
        Decision::Evict {
            notices,
            budget: uses,
        }
    } else {
        Decision::Block(blockers.join(" "))
    }
}

/// Follows the order of the API server's eviction handler. `Ok` holds the budget whose allowance is
/// used and what to say about it, `Err` why Kubernetes would refuse the eviction now.
fn check_budgets(
    pod: &Pod,
    budgets: &[PodDisruptionBudget],
) -> Result<(Option<usize>, Option<String>), String> {
    // The API server evicts a Pending Pod without looking at budgets.
    if phase(pod) == Some("Pending") {
        return Ok((None, None));
    }
    let mut matching = Vec::new();
    for (index, budget) in budgets.iter().enumerate() {
        if budget.metadata.namespace == pod.metadata.namespace && selects(budget, pod)? {
            matching.push(index);
        }
    }
    let index = match matching[..] {
        [] => return Ok((None, None)),
        [index] => index,
        _ => {
            let names: Vec<_> = matching
                .iter()
                .map(|index| budget_name(&budgets[*index]))
                .collect();
            return Err(format!(
                "Several PodDisruptionBudgets match it ({}), and Kubernetes evicts no such Pod.",
                names.join(", ")
            ));
        }
    };
    let budget = &budgets[index];
    let name = budget_name(budget);
    let status = budget.status.as_ref();
    let healthy = status.and_then(|status| status.current_healthy);
    let desired = status.and_then(|status| status.desired_healthy);
    if !is_ready(pod) {
        let policy = budget
            .spec
            .as_ref()
            .and_then(|spec| spec.unhealthy_pod_eviction_policy.as_deref());
        match policy {
            Some("AlwaysAllow") => {
                let notice = format!(
                    "It is not ready, and PodDisruptionBudget {name} always allows evicting such Pods."
                );
                return Ok((None, Some(notice)));
            }
            None | Some("IfHealthyBudget") => {
                if let (Some(healthy), Some(desired)) = (healthy, desired)
                    && desired > 0
                    && healthy >= desired
                {
                    let notice = format!(
                        "It is not ready, and PodDisruptionBudget {name} has enough healthy Pods without it."
                    );
                    return Ok((None, Some(notice)));
                }
            }
            Some(other) => {
                return Err(format!(
                    "It is not ready, and PodDisruptionBudget {name} has the unknown eviction policy {other}."
                ));
            }
        }
    }
    let Some(status) = status else {
        return Err(format!("PodDisruptionBudget {name} reports no status yet."));
    };
    if status.observed_generation.unwrap_or(0) < budget.metadata.generation.unwrap_or(0) {
        return Err(format!(
            "The status of PodDisruptionBudget {name} is older than its spec, so Kubernetes refuses evictions."
        ));
    }
    match status.disruptions_allowed {
        Some(allowed) if allowed > 0 => Ok((
            Some(index),
            Some(format!(
                "PodDisruptionBudget {name} allows {allowed} {} now.",
                if allowed == 1 {
                    "eviction"
                } else {
                    "evictions"
                }
            )),
        )),
        Some(_) => Err(match (healthy, desired) {
            (Some(healthy), Some(desired)) => format!(
                "PodDisruptionBudget {name} allows no eviction now. {healthy} Pods are healthy and it needs {desired}."
            ),
            _ => format!("PodDisruptionBudget {name} allows no eviction now."),
        }),
        None => Err(format!(
            "PodDisruptionBudget {name} does not report how many evictions it allows."
        )),
    }
}

/// An absent selector matches no Pod, an empty one matches every Pod in the namespace.
fn selects(budget: &PodDisruptionBudget, pod: &Pod) -> Result<bool, String> {
    let Some(selector) = budget.spec.as_ref().and_then(|spec| spec.selector.clone()) else {
        return Ok(false);
    };
    let selector = Selector::try_from(selector).map_err(|_| {
        format!(
            "The selector of PodDisruptionBudget {} could not be evaluated.",
            budget_name(budget)
        )
    })?;
    let unlabeled = BTreeMap::new();
    Ok(selector.matches(pod.metadata.labels.as_ref().unwrap_or(&unlabeled)))
}

fn shared_budget_notice(budget: &PodDisruptionBudget, wanted: usize) -> Option<String> {
    let allowed = budget.status.as_ref()?.disruptions_allowed?;
    (usize::try_from(allowed).unwrap_or(0) < wanted).then(|| {
        format!(
            "PodDisruptionBudget {} allows {allowed} now, and this drain evicts {wanted} of its Pods. Later ones wait for ready replacements until the Pod timeout.",
            budget_name(budget)
        )
    })
}

fn budget_name(budget: &PodDisruptionBudget) -> &str {
    budget.metadata.name.as_deref().unwrap_or_default()
}

fn phase(pod: &Pod) -> Option<&str> {
    pod.status.as_ref()?.phase.as_deref()
}

fn is_ready(pod: &Pod) -> bool {
    pod.status
        .iter()
        .filter_map(|status| status.conditions.as_ref())
        .flatten()
        .any(|condition| condition.type_ == "Ready" && condition.status == "True")
}

fn empty_dirs(pod: &Pod) -> String {
    let names: Vec<_> = pod
        .spec
        .iter()
        .filter_map(|spec| spec.volumes.as_ref())
        .flatten()
        .filter(|volume| volume.empty_dir.is_some())
        .map(|volume| volume.name.as_str())
        .collect();
    names.join(", ")
}

fn pod_label(target: &PlanObjectRef) -> String {
    format!(
        "{}/{}",
        target.namespace.as_deref().unwrap_or_default(),
        target.name
    )
}

fn invalid(message: impl Into<String>) -> AppError {
    AppError::new(message, AppErrorKind::Validation)
}

#[cfg(test)]
#[path = "drain_tests.rs"]
mod tests;
