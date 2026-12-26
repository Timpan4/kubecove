//! Range queries to a Prometheus-compatible API. A step without a sample stays empty.

use super::pods;
use super::profiles::invalid;
use super::promql::{self, CLUSTER_LABELS, LabelStyle, Scope};
use super::store::ExternalProviderStore;
use super::transport::{Failure, Provider};
use crate::commands::ClusterAccess;
use crate::models::{
    AppError, ExternalProviderKind, MetricCoverage, MetricHistory, MetricHistoryRequest,
    MetricHistoryResult, MetricPoint, MetricSeries, MetricTemplate, MetricWindow,
};
use futures_util::future::join_all;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet, HashMap, btree_map::Entry};

const MAX_RANGE: i64 = 30 * 24 * 60 * 60;
const MIN_STEP: u32 = 15;
const MAX_STEPS: i64 = 1_000;
const MAX_SERIES: usize = 50;
const MAX_TEMPLATES: usize = 5;

#[derive(Deserialize)]
struct Answer<T> {
    status: String,
    data: Option<T>,
    /// Thanos reports stores it could not read here.
    #[serde(default)]
    warnings: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct QueryData {
    result_type: String,
    #[serde(default)]
    result: Vec<RawSeries>,
}

#[derive(Deserialize)]
struct RawSeries {
    #[serde(default)]
    metric: HashMap<String, String>,
    #[serde(default)]
    values: Vec<(f64, String)>,
}

#[derive(Deserialize)]
struct Instant {
    #[serde(rename = "resultType")]
    _result_type: String,
}

#[derive(Deserialize)]
struct BuildInfo {
    version: String,
}

/// Recognizes the API by a query that every compatible provider answers. The version is optional.
pub(super) async fn check(provider: &Provider) -> Result<Option<String>, Failure> {
    let answer: Answer<Instant> = provider
        .get("/api/v1/query", &[("query", "vector(1)".into())])
        .await?;
    if answer.status != "success" || answer.data.is_none() {
        return Err(Failure::Incompatible);
    }
    match provider
        .get::<Answer<BuildInfo>>("/api/v1/status/buildinfo", &[])
        .await
    {
        Ok(build) => Ok(build.data.map(|build| {
            build
                .version
                .chars()
                .filter(char::is_ascii_graphic)
                .take(40)
                .collect()
        })),
        Err(Failure::Cancelled) => Err(Failure::Cancelled),
        Err(_) => Ok(None),
    }
}

pub(super) async fn read(
    providers: &ExternalProviderStore,
    access: &ClusterAccess,
    request: &MetricHistoryRequest,
    now: i64,
) -> Result<MetricHistory, AppError> {
    let window = limited_window(request.window, now)?;
    let templates: BTreeSet<_> = request.templates.iter().copied().collect();
    if templates.is_empty() || request.templates.len() > MAX_TEMPLATES {
        return Err(invalid("Choose from one to five metrics."));
    }
    // Kubernetes answers first. A refusal ends the request before the provider sees it.
    let client = access.preview_client(&request.cluster_context).await?;
    let pods = pods::resolve(client, &request.target).await?;
    let provider = Provider::open(
        providers,
        &request.provider_id,
        access,
        &request.cluster_context,
    )
    .await?;
    provider.require(ExternalProviderKind::Prometheus)?;
    let scope = Scope {
        namespace: &request.target.namespace,
        pods: &pods.names,
        cluster_labels: &provider.profile().cluster_labels,
    };
    let mut identities = vec![None; templates.len()];
    let mut results = join_all(
        templates
            .into_iter()
            .zip(&mut identities)
            .map(|(template, identity)| {
                read_template(&provider, &scope, template, window, identity)
            }),
    )
    .await
    .into_iter()
    .collect::<Result<Vec<_>, _>>()?;
    // Every chart describes the same target, even when the queries return disjoint Pods.
    let mut observed = identities.iter().flatten();
    let mixed = observed
        .next()
        .is_some_and(|first| observed.any(|other| other != first));
    for result in &mut results {
        if mixed && !result.series.is_empty() {
            result.series.clear();
            result.truncated = false;
            result.coverage = MetricCoverage::Failed;
            result.message =
                Some(Failure::SeveralClusters.message(ExternalProviderKind::Prometheus));
            continue;
        }
        let bounds = pods.amounts.for_template(result.template);
        for series in &mut result.series {
            series.request = bounds.request;
            series.limit = bounds.limit;
        }
    }
    Ok(MetricHistory {
        provider_id: provider.profile().id.clone(),
        provider_name: provider.profile().name.clone(),
        target: request.target.clone(),
        window,
        pods: pods.names.clone(),
        message: pods.message,
        results,
    })
}

/// Applies the limits and aligns both ends to the step, so that a repeated read asks for the same
/// times.
pub(super) fn limited_window(window: MetricWindow, now: i64) -> Result<MetricWindow, AppError> {
    let end = window.end.min(now);
    if window.start < 0 || window.start >= end {
        return Err(invalid("Choose a time range that starts in the past."));
    }
    let start = window.start.max(end - MAX_RANGE);
    let smallest = (end - start).div_euclid(MAX_STEPS - 1) + 1;
    let step = i64::from(window.step_seconds.max(MIN_STEP)).max(smallest);
    let end = end - end % step;
    Ok(MetricWindow {
        start: (start - start % step).min(end),
        end,
        step_seconds: u32::try_from(step).unwrap_or(u32::MAX),
    })
}

async fn read_template(
    provider: &Provider,
    scope: &Scope<'_>,
    template: MetricTemplate,
    window: MetricWindow,
    identity: &mut Option<Vec<Option<String>>>,
) -> Result<MetricHistoryResult, AppError> {
    let empty = |coverage, message: String| MetricHistoryResult {
        template,
        unit: promql::unit(template),
        coverage,
        message: Some(message),
        series: Vec::new(),
        truncated: false,
    };
    if scope.pods.is_empty() {
        return Ok(empty(
            MetricCoverage::NoData,
            "There are no Pods to ask for.".into(),
        ));
    }
    match query_series(provider, scope, template, window).await {
        Ok(found) if found.series.is_empty() && !found.incomplete => {
            Ok(empty(MetricCoverage::NoData, no_data(template).into()))
        }
        Ok(found) => {
            identity.clone_from(&found.cluster_identity);
            Ok(found.into_result(template, scope))
        }
        Err(Failure::Cancelled) => Err(AppError::cancelled()),
        Err(failure) => Ok(empty(
            failure.coverage(),
            failure.message(ExternalProviderKind::Prometheus),
        )),
    }
}

fn no_data(template: MetricTemplate) -> &'static str {
    match template {
        MetricTemplate::OomKills => {
            "The provider has no OOM kill for these Pods, or does not collect this metric."
        }
        MetricTemplate::CpuThrottling => {
            "The provider has no throttling samples for these Pods. Containers without a CPU limit have none."
        }
        _ => "The provider has no samples for these Pods in this window. This does not mean zero.",
    }
}

