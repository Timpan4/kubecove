//! Rows and detail sections of `PodDisruptionBudgets` and `ResourceQuotas`.
//!
//! Neither kind has a health state (ADR 0018), so rows state facts and stay not evaluated.
//! A value the API did not report is named as such, never read as zero.
use super::builtin_summary::BuiltinSummary;
use crate::commands::quantity::Quantity;
use crate::models::{ResourceDetailRow, ResourceDetailSection};
use k8s_openapi::api::core::v1::ResourceQuota;
use k8s_openapi::api::policy::v1::{PodDisruptionBudget, PodDisruptionBudgetStatus};
use k8s_openapi::apimachinery::pkg::{
    api::resource::Quantity as ApiQuantity, apis::meta::v1::LabelSelector,
    util::intstr::IntOrString,
};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
};

const SEPARATOR: &str = " · ";
const NOT_REPORTED: &str = "Not reported";
/// Limits a quota row names. Details list every one.
const ROW_LIMITS: usize = 3;

impl BuiltinSummary for PodDisruptionBudget {
    fn unassessed_status(&self) -> Option<String> {
        Some(budget_status(self))
    }

    fn raw_status(&self) -> Option<serde_json::Result<Value>> {
        self.status.as_ref().map(serde_json::to_value)
    }
}

impl BuiltinSummary for ResourceQuota {
    fn unassessed_status(&self) -> Option<String> {
        Some(quota_status(self))
    }

    fn raw_status(&self) -> Option<serde_json::Result<Value>> {
        self.status.as_ref().map(serde_json::to_value)
    }
}

/// The detail sections of a normalized document of either kind.
pub(super) fn sections(kind: &str, document: &Value) -> Vec<ResourceDetailSection> {
    match kind {
        "PodDisruptionBudget" => typed(document, budget_sections),
        "ResourceQuota" => typed(document, quota_sections),
        _ => Vec::new(),
    }
}

fn typed<K: DeserializeOwned>(
    document: &Value,
    project: fn(&K) -> Vec<ResourceDetailSection>,
) -> Vec<ResourceDetailSection> {
    match K::deserialize(document) {
        Ok(object) => project(&object),
        Err(error) => vec![ResourceDetailSection {
            title: "Details unavailable".into(),
            rows: vec![row("Error", error.to_string())],
        }],
    }
}

fn row(label: impl Into<String>, value: impl Into<String>) -> ResourceDetailRow {
    ResourceDetailRow {
        label: label.into(),
        value: value.into(),
    }
}

fn count(value: Option<i32>) -> String {
    value.map_or_else(|| NOT_REPORTED.into(), |count| count.to_string())
}

/// What a budget's status says about evicting a healthy Pod now.
enum Evictions {
    NoStatus,
    /// The controller has not processed the current spec. A failed sync leaves the observed
    /// generation behind too, so it is told apart from ordinary lag.
    Stale {
        sync_failed: bool,
    },
    AllowanceMissing,
    Allowed(i32),
    SyncFailed,
    /// The controller expects no Pods. Matching ones can still be terminating.
    NoPods,
    Blocked,
}

fn evictions(budget: &PodDisruptionBudget) -> Evictions {
    let Some(status) = &budget.status else {
        return Evictions::NoStatus;
    };
    let generation = budget.metadata.generation.unwrap_or(0);
    if status
        .observed_generation
        .is_none_or(|observed| observed < generation)
    {
        return Evictions::Stale {
            sync_failed: sync_failed(status),
        };
    }
    match status.disruptions_allowed {
        None => Evictions::AllowanceMissing,
        Some(allowed) if allowed > 0 => Evictions::Allowed(allowed),
        // A failed sync resets the allowance to zero and keeps the earlier counts.
        Some(_) if sync_failed(status) => Evictions::SyncFailed,
        Some(_) if status.expected_pods == Some(0) => Evictions::NoPods,
        Some(_) => Evictions::Blocked,
    }
}

fn sync_failed(status: &PodDisruptionBudgetStatus) -> bool {
    status
        .conditions
        .iter()
        .flatten()
        .any(|condition| condition.type_ == "DisruptionAllowed" && condition.reason == "SyncFailed")
}

