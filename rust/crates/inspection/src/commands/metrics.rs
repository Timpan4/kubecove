use crate::commands::{
    BackendCancellationRegistry, ClusterAccess, ClusterLiveStore, FiniteRead, ListClient,
    MAX_LIST_CONCURRENCY, diagnostic_field, helpers::list_params,
};
use crate::models::AppErrorKind;
use crate::models::{
    AppError, ResourceMetricSummary, ResourceMetricsAvailability,
    ResourceMetricsAvailabilityStatus, ResourceMetricsSummary,
};
use crate::runtime::State;
use futures_util::{StreamExt, stream};
use k8s_openapi::NamespaceResourceScope;
use k8s_openapi::api::apps::v1::ReplicaSet;
use k8s_openapi::api::core::v1::Pod;
use kube::{
    Client, Error,
    api::{Api, ApiResource, DynamicObject},
    discovery::verbs,
};
use kubecove_kube::commands::discover_resources;
use kubecove_kube::commands::list_projection;
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};

mod owners;
mod usage;
use owners::{OwnedObject, OwnerRow};
use usage::{ContainerTotals, Usage, lenient_string};

/// The fields used to summarize `PodMetrics` and `NodeMetrics`. Other
/// metadata, such as the Pod labels metrics-server copies, is skipped while
/// decoding instead of being built and dropped.
#[derive(Clone, Debug, Deserialize)]
struct MetricsProjection {
    #[serde(default)]
    metadata: Option<MetricsName>,
    #[serde(default, deserialize_with = "lenient_string")]
    timestamp: Option<String>,
    #[serde(default)]
    containers: ContainerTotals,
    #[serde(default)]
    usage: Usage,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct MetricsName {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    namespace: Option<String>,
}

impl MetricsProjection {
    fn into_summary(self, cluster_context: &str, kind: &str) -> ResourceMetricSummary {
        let names = self.metadata.unwrap_or_default();
        metric_summary(
            cluster_context,
            kind,
            names.name.unwrap_or_default(),
            names.namespace,
            self.timestamp,
            if kind == "Pod" {
                self.containers.0
            } else {
                self.usage
            },
        )
    }
}

async fn list_metrics(api: Api<DynamicObject>) -> Result<Vec<MetricsProjection>, Error> {
    Ok(list_projection::list(api, &list_params()).await?.items)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MetricsListStatus {
    Forbidden,
    Unavailable,
}

#[derive(Debug, Default)]
struct MetricsObjectList {
    objects: Vec<MetricsProjection>,
    failures: Vec<MetricsListStatus>,
}

fn metrics_api_resource(kind: &str, plural: &str) -> ApiResource {
    ApiResource {
        group: "metrics.k8s.io".to_string(),
        version: "v1beta1".to_string(),
        api_version: "metrics.k8s.io/v1beta1".to_string(),
        kind: kind.to_string(),
        plural: plural.to_string(),
    }
}

/// Whether the cluster serves listable pod or node metrics. A registered metrics
/// API whose server is down reads as absent.
async fn has_metrics_api(client: Client) -> Result<bool, AppError> {
    let discovered = discover_resources(&client, &["metrics.k8s.io"]).await?;
    let available = discovered.resources.iter().any(|(resource, capabilities)| {
        resource.api_version == "metrics.k8s.io/v1beta1"
            && matches!(resource.kind.as_str(), "PodMetrics" | "NodeMetrics")
            && capabilities.supports_operation(verbs::LIST)
    });
    Ok(available)
}

fn classify_metrics_error(error: &Error) -> MetricsListStatus {
    if crate::models::kube_error_kind(error) == AppErrorKind::Forbidden {
        MetricsListStatus::Forbidden
    } else {
        MetricsListStatus::Unavailable
    }
}

fn parse_cpu_millicores(value: &str) -> Option<f64> {
    let value = value.trim();
    let (number, multiplier) = if let Some(raw) = value.strip_suffix('n') {
        (raw, 1.0 / 1_000_000.0)
    } else if let Some(raw) = value.strip_suffix('u') {
        (raw, 1.0 / 1_000.0)
    } else if let Some(raw) = value.strip_suffix('m') {
        (raw, 1.0)
    } else {
        (value, 1_000.0)
    };
    let millicores = number.parse::<f64>().ok()? * multiplier;
    (millicores.is_finite() && millicores >= 0.0).then_some(millicores)
}

fn parse_memory_bytes(value: &str) -> Option<i64> {
    const UNITS: &[(&str, f64)] = &[
        ("Ki", 1024.0),
        ("Mi", 1_048_576.0),
        ("Gi", 1_073_741_824.0),
        ("Ti", 1_099_511_627_776.0),
        ("K", 1000.0),
        ("M", 1_000_000.0),
        ("G", 1_000_000_000.0),
        ("T", 1_000_000_000_000.0),
    ];
    let trimmed = value.trim();
    for (suffix, multiplier) in UNITS {
        if let Some(raw) = trimmed.strip_suffix(suffix) {
            let quantity = raw.parse::<f64>().ok()?;
            if !quantity.is_finite() || quantity < 0.0 {
                return None;
            }
            let bytes = (quantity * multiplier).round();
            // i64::MAX rounds up to 2^63 as f64, so the upper bound is exclusive.
            return if bytes.is_finite() && bytes >= 0.0 && bytes < i64::MAX as f64 {
                Some(bytes as i64)
            } else {
                None
            };
        }
    }
    trimmed.parse::<i64>().ok().filter(|bytes| *bytes >= 0)
}

fn decoded_usage(usage: Option<&Value>) -> Usage {
    usage
        .and_then(|usage| Usage::deserialize(usage).ok())
        .unwrap_or_default()
}

fn container_usage_totals(containers: Option<&Value>) -> (Option<f64>, Option<i64>) {
    let Usage { cpu, memory } = containers
        .and_then(|containers| ContainerTotals::deserialize(containers).ok())
        .unwrap_or_default()
        .0;
    (cpu, memory)
}

pub(crate) fn metric_from_object(
    cluster_context: &str,
    kind: &str,
    object: &DynamicObject,
) -> ResourceMetricSummary {
    let usage = if kind == "Pod" {
        let (cpu, memory) = container_usage_totals(object.data.get("containers"));
        Usage { cpu, memory }
    } else {
        decoded_usage(object.data.get("usage"))
    };
    metric_summary(
        cluster_context,
        kind,
        object.metadata.name.clone().unwrap_or_default(),
        object.metadata.namespace.clone(),
        object
            .data
            .get("timestamp")
            .and_then(Value::as_str)
            .map(str::to_owned),
        usage,
    )
}

fn metric_summary(
    cluster_context: &str,
    kind: &str,
    name: String,
    namespace: Option<String>,
    sampled_at: Option<String>,
    usage: Usage,
) -> ResourceMetricSummary {
    ResourceMetricSummary {
        kind: kind.to_string(),
        cluster: cluster_context.to_string(),
        name,
        namespace,
        cpu_millicores: usage.cpu,
        memory_bytes: usage.memory,
        sampled_at,
        source_pods: Vec::new(),
    }
}

async fn list_pod_metric_objects(client: Client, namespaces: &[String]) -> MetricsObjectList {
    let resource = metrics_api_resource("PodMetrics", "pods");
    let mut result = MetricsObjectList::default();
    if namespaces.is_empty() {
        let api: Api<DynamicObject> = Api::all_with(client, &resource);
        match list_metrics(api).await {
            Ok(objects) => result.objects = objects,
            Err(error) => result.failures.push(classify_metrics_error(&error)),
        }
        return result;
    }
    let outcomes = stream::iter(namespaces.to_vec())
        .map(|namespace| {
            let api: Api<DynamicObject> =
                Api::namespaced_with(client.clone(), &namespace, &resource);
            list_metrics(api)
        })
        .buffered(MAX_LIST_CONCURRENCY)
        .collect::<Vec<_>>()
        .await;
    for outcome in outcomes {
        match outcome {
            Ok(objects) => result.objects.extend(objects),
            Err(error) => result.failures.push(classify_metrics_error(&error)),
        }
    }
    result
}

async fn list_node_metric_objects(
    client: Client,
) -> Result<Vec<MetricsProjection>, MetricsListStatus> {
    let resource = metrics_api_resource("NodeMetrics", "nodes");
    let api: Api<DynamicObject> = Api::all_with(client, &resource);
    list_metrics(api)
        .await
        .map_err(|error| classify_metrics_error(&error))
}

/// The workload rollup reads only identity and owner, so each object is reduced to them while
/// its list decodes.
async fn list_owner_rows<K>(client: &ListClient, api: Api<K>) -> Result<Vec<OwnerRow<K>>, AppError>
where
    K: kube::Resource + k8s_openapi::Resource + Clone,
{
    let list = client.list::<_, OwnerRow<K>>(&api, &list_params()).await?;
    Ok(list.items)
}

/// Lists every namespace when none are given; otherwise the named namespaces, failing on the
/// first error in namespace order.
async fn list_in_namespaces<K>(
    client: ListClient,
    namespaces: &[String],
) -> Result<Vec<OwnerRow<K>>, AppError>
where
    K: kube::Resource<DynamicType = (), Scope = NamespaceResourceScope>
        + k8s_openapi::Resource
        + Clone,
{
    if namespaces.is_empty() {
        let api: Api<K> = Api::all(client.client().clone());
        return list_owner_rows(&client, api).await;
    }
    // Owned names keep this future Send for the command boundary.
    let outcomes = stream::iter(namespaces.to_vec())
        .map(|namespace| {
            let api: Api<K> = Api::namespaced(client.client().clone(), &namespace);
            list_owner_rows(&client, api)
        })
        .buffered(MAX_LIST_CONCURRENCY)
        .collect::<Vec<_>>()
        .await;
    let mut out = Vec::new();
    for outcome in outcomes {
        out.extend(outcome?);
    }
    Ok(out)
}

type WorkloadKey<'a> = (&'a str, &'a str, &'a str);

struct WorkloadMetric {
    summary: ResourceMetricSummary,
    cpu_overflowed: bool,
    memory_overflowed: bool,
}

fn add_workload_metric<'a>(
    by_workload: &mut BTreeMap<WorkloadKey<'a>, WorkloadMetric>,
    cluster_context: &str,
    key: WorkloadKey<'a>,
    pod_name: &str,
    metric: &ResourceMetricSummary,
) {
    let (kind, namespace, name) = key;
    let entry = by_workload.entry(key).or_insert_with(|| WorkloadMetric {
        cpu_overflowed: false,
        memory_overflowed: false,
        summary: ResourceMetricSummary {
            kind: kind.to_string(),
            cluster: cluster_context.to_string(),
            name: name.to_string(),
            namespace: Some(namespace.to_string()),
            cpu_millicores: None,
            memory_bytes: None,
            sampled_at: metric.sampled_at.clone(),
            source_pods: Vec::new(),
        },
    });
    if !entry.cpu_overflowed
        && let Some(cpu) = metric.cpu_millicores
    {
        let total = entry.summary.cpu_millicores.unwrap_or(0.0) + cpu;
        entry.summary.cpu_millicores = total.is_finite().then_some(total);
        entry.cpu_overflowed = entry.summary.cpu_millicores.is_none();
    }
    if !entry.memory_overflowed
        && let Some(memory) = metric.memory_bytes
    {
        entry.summary.memory_bytes = entry.summary.memory_bytes.unwrap_or(0).checked_add(memory);
        entry.memory_overflowed = entry.summary.memory_bytes.is_none();
    }
    if metric.sampled_at > entry.summary.sampled_at {
        entry.summary.sampled_at.clone_from(&metric.sampled_at);
    }
    entry.summary.source_pods.push(pod_name.to_string());
}

