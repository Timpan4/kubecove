//! `OpenCost` allocation (ADR 0053). Its figures are shown as it reports them: `KubeCove` neither
//! prices anything itself nor fills an interval that is missing.

use super::owners;
use super::pods;
use super::profiles::invalid;
use super::store::ExternalProviderStore;
use super::transport::{Failure, Provider};
use crate::commands::{ClusterAccess, helpers::validate_path_segment};
use crate::models::{
    AppError, AppErrorKind, CostAllocation, CostAllocationRequest, CostAllocationRow, CostGap,
    CostGrouping, ExternalProviderKind, MetricCoverage,
};
use chrono::DateTime;
use futures_util::{StreamExt, TryStreamExt, stream};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};

const HOUR: i64 = 60 * 60;
const DAY: i64 = 24 * HOUR;
const MAX_RANGE: i64 = 30 * DAY;
const MAX_NAMESPACES: usize = 100;
const MAX_ROWS: usize = 2_000;
const ACCESS_CHECKS: usize = 8;
/// A scrape or two is always missing at the edges of an interval.
const FULL_INTERVAL: f64 = 0.9;
const IDLE: &str = "__idle__";
const METHOD: &str = "OpenCost charges each workload for the larger of its requests and its use.";

#[derive(Deserialize)]
struct Answer {
    code: u16,
    /// Present but null when nothing matches.
    #[serde(deserialize_with = "Option::deserialize")]
    data: Option<Vec<Option<HashMap<String, Allocation>>>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Allocation {
    #[serde(default)]
    properties: Option<Properties>,
    window: Interval,
    minutes: Option<f64>,
    cpu_core_hours: Option<f64>,
    ram_byte_hours: Option<f64>,
    cpu_cost: Option<f64>,
    ram_cost: Option<f64>,
    total_cost: Option<f64>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Properties {
    cluster: Option<String>,
    namespace: Option<String>,
    controller: Option<String>,
    controller_kind: Option<String>,
}

#[derive(Deserialize)]
struct Interval {
    start: String,
}

impl Allocation {
    /// `None` when any part that was used has no price. A sum without it would look exact.
    fn priced(&self) -> Option<f64> {
        let unpriced = |used: Option<f64>, cost: Option<f64>| {
            used.is_some_and(|used| used > 0.0) && cost.is_none_or(|cost| cost == 0.0)
        };
        if unpriced(self.cpu_core_hours, self.cpu_cost)
            || unpriced(self.ram_byte_hours, self.ram_cost)
        {
            return None;
        }
        finite(self.total_cost)
    }
}

fn finite(value: Option<f64>) -> Option<f64> {
    value.filter(|value| value.is_finite())
}

/// `OpenCost` writes `__unallocated__` and similar for what it cannot attribute.
fn named(value: Option<&String>) -> Option<String> {
    value
        .filter(|value| !value.is_empty() && !value.starts_with("__"))
        .cloned()
}

/// The window in whole steps. One step is one interval that can be missing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Steps {
    pub start: i64,
    pub end: i64,
    pub step: i64,
}

impl Steps {
    pub fn new(start: i64, end: i64, now: i64) -> Result<Self, AppError> {
        let end = end.min(now);
        if start < 0 || start >= end {
            return Err(invalid("Choose a time range that starts in the past."));
        }
        let start = start.max(end - MAX_RANGE);
        let step = if end - start <= 2 * DAY { HOUR } else { DAY };
        // Whole hours in both cases: a day can start at the user's midnight.
        let end = end - end % HOUR;
        let count = ((end - start) / step).max(1);
        Ok(Self {
            start: end - count * step,
            end,
            step,
        })
    }