fn budget_status(budget: &PodDisruptionBudget) -> String {
    let evictions = evictions(budget);
    let mut parts = vec![match evictions {
        Evictions::NoStatus => "Status not reported".to_string(),
        Evictions::Stale { sync_failed: true } => "Status stale, sync failed".into(),
        Evictions::Stale { sync_failed: false } => "Status stale".into(),
        Evictions::AllowanceMissing => "Allowance not reported".into(),
        Evictions::Allowed(1) => "Allows 1 disruption".into(),
        Evictions::Allowed(allowed) => format!("Allows {allowed} disruptions"),
        // Kubernetes can still evict a Pod that is not ready.
        Evictions::SyncFailed => "0 allowed, sync failed".into(),
        Evictions::NoPods => "0 expected Pods".into(),
        Evictions::Blocked => "0 allowed".into(),
    }];
    if let Some(status) = &budget.status {
        let stale = matches!(evictions, Evictions::Stale { .. });
        if let Some(allowed) = status.disruptions_allowed.filter(|_| stale) {
            parts.push(format!("last reported {allowed} allowed"));
        }
        if let (Some(current), Some(desired)) = (status.current_healthy, status.desired_healthy) {
            parts.push(format!("{current}/{desired} healthy"));
        }
    }
    parts.push(match budget_limit(budget) {
        Some((label, value)) => format!("{} {value}", label.to_lowercase()),
        None => "no budget set".into(),
    });
    parts.join(SEPARATOR)
}

fn budget_limit(budget: &PodDisruptionBudget) -> Option<(&'static str, String)> {
    let spec = budget.spec.as_ref()?;
    let (label, value) = match (&spec.min_available, &spec.max_unavailable) {
        (Some(value), _) => ("Min available", value),
        (None, Some(value)) => ("Max unavailable", value),
        (None, None) => return None,
    };
    let value = match value {
        IntOrString::Int(count) => count.to_string(),
        IntOrString::String(text) => text.clone(),
    };
    Some((label, value))
}

fn budget_sections(budget: &PodDisruptionBudget) -> Vec<ResourceDetailSection> {
    let mut rows = vec![row(
        "Evictions",
        match evictions(budget) {
            Evictions::NoStatus => "Unknown. No status is reported.".to_string(),
            Evictions::Stale { sync_failed: true } => {
                "Unknown. The status predates the current spec, and the disruption controller reports a failed sync. Kubernetes refuses to evict healthy Pods until it catches up."
                    .into()
            }
            Evictions::Stale { sync_failed: false } => {
                "Unknown. The status predates the current spec, and Kubernetes refuses to evict healthy Pods until it catches up."
                    .into()
            }
            Evictions::AllowanceMissing => "Unknown. Allowed disruptions are not reported.".into(),
            Evictions::Allowed(allowed) => format!("Allowed for {allowed} more"),
            Evictions::SyncFailed => {
                "Blocked for healthy Pods. The disruption controller could not sync this budget.".into()
            }
            Evictions::NoPods => "The disruption controller expects no Pods.".into(),
            Evictions::Blocked => "Blocked. No healthy Pod can be evicted.".into(),
        },
    )];
    let (label, value) = budget_limit(budget).unwrap_or(("Budget", "Not set".into()));
    rows.push(row(label, value));

    let status = budget.status.as_ref();
    let field = |read: fn(&PodDisruptionBudgetStatus) -> Option<i32>| count(status.and_then(read));
    rows.push(row(
        "Current healthy",
        field(|status| status.current_healthy),
    ));
    rows.push(row(
        "Desired healthy",
        field(|status| status.desired_healthy),
    ));
    rows.push(row("Expected Pods", field(|status| status.expected_pods)));
    rows.push(row(
        "Allowed disruptions",
        field(|status| status.disruptions_allowed),
    ));
    let observed = status.and_then(|status| status.observed_generation);
    let observed = observed.map_or_else(|| NOT_REPORTED.into(), |observed| observed.to_string());
    rows.push(row(
        "Observed generation",
        match budget.metadata.generation {
            Some(generation) => format!("{observed}, spec is {generation}"),
            None => observed,
        },
    ));

    let spec = budget.spec.as_ref();
    rows.push(row(
        "Unhealthy Pods",
        spec.and_then(|spec| spec.unhealthy_pod_eviction_policy.as_deref())
            .unwrap_or("IfHealthyBudget (default)"),
    ));
    rows.push(row(
        "Selector",
        selector_text(spec.and_then(|spec| spec.selector.as_ref())),
    ));
    let disrupted = status.and_then(|status| status.disrupted_pods.as_ref());
    rows.extend(
        disrupted
            .into_iter()
            .flat_map(BTreeMap::keys)
            .map(|pod| row("Evicting", pod)),
    );
    vec![ResourceDetailSection {
        title: "Disruption budget".into(),
        rows,
    }]
}