/// `pods` and `replicasets` are typed objects, their metadata, or listed owner rows.
pub(crate) fn aggregate_workload_metrics(
    cluster_context: &str,
    pods: &[impl OwnedObject],
    replicasets: &[impl OwnedObject],
    pod_metrics: &[ResourceMetricSummary],
) -> Vec<ResourceMetricSummary> {
    let metric_by_pod: HashMap<(&str, &str), &ResourceMetricSummary> = pod_metrics
        .iter()
        .filter_map(|metric| Some(((metric.namespace.as_deref()?, metric.name.as_str()), metric)))
        .collect();
    let replicaset_owner_by_key: BTreeMap<WorkloadKey<'_>, WorkloadKey<'_>> = replicasets
        .iter()
        .filter_map(|replicaset| {
            let namespace = replicaset.namespace()?;
            let name = replicaset.name()?;
            let (owner_kind, owner_name) = replicaset.owner()?;
            Some((
                ("ReplicaSet", namespace, name),
                (owner_kind, namespace, owner_name),
            ))
        })
        .collect();
    let mut by_workload: BTreeMap<WorkloadKey<'_>, WorkloadMetric> = BTreeMap::new();

    for pod in pods {
        let namespace = pod.namespace().unwrap_or_default();
        let name = pod.name().unwrap_or_default();
        let Some(metric) = metric_by_pod.get(&(namespace, name)) else {
            continue;
        };
        let Some((owner_kind, owner_name)) = pod.owner() else {
            continue;
        };
        let key = (owner_kind, namespace, owner_name);
        add_workload_metric(&mut by_workload, cluster_context, key, name, metric);

        if let Some(parent_key) = replicaset_owner_by_key.get(&key) {
            add_workload_metric(&mut by_workload, cluster_context, *parent_key, name, metric);
        }
    }

    by_workload
        .into_values()
        .map(|metric| metric.summary)
        .collect()
}