    fn count(self) -> usize {
        usize::try_from((self.end - self.start) / self.step).unwrap_or(1)
    }
}

pub(super) async fn check(provider: &Provider, now: i64) -> Result<Option<String>, Failure> {
    let steps = Steps::new(now - 2 * HOUR, now, now).map_err(|_| Failure::Incompatible)?;
    fetch(provider, steps, "cluster", false).await.map(|_| None)
}

async fn fetch(
    provider: &Provider,
    steps: Steps,
    aggregate: &str,
    idle: bool,
) -> Result<Vec<HashMap<String, Allocation>>, Failure> {
    let answer: Answer = provider
        .get(
            "/allocation",
            &[
                ("window", format!("{},{}", steps.start, steps.end)),
                ("step", format!("{}h", steps.step / HOUR)),
                ("aggregate", aggregate.into()),
                ("accumulate", "false".into()),
                ("includeIdle", idle.to_string()),
                ("shareIdle", "false".into()),
            ],
        )
        .await?;
    if answer.code != 200 {
        return Err(Failure::Incompatible);
    }
    Ok(answer
        .data
        .unwrap_or_default()
        .into_iter()
        .flatten()
        .collect())
}

pub(super) async fn read(
    providers: &ExternalProviderStore,
    access: &ClusterAccess,
    request: &CostAllocationRequest,
    now: i64,
) -> Result<CostAllocation, AppError> {
    let steps = Steps::new(request.start, request.end, now)?;
    let (allowed, refused) = readable_namespaces(access, request).await?;
    let provider = Provider::open(
        providers,
        &request.provider_id,
        access,
        &request.cluster_context,
    )
    .await?;
    provider.require(ExternalProviderKind::OpenCost)?;
    let aggregate = match request.grouping {
        CostGrouping::Namespace => "cluster,namespace",
        CostGrouping::Workload => "cluster,namespace,controllerKind,controller",
    };
    // Idle cost belongs to the cluster, so it is asked for only with cluster-wide access.
    let idle = allowed.is_none();
    let result = match fetch(&provider, steps, aggregate, idle).await {
        Ok(sets) => summarize(
            sets,
            steps,
            request.grouping,
            allowed.as_ref(),
            provider.profile().cluster_labels.get("cluster"),
        ),
        Err(failure) => Err(failure),
    };
    let mut cost = CostAllocation {
        provider_id: provider.profile().id.clone(),
        provider_name: provider.profile().name.clone(),
        coverage: MetricCoverage::Complete,
        message: None,
        // The allocation API reports no currency.
        currency: None,
        method: None,
        start: steps.start,
        end: steps.end,
        rows: Vec::new(),
        idle_cost: None,
        gaps: Vec::new(),
        owners: Vec::new(),
        owners_message: None,
    };
    match result {
        Ok(summary) => summary.fill(&mut cost, &refused),
        Err(Failure::Cancelled) => return Err(AppError::cancelled()),
        Err(failure) => {
            cost.coverage = failure.coverage();
            cost.message = Some(failure.message(ExternalProviderKind::OpenCost));
        }
    }
    if let Some(workload) = request.workload.as_ref().filter(|_| !cost.rows.is_empty()) {
        let client = access.preview_client(&request.cluster_context).await?;
        let owners = Box::pin(owners::read(client, &request.cluster_context, workload)).await?;
        cost.owners = owners.chain;
        cost.owners_message = owners.message;
    }
    Ok(cost)
}

/// The namespaces the user may list Pods in, or `None` for the whole cluster, and the refused ones.
async fn readable_namespaces(
    access: &ClusterAccess,
    request: &CostAllocationRequest,
) -> Result<(Option<BTreeSet<String>>, Vec<String>), AppError> {
    let client = access.preview_client(&request.cluster_context).await?;
    let refusal = |scope: &str| {
        AppError::new(
            format!("Kubernetes denied list pods in {scope}, so no cost was requested."),
            AppErrorKind::Forbidden,
        )
    };
    if request.namespaces.is_empty() {
        return if pods::may_list(client, None).await? {
            Ok((None, Vec::new()))
        } else {
            Err(refusal("the whole cluster"))
        };
    }
    if request.namespaces.len() > MAX_NAMESPACES {
        return Err(invalid("Choose at most 100 namespaces."));
    }
    for namespace in &request.namespaces {
        validate_path_segment(namespace, "namespace")?;
    }
    // Owned names keep this future Send for the command boundary.
    let checked: Vec<(String, bool)> = stream::iter(request.namespaces.clone())
        .map(|namespace| {
            let client = client.clone();
            async move {
                let allowed = pods::may_list(client, Some(&namespace)).await?;
                Ok::<_, AppError>((namespace, allowed))
            }
        })
        .buffered(ACCESS_CHECKS)
        .try_collect()
        .await?;
    let (allowed, refused): (Vec<_>, Vec<_>) =
        checked.into_iter().partition(|(_, allowed)| *allowed);
    if allowed.is_empty() {
        return Err(refusal("the selected namespaces"));
    }
    Ok((
        Some(allowed.into_iter().map(|(name, _)| name).collect()),
        refused.into_iter().map(|(name, _)| name).collect(),
    ))
}

/// A sum that is absent as soon as one part is.
#[derive(Clone, Copy)]
struct Total(Option<f64>);

impl Total {
    const ZERO: Self = Self(Some(0.0));