/// In `policy/v1` an empty selector matches every Pod and a missing one matches none.
pub(super) fn selector_text(selector: Option<&LabelSelector>) -> String {
    let Some(selector) = selector else {
        return "None, matches no Pods".into();
    };
    let labels = selector.match_labels.iter().flatten();
    let expressions = selector.match_expressions.iter().flatten();
    let parts = labels
        .map(|(key, value)| format!("{key}={value}"))
        .chain(expressions.map(|expression| {
            requirement(
                &expression.key,
                &expression.operator,
                expression.values.as_deref(),
            )
        }))
        .collect::<Vec<_>>();
    if parts.is_empty() {
        "Every Pod in the namespace".into()
    } else {
        parts.join(", ")
    }
}

pub(super) fn requirement(key: &str, operator: &str, values: Option<&[String]>) -> String {
    match values.filter(|values| !values.is_empty()) {
        Some(values) => format!("{key} {operator} ({})", values.join(", ")),
        None => format!("{key} {operator}"),
    }
}

/// How much of its limit a resource uses.
#[derive(Clone, Copy)]
enum Usage {
    /// Millionths of the limit.
    Share(i128),
    /// Something is used, but less than a millionth of the limit.
    Trace,
    /// Something is used although the limit is zero.
    OverZero,
    /// Nothing is allowed and nothing is used.
    NoneAllowed,
    Unknown,
}

impl Usage {
    fn of(used: Option<&str>, limit: Option<&str>) -> Self {
        let parsed = |text: Option<&str>| text.and_then(Quantity::parse);
        let (Some(used), Some(limit)) = (parsed(used), parsed(limit)) else {
            return Self::Unknown;
        };
        match used.millionths_of(limit) {
            Some(0) if !used.is_zero() => Self::Trace,
            Some(share) => Self::Share(share),
            None if used.is_zero() => Self::NoneAllowed,
            None => Self::OverZero,
        }
    }

    fn rank(self) -> Option<i128> {
        match self {
            // Leaves room for a trace between nothing and one millionth.
            Self::Share(share) => Some(share * 2),
            Self::Trace => Some(1),
            Self::OverZero => Some(i128::MAX),
            Self::NoneAllowed | Self::Unknown => None,
        }
    }

    fn text(self) -> Option<String> {
        match self {
            // Rounding down never shows a limit as reached before it is.
            Self::Trace => Some("<1%".into()),
            Self::Share(share) if (1..10_000).contains(&share) => Some("<1%".into()),
            Self::Share(share) => Some(format!("{}%", share / 10_000)),
            Self::OverZero => Some("over limit".into()),
            Self::NoneAllowed => Some("none allowed".into()),
            Self::Unknown => None,
        }
    }
}

struct Limit<'a> {
    resource: &'a str,
    used: Option<&'a str>,
    /// The limit in the spec, or the enforced one when the spec no longer has it.
    limit: Option<&'a str>,
    usage: Usage,
    /// How the status differs from the spec for this resource.
    drift: Option<String>,
}

impl Limit<'_> {
    fn amounts(&self) -> String {
        let limit = self.limit.unwrap_or("no limit");
        match self.used {
            Some(used) => format!("{used} of {limit}"),
            None => format!("usage not reported, limit {limit}"),
        }
    }
}

type Amounts = BTreeMap<String, ApiQuantity>;