fn availability(
    status: ResourceMetricsAvailabilityStatus,
    message: impl Into<String>,
) -> ResourceMetricsAvailability {
    ResourceMetricsAvailability {
        status,
        message: Some(message.into()),
    }
}

pub fn resource_metrics_projection(
    cluster_context: &str,
    pod_metric_objects: &[DynamicObject],
    node_metric_objects: &[DynamicObject],
    pod_objects: &[impl kube::Resource],
    replicasets: &[impl kube::Resource],
    warnings: Vec<String>,
    had_forbidden_error: bool,
    had_unavailable_error: bool,
) -> ResourceMetricsSummary {
    let pods: Vec<_> = pod_metric_objects
        .iter()
        .map(|object| metric_from_object(cluster_context, "Pod", object))
        .collect();
    let nodes: Vec<_> = node_metric_objects
        .iter()
        .map(|object| metric_from_object(cluster_context, "Node", object))
        .collect();
    metrics_with_rollup(
        cluster_context,
        pods,
        nodes,
        pod_objects,
        replicasets,
        warnings,
        had_forbidden_error,
        had_unavailable_error,
    )
}

fn metrics_with_rollup(
    cluster_context: &str,
    pods: Vec<ResourceMetricSummary>,
    nodes: Vec<ResourceMetricSummary>,
    pod_objects: &[impl OwnedObject],
    replicasets: &[impl OwnedObject],
    warnings: Vec<String>,
    had_forbidden_error: bool,
    had_unavailable_error: bool,
) -> ResourceMetricsSummary {
    let workloads = aggregate_workload_metrics(cluster_context, pod_objects, replicasets, &pods);
    let status = if pods.is_empty() && nodes.is_empty() {
        if had_forbidden_error {
            ResourceMetricsAvailabilityStatus::Forbidden
        } else if had_unavailable_error {
            ResourceMetricsAvailabilityStatus::Unavailable
        } else {
            ResourceMetricsAvailabilityStatus::NoSamples
        }
    } else {
        ResourceMetricsAvailabilityStatus::Available
    };
    let message = match status {
        ResourceMetricsAvailabilityStatus::Available => "metrics available",
        ResourceMetricsAvailabilityStatus::Unavailable => "metrics API unavailable",
        ResourceMetricsAvailabilityStatus::Forbidden => "forbidden",
        ResourceMetricsAvailabilityStatus::NoSamples => "no samples yet",
    };

    ResourceMetricsSummary {
        cluster: cluster_context.to_string(),
        availability: availability(status, message),
        pods,
        nodes,
        workloads,
        warnings,
    }
}

