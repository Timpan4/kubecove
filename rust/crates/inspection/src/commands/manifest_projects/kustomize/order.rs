//! The order of the result. Without `sortOptions`, `kustomize build` uses the legacy order.

use super::config::{LegacySortOptions, SortOptions};
use super::resource::{Identity, Resource};
use std::cmp::Ordering;
use std::collections::HashMap;

const ORDER_FIRST: &[&str] = &[
    "Namespace",
    "ResourceQuota",
    "StorageClass",
    "CustomResourceDefinition",
    "ServiceAccount",
    "PodSecurityPolicy",
    "Role",
    "ClusterRole",
    "RoleBinding",
    "ClusterRoleBinding",
    "ConfigMap",
    "Secret",
    "Endpoints",
    "Service",
    "LimitRange",
    "PriorityClass",
    "PersistentVolume",
    "PersistentVolumeClaim",
    "Deployment",
    "StatefulSet",
    "CronJob",
    "PodDisruptionBudget",
];
const ORDER_LAST: &[&str] = &[
    "MutatingWebhookConfiguration",
    "ValidatingWebhookConfiguration",
];

/// Where a kind sorts: listed first, not listed, or listed last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
    First(usize),
    Unlisted,
    Last(usize),
}

fn owned(kinds: &[&str]) -> Vec<String> {
    kinds.iter().map(|kind| (*kind).to_owned()).collect()
}

/// Returns the reason when the options are not valid. The order is then left alone.
pub(super) fn sort(
    resources: &mut [Resource],
    options: Option<&SortOptions>,
) -> Result<(), &'static str> {
    let default = LegacySortOptions {
        order_first: owned(ORDER_FIRST),
        order_last: owned(ORDER_LAST),
    };
    let legacy = match options {
        None => &default,
        Some(options) => match (options.order.as_str(), &options.legacy_sort_options) {
            ("legacy", Some(legacy)) => legacy,
            ("legacy", None) => &default,
            ("fifo", None) => return Ok(()),
            ("fifo", Some(_)) => return Err("legacySortOptions needs the legacy order."),
            _ => return Err("The order must be fifo or legacy."),
        },
    };

    let mut ranks: HashMap<&str, Rank> = HashMap::new();
    for (index, kind) in legacy.order_first.iter().enumerate() {
        ranks.insert(kind, Rank::First(index));
    }
    for (index, kind) in legacy.order_last.iter().enumerate() {
        ranks.insert(kind, Rank::Last(index));
    }
    resources.sort_by(|left, right| compare(&ranks, &left.current(), &right.current()));
    Ok(())
}

fn compare(ranks: &HashMap<&str, Rank>, left: &Identity<'_>, right: &Identity<'_>) -> Ordering {
    let rank =
        |identity: &Identity<'_>| ranks.get(identity.kind).copied().unwrap_or(Rank::Unlisted);
    let by_rank = rank(left).cmp(&rank(right));
    if by_rank.is_ne() {
        return by_rank;
    }
    let mut by_type = type_key(left).cmp(&type_key(right));
    // The core Namespace goes before one of another group.
    if left.kind == "Namespace"
        && right.kind == "Namespace"
        && (left.group().is_empty() || right.group().is_empty())
    {
        by_type = by_type.reverse();
    }
    by_type.then_with(|| place_key(left).cmp(&place_key(right)))
}

/// Absent parts sort after ASCII letters, because of the tilde.
fn type_key(identity: &Identity<'_>) -> String {
    let part = |text: &str, absent: &str| {
        if text.is_empty() {
            absent.to_owned()
        } else {
            text.to_owned()
        }
    };
    format!(
        "{}_{}_{}",
        part(identity.group(), "~G"),
        part(identity.version(), "~V"),
        part(identity.kind, "~K")
    )
}

fn place_key(identity: &Identity<'_>) -> String {
    let namespace = if identity.namespace.is_empty() {
        "~X"
    } else {
        identity.namespace
    };
    format!("{namespace}|{}", identity.name)
}