    fn add(&mut self, value: Option<f64>) {
        self.0 = self
            .0
            .zip(finite(value))
            .map(|(sum, value)| sum + value)
            .filter(|sum| sum.is_finite());
    }
}

struct Group {
    cpu: Total,
    memory: Total,
    cost: Total,
}

type GroupKey = (Option<String>, Option<String>, Option<String>);

struct Summary {
    groups: BTreeMap<GroupKey, Group>,
    idle: Option<Total>,
    /// How much of each interval the provider had data for, from 0 to 1.
    intervals: Vec<f64>,
    steps: Steps,
}

fn summarize(
    sets: Vec<HashMap<String, Allocation>>,
    steps: Steps,
    grouping: CostGrouping,
    allowed: Option<&BTreeSet<String>>,
    cluster: Option<&String>,
) -> Result<Summary, Failure> {
    let mut summary = Summary {
        groups: BTreeMap::new(),
        idle: None,
        intervals: vec![0.0; steps.count()],
        steps,
    };
    let mut clusters = BTreeSet::new();
    let unknown = Properties::default();
    for (name, allocation) in sets.into_iter().flatten() {
        let properties = allocation.properties.as_ref().unwrap_or(&unknown);
        if cluster.is_some() && properties.cluster.as_ref() != cluster {
            continue;
        }
        clusters.insert(properties.cluster.clone());
        // Two clusters can have a namespace of the same name.
        if clusters.len() > 1 {
            return Err(Failure::SeveralClusters);
        }
        // A provider can return cluster-wide idle costs even with includeIdle=false.
        let idle = name.split('/').any(|part| part == IDLE);
        let namespace = named(properties.namespace.as_ref());
        if let Some(allowed) = allowed
            && (idle
                || !namespace
                    .as_ref()
                    .is_some_and(|namespace| allowed.contains(namespace)))
        {
            continue;
        }
        let started = DateTime::parse_from_rfc3339(&allocation.window.start)
            .map_err(|_| Failure::Incompatible)?
            .timestamp();
        let Some(interval) = usize::try_from((started - steps.start).div_euclid(steps.step))
            .ok()
            .and_then(|index| summary.intervals.get_mut(index))
        else {
            continue;
        };
        if idle {
            summary
                .idle
                .get_or_insert(Total::ZERO)
                .add(allocation.priced());
            continue;
        }
        let covered = finite(allocation.minutes).unwrap_or_default() * 60.0 / steps.step as f64;
        *interval = interval.max(covered.clamp(0.0, 1.0));
        let key = match grouping {
            CostGrouping::Namespace => (namespace, None, None),
            CostGrouping::Workload => (
                namespace,
                named(properties.controller_kind.as_ref()).map(|kind| kubernetes_kind(&kind)),
                named(properties.controller.as_ref()),
            ),
        };
        let group = summary.groups.entry(key).or_insert(Group {
            cpu: Total::ZERO,
            memory: Total::ZERO,
            cost: Total::ZERO,
        });
        group.cpu.add(allocation.cpu_core_hours);
        group.memory.add(allocation.ram_byte_hours);
        group.cost.add(allocation.priced());
    }
    Ok(summary)
}

/// `OpenCost` writes kinds in lower case.
fn kubernetes_kind(kind: &str) -> String {
    match kind {
        "deployment" => "Deployment",
        "statefulset" => "StatefulSet",
        "daemonset" => "DaemonSet",
        "replicaset" => "ReplicaSet",
        "job" => "Job",
        "cronjob" => "CronJob",
        other => other,
    }
    .to_owned()
}

impl Summary {
    fn fill(self, cost: &mut CostAllocation, refused: &[String]) {
        let gaps = self.gaps();
        let covered = self.intervals.iter().sum::<f64>() / self.intervals.len() as f64;
        if covered == 0.0 {
            cost.coverage = MetricCoverage::NoData;
            cost.message = Some(
                "The provider has no allocation for this window. This does not mean zero cost."
                    .into(),
            );
            return;
        }
        let covered = if gaps.is_empty() { 1.0 } else { covered };
        let truncated = self.groups.len() > MAX_ROWS;
        let unpriced = self.groups.values().any(|group| group.cost.0.is_none());
        let mut notes = Vec::new();
        if !gaps.is_empty() {
            notes.push(
                "Part of the window has no allocation data. Costs cover only the rest.".to_owned(),
            );
        }
        if unpriced {
            notes.push(
                if self.groups.values().all(|group| group.cost.0.is_none()) {
                    "The provider reported use without a price, so no cost is shown.".into()
                } else {
                    "Some use has no price, so its cost is not shown.".into()
                },
            );
        }
        if !refused.is_empty() {
            notes.push(format!(
                "Kubernetes denied list pods in {}, so its cost is not included.",
                refused.join(", ")
            ));
        }
        if truncated {
            notes.push(format!("Only the first {MAX_ROWS} rows are shown."));
        }
        if self.groups.is_empty() {
            notes.push("The provider has no allocation for the selected namespaces.".into());
        }
        cost.coverage = if self.groups.is_empty() {
            MetricCoverage::NoData
        } else if notes.is_empty() {
            MetricCoverage::Complete
        } else {
            MetricCoverage::Partial
        };
        cost.message = (!notes.is_empty()).then(|| notes.join(" "));
        cost.method = Some(METHOD.into());
        cost.idle_cost = self.idle.and_then(|idle| idle.0);
        cost.gaps = gaps;
        cost.rows = self
            .groups
            .into_iter()
            .take(MAX_ROWS)
            .map(
                |((namespace, workload_kind, workload_name), group)| CostAllocationRow {
                    namespace,
                    workload_kind,
                    workload_name,
                    cpu_core_hours: group.cpu.0,
                    memory_byte_hours: group.memory.0,
                    cost: group.cost.0,
                    covered: Some(covered),
                },
            )
            .collect();
    }

    /// Neighbouring missing intervals are one gap.
    fn gaps(&self) -> Vec<CostGap> {
        let mut gaps: Vec<CostGap> = Vec::new();
        let mut start = self.steps.start;
        for covered in &self.intervals {
            let end = start + self.steps.step;
            let message = if *covered == 0.0 {
                Some("No allocation data for this interval.".to_owned())
            } else if *covered < FULL_INTERVAL {
                Some(format!(
                    "Allocation data covers {:.0}% of this interval.",
                    covered * 100.0
                ))
            } else {
                None
            };
            if let Some(message) = message {
                match gaps.last_mut() {
                    Some(gap) if gap.end == start && gap.message == message => gap.end = end,
                    _ => gaps.push(CostGap {
                        start,
                        end,
                        message,
                    }),
                }
            }
            start = end;
        }
        gaps
    }
}