fn project_decoded_metrics(
    cluster_context: &str,
    pod_items: Vec<MetricsProjection>,
    node_items: Vec<MetricsProjection>,
    pod_objects: &[impl OwnedObject],
    replicasets: &[impl OwnedObject],
    warnings: Vec<String>,
    had_forbidden_error: bool,
    had_unavailable_error: bool,
) -> ResourceMetricsSummary {
    metrics_with_rollup(
        cluster_context,
        pod_items
            .into_iter()
            .map(|item| item.into_summary(cluster_context, "Pod"))
            .collect(),
        node_items
            .into_iter()
            .map(|item| item.into_summary(cluster_context, "Node"))
            .collect(),
        pod_objects,
        replicasets,
        warnings,
        had_forbidden_error,
        had_unavailable_error,
    )
}

#[cfg(feature = "bench-support")]
pub fn decode_and_roll_up_resource_metrics(
    cluster_context: &str,
    pod_metrics: &str,
    node_metrics: &str,
    pod_objects: &[Pod],
    replicasets: &[ReplicaSet],
) -> Result<ResourceMetricsSummary, serde_json::Error> {
    let pods: kube::api::ObjectList<MetricsProjection> = serde_json::from_str(pod_metrics)?;
    let nodes: kube::api::ObjectList<MetricsProjection> = serde_json::from_str(node_metrics)?;
    Ok(project_decoded_metrics(
        cluster_context,
        pods.items,
        nodes.items,
        pod_objects,
        replicasets,
        Vec::new(),
        false,
        false,
    ))
}