struct Found {
    series: Vec<MetricSeries>,
    truncated: bool,
    /// The provider said that its answer is partial.
    incomplete: bool,
    /// Series that belong to another namespace, Pod or cluster than the one asked for.
    foreign: usize,
    /// Retain missing labels as well as known values for cross-template checks.
    cluster_identity: Option<Vec<Option<String>>>,
}

/// Tries the usual labels first, then the ones Prometheus renames to.
async fn query_series(
    provider: &Provider,
    scope: &Scope<'_>,
    template: MetricTemplate,
    window: MetricWindow,
) -> Result<Found, Failure> {
    let plain = query_style(provider, scope, template, window, LabelStyle::Plain).await?;
    if !plain.series.is_empty() {
        return Ok(plain);
    }
    let mut exported = query_style(provider, scope, template, window, LabelStyle::Exported).await?;
    exported.incomplete |= plain.incomplete;
    exported.foreign += plain.foreign;
    Ok(exported)
}

async fn query_style(
    provider: &Provider,
    scope: &Scope<'_>,
    template: MetricTemplate,
    window: MetricWindow,
    style: LabelStyle,
) -> Result<Found, Failure> {
    let answer: Answer<QueryData> = provider
        .get(
            "/api/v1/query_range",
            &[
                (
                    "query",
                    promql::query(template, scope, style, window.step_seconds),
                ),
                ("start", window.start.to_string()),
                ("end", window.end.to_string()),
                ("step", window.step_seconds.to_string()),
                ("timeout", "15s".into()),
            ],
        )
        .await?;
    let data = answer
        .data
        .filter(|data| answer.status == "success" && data.result_type == "matrix")
        .ok_or(Failure::Incompatible)?;
    let incomplete = answer.warnings.is_some_and(|warnings| !warnings.is_empty());
    collect(data.result, scope, style, window, incomplete)
}