/// Every limited resource, highest usage first and unranked ones last.
fn limits(quota: &ResourceQuota) -> Vec<Limit<'_>> {
    fn amount<'a>(amounts: Option<&'a Amounts>, resource: &str) -> Option<&'a str> {
        amounts?.get(resource).map(|quantity| quantity.0.as_str())
    }
    let status = quota.status.as_ref();
    let wanted = quota.spec.as_ref().and_then(|spec| spec.hard.as_ref());
    let enforced = status.and_then(|status| status.hard.as_ref());
    let used = status.and_then(|status| status.used.as_ref());
    let resources: BTreeSet<&str> = [wanted, enforced]
        .into_iter()
        .flatten()
        .flat_map(BTreeMap::keys)
        .map(String::as_str)
        .collect();
    let mut limits = resources
        .into_iter()
        .map(|resource| {
            let used = amount(used, resource);
            let wanted = amount(wanted, resource);
            let enforced = amount(enforced, resource);
            let drift = match (wanted, enforced) {
                (None, _) => Some("removed from the spec".into()),
                (Some(wanted), Some(enforced)) => {
                    (!same_amount(wanted, enforced)).then(|| format!("still enforcing {enforced}"))
                }
                (Some(_), None) => status.map(|_| "not enforced yet".into()),
            };
            let limit = wanted.or(enforced);
            Limit {
                resource,
                used,
                limit,
                usage: Usage::of(used, limit),
                drift,
            }
        })
        .collect::<Vec<_>>();
    limits.sort_by_key(|limit| Reverse(limit.usage.rank()));
    limits
}

fn same_amount(left: &str, right: &str) -> bool {
    match (Quantity::parse(left), Quantity::parse(right)) {
        (Some(left), Some(right)) => left == right,
        _ => left == right,
    }
}

fn scopes(quota: &ResourceQuota) -> Vec<String> {
    let Some(spec) = &quota.spec else {
        return Vec::new();
    };
    let selector = spec.scope_selector.as_ref();
    let expressions = selector.and_then(|selector| selector.match_expressions.as_ref());
    let named = spec.scopes.iter().flatten().cloned();
    named
        .chain(expressions.into_iter().flatten().map(|expression| {
            requirement(
                &expression.scope_name,
                &expression.operator,
                expression.values.as_deref(),
            )
        }))
        .collect()
}

fn quota_status(quota: &ResourceQuota) -> String {
    let limits = limits(quota);
    let mut parts = Vec::new();
    if limits.is_empty() {
        parts.push("No limits set".to_string());
    } else if quota.status.is_none() {
        parts.push("Usage not reported".into());
    } else if limits.iter().any(|limit| limit.drift.is_some()) {
        parts.push("Usage stale".into());
    }
    // The share comes first, so a narrow Status column still shows it.
    parts.extend(limits.iter().take(ROW_LIMITS).map(|limit| {
        let (resource, amounts) = (limit.resource, limit.amounts());
        match (limit.usage, limit.usage.text()) {
            (Usage::Share(_) | Usage::Trace, Some(share)) => {
                format!("{share} {resource}, {amounts}")
            }
            (_, Some(usage)) => format!("{resource} {usage}, {amounts}"),
            (_, None) => format!("{resource} {amounts}"),
        }
    }));
    if limits.len() > ROW_LIMITS {
        parts.push(format!("+{} more", limits.len() - ROW_LIMITS));
    }
    let scopes = scopes(quota);
    if !scopes.is_empty() {
        parts.push(format!("scopes {}", scopes.join(", ")));
    }
    parts.join(SEPARATOR)
}

fn quota_sections(quota: &ResourceQuota) -> Vec<ResourceDetailSection> {
    let limits = limits(quota);
    let highest = limits
        .first()
        .filter(|limit| limit.usage.rank().is_some())
        .and_then(|limit| Some(format!("{} {}", limit.resource, limit.usage.text()?)));
    let scopes = scopes(quota);
    let mut rows = vec![
        row("Highest usage", highest.as_deref().unwrap_or(NOT_REPORTED)),
        row(
            "Scopes",
            if scopes.is_empty() {
                "None, applies to the whole namespace".into()
            } else {
                scopes.join(", ")
            },
        ),
    ];
    if quota.status.is_some() && limits.iter().any(|limit| limit.drift.is_some()) {
        rows.push(row(
            "Freshness",
            "Stale. The status does not match the limits in the spec.",
        ));
    }
    let summary = ResourceDetailSection {
        title: "Quota".into(),
        rows,
    };
    let rows = if limits.is_empty() {
        vec![row("Limits", "None")]
    } else {
        limits
            .iter()
            .map(|limit| {
                let parts = [
                    Some(limit.amounts()),
                    limit.usage.text(),
                    limit.drift.clone(),
                ];
                let parts = parts.into_iter().flatten().collect::<Vec<_>>();
                row(limit.resource, parts.join(SEPARATOR))
            })
            .collect()
    };
    vec![
        summary,
        ResourceDetailSection {
            title: "Used against limits".into(),
            rows,
        },
    ]
}