pub async fn resource_metrics_from(
    access: &ClusterAccess,
    cluster_context: String,
    namespaces: Vec<String>,
) -> Result<ResourceMetricsSummary, AppError> {
    for namespace in &namespaces {
        crate::commands::helpers::validate_namespace(Some(namespace))?;
    }
    let lists = access.list_client(&cluster_context).await?;
    let client = lists.client().clone();
    match has_metrics_api(client.clone()).await {
        Ok(true) => {}
        Ok(false) => {
            return Ok(ResourceMetricsSummary {
                cluster: cluster_context,
                availability: availability(
                    ResourceMetricsAvailabilityStatus::Unavailable,
                    "metrics API unavailable",
                ),
                pods: Vec::new(),
                nodes: Vec::new(),
                workloads: Vec::new(),
                warnings: Vec::new(),
            });
        }
        Err(err) => {
            let forbidden = err.kind == AppErrorKind::Forbidden;
            return Ok(ResourceMetricsSummary {
                cluster: cluster_context,
                availability: availability(
                    if forbidden {
                        ResourceMetricsAvailabilityStatus::Forbidden
                    } else {
                        ResourceMetricsAvailabilityStatus::Unavailable
                    },
                    if forbidden {
                        "metrics API forbidden"
                    } else {
                        "metrics API unavailable"
                    },
                ),
                pods: Vec::new(),
                nodes: Vec::new(),
                workloads: Vec::new(),
                warnings: vec![format!("Metrics discovery unavailable: {}", err.message)],
            });
        }
    }

    // The metrics and the owner lists for the workload rollup are read
    // together; their results are applied in the old order, so warnings keep
    // their order. The boxes keep this future small while it holds all four.
    let (pod_result, node_result, pod_owners, replicaset_owners) = futures_util::join!(
        Box::pin(list_pod_metric_objects(client.clone(), &namespaces)),
        Box::pin(list_node_metric_objects(client)),
        Box::pin(list_in_namespaces::<Pod>(lists.clone(), &namespaces)),
        Box::pin(list_in_namespaces::<ReplicaSet>(lists, &namespaces)),
    );
    let mut warnings = Vec::new();
    let mut had_unavailable_error = false;
    let mut had_forbidden_error = pod_result.failures.contains(&MetricsListStatus::Forbidden);

    if had_forbidden_error {
        warnings.push("Pod metrics forbidden".to_string());
    }
    if pod_result
        .failures
        .contains(&MetricsListStatus::Unavailable)
    {
        had_unavailable_error = true;
        warnings.push("Pod metrics unavailable".to_string());
    }
    let node_objects = match node_result {
        Ok(objects) => objects,
        Err(status) => {
            if status == MetricsListStatus::Forbidden {
                had_forbidden_error = true;
                warnings.push("Node metrics forbidden".to_string());
            } else {
                had_unavailable_error = true;
                warnings.push("Node metrics unavailable".to_string());
            }
            Vec::new()
        }
    };
    let (pod_objects, replicasets) = match pod_owners {
        Ok(pod_objects) => match replicaset_owners {
            Ok(replicasets) => (pod_objects, replicasets),
            Err(err) => {
                warnings.push(format!(
                    "Workload owner rollup unavailable: {}",
                    err.message
                ));
                (pod_objects, Vec::new())
            }
        },
        Err(err) => {
            warnings.push(format!("Workload metrics unavailable: {}", err.message));
            (Vec::new(), Vec::new())
        }
    };

    Ok(project_decoded_metrics(
        &cluster_context,
        pod_result.objects,
        node_objects,
        &pod_objects,
        &replicasets,
        warnings,
        had_forbidden_error,
        had_unavailable_error,
    ))
}

pub async fn list_resource_metrics(
    cluster_context: String,
    namespaces: Vec<String>,
    kubeconfig_env_var: Option<String>,
    request_id: Option<String>,
    cancel_scope: Option<String>,
    live_store: State<'_, ClusterLiveStore>,
    cancellations: State<'_, BackendCancellationRegistry>,
) -> Result<ResourceMetricsSummary, AppError> {
    let namespace_count = namespaces.len();
    FiniteRead::new("list_resource_metrics")
        .label("context", &cluster_context)
        .label("namespaces", namespace_count)
        .cancellable(&cancellations, cancel_scope, request_id)
        .run(
            async move {
                let access = ClusterAccess::resolve(kubeconfig_env_var.as_deref())?
                    .sharing_lists(&live_store);
                resource_metrics_from(&access, cluster_context, namespaces).await
            },
            |summary| {
                vec![
                    diagnostic_field("status", format!("{:?}", summary.availability.status)),
                    diagnostic_field("namespaces", namespace_count),
                    diagnostic_field("pods", summary.pods.len()),
                    diagnostic_field("nodes", summary.nodes.len()),
                    diagnostic_field("workloads", summary.workloads.len()),
                ]
            },
        )
        .await
}

#[cfg(test)]
#[path = "metrics_tests.rs"]
mod tests;