/// Keeps only series of the requested scope, whatever the provider sent.
fn collect(
    raw: Vec<RawSeries>,
    scope: &Scope<'_>,
    style: LabelStyle,
    window: MetricWindow,
    incomplete: bool,
) -> Result<Found, Failure> {
    let label = |series: &RawSeries, name: &str| {
        series
            .metric
            .get(name)
            .filter(|value| !value.is_empty())
            .cloned()
    };
    let mut by_container = BTreeMap::new();
    let mut foreign = 0;
    let mut cluster_identity = None;
    for series in raw {
        let pod = label(&series, style.pod()).filter(|pod| scope.pods.contains(pod));
        let in_namespace = label(&series, style.namespace()).as_deref() == Some(scope.namespace);
        let in_cluster = scope
            .cluster_labels
            .iter()
            .all(|(name, value)| series.metric.get(name) == Some(value));
        let (Some(pod), true, true) = (pod, in_namespace, in_cluster) else {
            foreign += 1;
            continue;
        };
        {
            // Compare every retained label, including absence, even for disjoint Pods.
            let identity: Vec<_> = CLUSTER_LABELS
                .iter()
                .map(|name| label(&series, name))
                .collect();
            if cluster_identity
                .as_ref()
                .is_some_and(|first| first != &identity)
            {
                return Err(Failure::SeveralClusters);
            }
            cluster_identity = Some(identity);
        }
        match by_container.entry((pod, label(&series, style.container()))) {
            Entry::Vacant(slot) => {
                slot.insert(points(&series.values, window));
            }
            // The query keeps cluster labels, so only another cluster can repeat a container.
            Entry::Occupied(_) => return Err(Failure::SeveralClusters),
        }
    }
    let truncated = by_container.len() > MAX_SERIES;
    Ok(Found {
        series: by_container
            .into_iter()
            .take(MAX_SERIES)
            .map(|((pod, container), points)| MetricSeries {
                pod,
                container,
                points,
                request: None,
                limit: None,
            })
            .collect(),
        truncated,
        incomplete,
        foreign,
        cluster_identity,
    })
}

/// One point for each step. A missing, infinite or undefined sample is `None`.
fn points(values: &[(f64, String)], window: MetricWindow) -> Vec<MetricPoint> {
    let step = i64::from(window.step_seconds);
    let mut points: Vec<_> = (window.start..=window.end)
        .step_by(window.step_seconds as usize)
        .map(|time| MetricPoint { time, value: None })
        .collect();
    for (time, value) in values {
        let offset = time.round() as i64 - window.start;
        if offset % step != 0 {
            continue;
        }
        if let Some(point) = usize::try_from(offset / step)
            .ok()
            .and_then(|index| points.get_mut(index))
        {
            point.value = value.parse::<f64>().ok().filter(|value| value.is_finite());
        }
    }
    points
}

impl Found {
    fn into_result(self, template: MetricTemplate, scope: &Scope<'_>) -> MetricHistoryResult {
        let with_series: BTreeSet<_> = self.series.iter().map(|row| row.pod.as_str()).collect();
        let without_series = scope.pods.len() - with_series.len();
        let gaps = self
            .series
            .iter()
            .any(|row| row.points.iter().any(|point| point.value.is_none()));
        let mut notes = Vec::new();
        if gaps {
            notes.push("Some steps have no sample.".to_owned());
        }
        // An OOM kill is reported only for a container that had one.
        if without_series > 0 && template != MetricTemplate::OomKills && !self.truncated {
            notes.push(format!(
                "{without_series} of {} Pods have no samples.",
                scope.pods.len()
            ));
        }
        if self.truncated {
            notes.push(format!("Only the first {MAX_SERIES} series are shown."));
        }
        if self.incomplete {
            notes.push("The provider reported an incomplete answer.".into());
        }
        if self.foreign > 0 {
            notes.push("Samples from outside this scope were ignored.".into());
        }
        let coverage = if notes.is_empty() {
            MetricCoverage::Complete
        } else {
            MetricCoverage::Partial
        };
        if scope.cluster_labels.is_empty()
            && let Some(cluster) = self.cluster_identity.into_iter().flatten().flatten().next()
        {
            let cluster: String = cluster
                .chars()
                .filter(|c| !c.is_control())
                .take(80)
                .collect();
            notes.push(format!(
                "The samples name the cluster {cluster}, which this provider does not pin."
            ));
        }
        MetricHistoryResult {
            template,
            unit: promql::unit(template),
            coverage,
            message: (!notes.is_empty()).then(|| notes.join(" ")),
            series: self.series,
            truncated: self.truncated,
        }
    }
}
