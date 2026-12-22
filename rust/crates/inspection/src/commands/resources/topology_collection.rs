use super::topology_references as references;
use super::{
    builtin_summary::{BuiltinSummary, builtin_summary, metadata_summary, shared_summary},
    revisions::DEPLOYMENT_REVISION_ANNOTATION,
    topology::{
        DEPLOYMENT_REVISION_LABEL, TopologyInputResource, input_from_owned_metadata,
        input_with_summary,
    },
    topology_dynamic::{list_crd_definition_inputs, list_dynamic_topology_inputs},
    topology_network::{
        NetworkEndpointSlice, NetworkIngressBackend, NetworkService, NetworkTopologyInputs,
    },
};
use crate::commands::helpers::{
    FluxOwnershipIndex, SharedAssessments, enrich_resource_summaries_with_flux_inventory,
    list_params, read_flux_ownership_index,
};
use crate::commands::{ListClient, MAX_LIST_CONCURRENCY, MIN_RESOURCES_PER_THREAD};
use crate::models::{AppError, DiscoveredResourceKind};
use chrono::{DateTime, Utc};
use futures_util::{StreamExt, stream};
use k8s_openapi::api::{
    apps::v1::{DaemonSet, Deployment, ReplicaSet, StatefulSet},
    batch::v1::{CronJob, Job},
    core::v1::{ConfigMap, PersistentVolumeClaim, Pod, PodSpec, Secret, Service},
    discovery::v1::EndpointSlice,
    networking::v1::Ingress,
    storage::v1::StorageClass,
};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use k8s_openapi::{ClusterResourceScope, NamespaceResourceScope};
use kube::{Api, Error as KubeError, core::PartialObjectMeta};
use rayon::prelude::*;

fn attach_deployment_revision(input: &mut TopologyInputResource, metadata: &ObjectMeta) {
    let Some(revision) = metadata
        .annotations
        .as_ref()
        .and_then(|annotations| annotations.get(DEPLOYMENT_REVISION_ANNOTATION))
    else {
        return;
    };
    input
        .labels
        .insert(DEPLOYMENT_REVISION_LABEL.to_string(), revision.clone());
}

pub(super) struct TopologyInputCollection {
    pub resources: Vec<TopologyInputResource>,
    pub warnings: Vec<String>,
}

pub fn builtin_input<K: BuiltinSummary>(
    cluster_context: &str,
    object: &K,
    now: DateTime<Utc>,
) -> TopologyInputResource {
    input_with_summary(
        object.metadata(),
        builtin_summary(cluster_context, object, now),
    )
}

pub fn builtin_inputs<K: BuiltinSummary>(
    cluster_context: &str,
    objects: &[K],
    now: DateTime<Utc>,
) -> Vec<TopologyInputResource> {
    let mut shared = SharedAssessments::default();
    objects
        .iter()
        .map(|object| {
            input_with_summary(
                object.metadata(),
                shared_summary(cluster_context, object, now, &mut shared),
            )
        })
        .collect()
}

/// Builds the inputs of one listing, moving labels, uid and owner out of each object.
struct InputBuilder<'a> {
    cluster_context: &'a str,
    now: DateTime<Utc>,
    shared: SharedAssessments,
}

impl<'a> InputBuilder<'a> {
    fn new(cluster_context: &'a str, now: DateTime<Utc>) -> Self {
        Self {
            cluster_context,
            now,
            shared: SharedAssessments::default(),
        }
    }

    fn object<K: BuiltinSummary>(&mut self, object: &mut K) -> TopologyInputResource {
        let summary = shared_summary(self.cluster_context, object, self.now, &mut self.shared);
        input_from_owned_metadata(object.metadata_mut(), summary)
    }

    /// An object with the references that its Pod spec declares.
    fn workload<K: BuiltinSummary>(
        &mut self,
        workload: &mut K,
        pod_spec: impl Fn(&K) -> Option<&PodSpec>,
    ) -> TopologyInputResource {
        let mut input = self.object(workload);
        if let Some(pod_spec) = pod_spec(workload) {
            references::spec(&mut input, pod_spec);
        }
        input
    }

    fn pod(&mut self, mut pod: Pod) -> TopologyInputResource {
        let mut input = self.pod_with_ports(&mut pod);
        if let Some(pod_spec) = &pod.spec {
            references::spec(&mut input, pod_spec);
        }
        input
    }

    fn pod_with_ports(&mut self, pod: &mut Pod) -> TopologyInputResource {
        let mut input = self.object(pod);
        if let Some(pod_spec) = &pod.spec {
            input.port_hints = sorted_hints(pod_spec.containers.iter().flat_map(|container| {
                container
                    .ports
                    .iter()
                    .flatten()
                    .map(|port| port_hint(port.name.as_deref(), port.container_port))
            }));
        }
        input
    }

    fn service(&mut self, mut service: Service) -> (TopologyInputResource, NetworkService) {
        let mut input = self.object(&mut service);
        let spec = service.spec.unwrap_or_default();
        input.port_hints = sorted_hints(
            spec.ports
                .iter()
                .flatten()
                .map(|port| port_hint(port.name.as_deref(), port.port)),
        );

        let flow = NetworkService {
            namespace: service.metadata.namespace.unwrap_or_default(),
            name: service.metadata.name.unwrap_or_default(),
            service_type: spec.type_.unwrap_or_else(|| "ClusterIP".to_string()),
            selector: spec.selector.unwrap_or_default(),
        };
        (input, flow)
    }

    fn endpoint_slice(
        &mut self,
        mut slice: EndpointSlice,
    ) -> (TopologyInputResource, NetworkEndpointSlice) {
        let mut input = self.object(&mut slice);
        input.port_hints = sorted_hints(slice.ports.iter().flatten().filter_map(|port| {
            port.port
                .map(|number| port_hint(port.name.as_deref(), number))
        }));

        let target_pods = slice
            .endpoints
            .into_iter()
            .flatten()
            .filter_map(|endpoint| endpoint.target_ref)
            .filter(|target| target.kind.as_deref() == Some("Pod"))
            .filter_map(|target| target.name)
            .collect();
        let flow = NetworkEndpointSlice {
            namespace: slice.metadata.namespace.unwrap_or_default(),
            name: slice.metadata.name.unwrap_or_default(),
            service_name: input.labels.get("kubernetes.io/service-name").cloned(),
            target_pods,
        };
        (input, flow)
    }
}

/// The input of each Pod, in list order. Pods outnumber every other kind, so a
/// long list is built, and its objects freed, on several threads.
fn pod_inputs(
    cluster_context: &str,
    pods: Vec<Pod>,
    now: DateTime<Utc>,
    input: impl Fn(&mut InputBuilder<'_>, Pod) -> TopologyInputResource + Send + Sync,
) -> impl IndexedParallelIterator<Item = TopologyInputResource> {
    pods.into_par_iter()
        .with_min_len(MIN_RESOURCES_PER_THREAD)
        .map_init(move || InputBuilder::new(cluster_context, now), input)
}

pub(crate) fn metadata_inputs<K: BuiltinSummary>(
    cluster_context: &str,
    items: Vec<PartialObjectMeta<K>>,
    now: DateTime<Utc>,
) -> Vec<TopologyInputResource> {
    items
        .into_iter()
        .map(|mut item| {
            let summary = metadata_summary::<K>(cluster_context, &item.metadata, now);
            input_from_owned_metadata(&mut item.metadata, summary)
        })
        .collect()
}

pub(super) fn is_optional_topology_list_error(error: &KubeError) -> bool {
    matches!(error, KubeError::Api(api_error) if matches!(api_error.code, 403 | 404))
}

pub(super) fn push_topology_list_warning<T>(
    warnings: &mut Vec<String>,
    namespace: Option<&str>,
    error: &KubeError,
) where
    T: k8s_openapi::Resource,
{
    warnings.push(format!(
        "Skipped {}{} in topology: {}",
        <T as k8s_openapi::Resource>::KIND,
        namespace.map_or_else(
            || " across namespaces".to_string(),
            |namespace| format!(" in namespace {namespace}"),
        ),
        error
    ));
}

async fn list_namespaced_with_warnings<T>(
    client: ListClient,
    namespaces: &[String],
) -> Result<(Vec<T>, Vec<String>), AppError>
where
    T: Clone
        + std::fmt::Debug
        + serde::de::DeserializeOwned
        + k8s_openapi::Metadata<Ty = ObjectMeta>
        + kube::Resource<DynamicType = (), Scope = NamespaceResourceScope>
        + Send
        + Sync
        + 'static,
{
    let mut out = Vec::new();
    let mut warnings = Vec::new();
    if namespaces.is_empty() {
        let api: Api<T> = Api::all(client.client().clone());
        match client.list_objects(&api, &list_params()).await {
            Ok(rows) => out.extend(rows.items),
            Err(error) if is_optional_topology_list_error(&error) => {
                push_topology_list_warning::<T>(&mut warnings, None, &error);
            }
            Err(error) => return Err(AppError::from(error)),
        }
        return Ok((out, warnings));
    }
    let outcomes = stream::iter(namespaces.to_vec())
        .map(|namespace| {
            let api: Api<T> = Api::namespaced(client.client().clone(), &namespace);
            let client = &client;
            async move {
                (
                    namespace,
                    client
                        .list_objects(&api, &list_params())
                        .await
                        .map(|rows| rows.items),
                )
            }
        })
        .buffered(MAX_LIST_CONCURRENCY)
        .collect::<Vec<_>>()
        .await;

    for (namespace, outcome) in outcomes {
        match outcome {
            Ok(rows) => out.extend(rows),
            Err(error) if is_optional_topology_list_error(&error) => {
                push_topology_list_warning::<T>(&mut warnings, Some(&namespace), &error);
            }
            Err(error) => return Err(AppError::from(error)),
        }
    }
    Ok((out, warnings))
}

/// Lists only object metadata so Secret/ConfigMap payloads never reach the backend.
async fn list_namespaced_metadata_with_warnings<T>(
    client: ListClient,
    namespaces: &[String],
) -> Result<(Vec<PartialObjectMeta<T>>, Vec<String>), AppError>
where
    T: Clone
        + std::fmt::Debug
        + serde::de::DeserializeOwned
        + kube::Resource<DynamicType = (), Scope = NamespaceResourceScope>
        + k8s_openapi::Resource
        + Send
        + Sync
        + 'static,
{
    let scopes: Vec<Option<String>> = if namespaces.is_empty() {
        vec![None]
    } else {
        namespaces.iter().cloned().map(Some).collect()
    };
    let outcomes = stream::iter(scopes)
        .map(|namespace| {
            let api: Api<T> = match &namespace {
                Some(namespace) => Api::namespaced(client.client().clone(), namespace),
                None => Api::all(client.client().clone()),
            };
            let client = &client;
            async move {
                let rows = client.list_metadata(&api, &list_params()).await;
                (namespace, rows.map(|rows| rows.items))
            }
        })
        .buffered(MAX_LIST_CONCURRENCY)
        .collect::<Vec<_>>()
        .await;

    let mut out = Vec::new();
    let mut warnings = Vec::new();
    for (namespace, outcome) in outcomes {
        match outcome {
            Ok(rows) => out.extend(rows),
            Err(error) if is_optional_topology_list_error(&error) => {
                push_topology_list_warning::<T>(&mut warnings, namespace.as_deref(), &error);
            }
            Err(error) => return Err(AppError::from(error)),
        }
    }
    Ok((out, warnings))
}

async fn list_cluster_with_warnings<T>(
    client: ListClient,
) -> Result<(Vec<T>, Vec<String>), AppError>
where
    T: Clone
        + std::fmt::Debug
        + serde::de::DeserializeOwned
        + k8s_openapi::Metadata<Ty = ObjectMeta>
        + kube::Resource<DynamicType = (), Scope = ClusterResourceScope>
        + Send
        + Sync
        + 'static,
{
    let api: Api<T> = Api::all(client.client().clone());
    match client.list_objects(&api, &list_params()).await {
        Ok(rows) => Ok((rows.items, Vec::new())),
        Err(error) if is_optional_topology_list_error(&error) => {
            let mut warnings = Vec::new();
            push_topology_list_warning::<T>(&mut warnings, None, &error);
            Ok((Vec::new(), warnings))
        }
        Err(error) => Err(AppError::from(error)),
    }
}

pub(super) fn cluster_scoped_input_visible_in_scope(
    input: &TopologyInputResource,
    namespaces: &[String],
) -> bool {
    namespaces.is_empty()
        || input.summary.git_ops_owner.is_some()
        || input.summary.helm_release.is_some()
        || input.owner.is_some()
}

pub(super) async fn collect_topology_inputs(
    client: ListClient,
    cluster_context: &str,
    namespaces: &[String],
    custom_resource_kinds: impl Future<Output = Result<Vec<DiscoveredResourceKind>, AppError>>,
    custom_resource_kinds_are_present: bool,
) -> Result<TopologyInputCollection, AppError> {
    let (mut workload_inputs, mut support_inputs, mut custom_inputs, index) = futures_util::try_join!(
        collect_workload_topology_inputs(client.clone(), cluster_context, namespaces),
        collect_support_topology_inputs(client.clone(), cluster_context, namespaces),
        collect_custom_topology_inputs(
            client.clone(),
            cluster_context,
            namespaces,
            custom_resource_kinds,
            custom_resource_kinds_are_present,
        ),
        read_flux_ownership_index(client.client().clone(), namespaces),
    )?;

    workload_inputs
        .resources
        .reserve_exact(support_inputs.resources.len() + custom_inputs.resources.len());
    workload_inputs
        .resources
        .append(&mut support_inputs.resources);
    workload_inputs
        .resources
        .append(&mut custom_inputs.resources);
    workload_inputs
        .warnings
        .append(&mut support_inputs.warnings);
    workload_inputs.warnings.append(&mut custom_inputs.warnings);
    workload_inputs.resources =
        topology_inputs_with_flux_ownership(workload_inputs.resources, &index, namespaces);
    Ok(workload_inputs)
}

pub fn topology_inputs_with_flux_ownership(
    mut resources: Vec<TopologyInputResource>,
    index: &FluxOwnershipIndex,
    namespaces: &[String],
) -> Vec<TopologyInputResource> {
    for input in &mut resources {
        enrich_resource_summaries_with_flux_inventory(
            std::slice::from_mut(&mut input.summary),
            index,
        );
    }
    resources.retain(|input| {
        input.summary.kind != "StorageClass"
            || cluster_scoped_input_visible_in_scope(input, namespaces)
    });
    resources
}

async fn collect_workload_topology_inputs(
    client: ListClient,
    cluster_context: &str,
    namespaces: &[String],
) -> Result<TopologyInputCollection, AppError> {
    let (
        (deployments, mut deployment_warnings),
        (daemonsets, mut daemonset_warnings),
        (replicasets, mut replicaset_warnings),
        (statefulsets, mut statefulset_warnings),
        (cronjobs, mut cronjob_warnings),
        (jobs, mut job_warnings),
        (services, mut service_warnings),
        (pods, mut pod_warnings),
    ) = futures_util::try_join!(
        list_namespaced_with_warnings::<Deployment>(client.clone(), namespaces),
        list_namespaced_with_warnings::<DaemonSet>(client.clone(), namespaces),
        list_namespaced_with_warnings::<ReplicaSet>(client.clone(), namespaces),
        list_namespaced_with_warnings::<StatefulSet>(client.clone(), namespaces),
        list_namespaced_with_warnings::<CronJob>(client.clone(), namespaces),
        list_namespaced_with_warnings::<Job>(client.clone(), namespaces),
        list_namespaced_with_warnings::<Service>(client.clone(), namespaces),
        list_namespaced_with_warnings::<Pod>(client, namespaces),
    )?;

    let mut inputs = Vec::with_capacity(
        deployments.len()
            + daemonsets.len()
            + replicasets.len()
            + statefulsets.len()
            + cronjobs.len()
            + jobs.len()
            + pods.len()
            + services.len(),
    );
    let mut warnings = Vec::new();
    warnings.append(&mut deployment_warnings);
    warnings.append(&mut daemonset_warnings);
    warnings.append(&mut replicaset_warnings);
    warnings.append(&mut statefulset_warnings);
    warnings.append(&mut cronjob_warnings);
    warnings.append(&mut job_warnings);
    warnings.append(&mut pod_warnings);
    warnings.append(&mut service_warnings);

    let now = Utc::now();
    let mut builder = InputBuilder::new(cluster_context, now);
    for mut deployment in deployments {
        let mut input = builder.workload(&mut deployment, |deployment| {
            deployment.spec.template.spec.as_ref()
        });
        attach_deployment_revision(&mut input, &deployment.metadata);
        inputs.push(input);
    }
    for mut daemonset in daemonsets {
        inputs.push(builder.workload(&mut daemonset, |daemonset| {
            daemonset.spec.template.spec.as_ref()
        }));
    }
    for mut replicaset in replicasets {
        let mut input = builder.workload(&mut replicaset, |replicaset| {
            replicaset.spec.template.as_ref()?.spec.as_ref()
        });
        attach_deployment_revision(&mut input, &replicaset.metadata);
        inputs.push(input);
    }
    for mut statefulset in statefulsets {
        inputs.push(builder.workload(&mut statefulset, |statefulset| {
            statefulset.spec.template.spec.as_ref()
        }));
    }
    for mut cronjob in cronjobs {
        inputs.push(builder.workload(&mut cronjob, |cronjob| {
            let job_spec = cronjob.spec.job_template.spec.as_ref()?;
            job_spec.template.spec.as_ref()
        }));
    }
    for mut job in jobs {
        inputs.push(builder.workload(&mut job, |job| job.spec.as_ref()?.template.spec.as_ref()));
    }

    let first_pod = inputs.len();
    inputs.par_extend(pod_inputs(cluster_context, pods, now, |builder, pod| {
        builder.pod(pod)
    }));
    references::services(&mut inputs[first_pod..], &services);
    inputs.extend(builtin_inputs(cluster_context, &services, now));

    Ok(TopologyInputCollection {
        resources: inputs,
        warnings,
    })
}

async fn collect_support_topology_inputs(
    client: ListClient,
    cluster_context: &str,
    namespaces: &[String],
) -> Result<TopologyInputCollection, AppError> {
    let (
        (pvcs, mut pvc_warnings),
        (ingresses, mut ingress_warnings),
        (configmaps, mut configmap_warnings),
        (secrets, mut secret_warnings),
        (storageclasses, mut storageclass_warnings),
    ) = futures_util::try_join!(
        list_namespaced_with_warnings::<PersistentVolumeClaim>(client.clone(), namespaces),
        list_namespaced_with_warnings::<Ingress>(client.clone(), namespaces),
        list_namespaced_metadata_with_warnings::<ConfigMap>(client.clone(), namespaces),
        list_namespaced_metadata_with_warnings::<Secret>(client.clone(), namespaces),
        list_cluster_with_warnings::<StorageClass>(client),
    )?;

    let mut inputs = Vec::with_capacity(
        pvcs.len() + ingresses.len() + configmaps.len() + secrets.len() + storageclasses.len(),
    );
    let mut warnings = Vec::new();
    warnings.append(&mut pvc_warnings);
    warnings.append(&mut ingress_warnings);
    warnings.append(&mut configmap_warnings);
    warnings.append(&mut secret_warnings);
    warnings.append(&mut storageclass_warnings);

    let now = Utc::now();
    inputs.extend(builtin_inputs(cluster_context, &pvcs, now));
    inputs.extend(builtin_inputs(cluster_context, &ingresses, now));
    inputs.extend(metadata_inputs(cluster_context, configmaps, now));
    inputs.extend(metadata_inputs(cluster_context, secrets, now));
    inputs.extend(builtin_inputs(cluster_context, &storageclasses, now));

    Ok(TopologyInputCollection {
        resources: inputs,
        warnings,
    })
}

async fn collect_custom_topology_inputs(
    client: ListClient,
    cluster_context: &str,
    namespaces: &[String],
    custom_resource_kinds: impl Future<Output = Result<Vec<DiscoveredResourceKind>, AppError>>,
    custom_resource_kinds_are_present: bool,
) -> Result<TopologyInputCollection, AppError> {
    let dynamic_client = client.clone();
    let definition_client = client;
    let dynamic = async {
        let mut warnings = Vec::new();
        let kinds = match custom_resource_kinds.await {
            Ok(kinds) => kinds,
            Err(error) => {
                warnings.push(format!("Custom resources unavailable: {}", error.message));
                return Ok((Vec::new(), warnings));
            }
        };
        let rows = list_dynamic_topology_inputs(
            dynamic_client,
            cluster_context,
            namespaces,
            &mut warnings,
            kinds,
            custom_resource_kinds_are_present,
        )
        .await?;
        Ok::<_, AppError>((rows, warnings))
    };
    let definitions = async {
        let mut warnings = Vec::new();
        let rows = list_crd_definition_inputs(
            definition_client,
            cluster_context,
            namespaces,
            &mut warnings,
        )
        .await?;
        Ok::<_, AppError>((rows, warnings))
    };
    let ((mut resources, mut warnings), (mut crds, mut crd_warnings)) =
        futures_util::try_join!(dynamic, definitions)?;
    resources.append(&mut crds);
    warnings.append(&mut crd_warnings);
    Ok(TopologyInputCollection {
        resources,
        warnings,
    })
}

/// One Pod as [`InputBuilder::pod`] builds it, for tests and benchmarks.
#[cfg(any(test, feature = "bench-support"))]
pub fn pod_input(cluster_context: &str, pod: Pod, now: DateTime<Utc>) -> TopologyInputResource {
    InputBuilder::new(cluster_context, now).pod(pod)
}

/// Hints stay in the returned graph, so they keep no spare capacity.
fn sorted_hints(hints: impl Iterator<Item = String>) -> Vec<String> {
    let mut hints: Vec<String> = hints.collect();
    hints.sort();
    hints.dedup();
    hints.shrink_to_fit();
    hints
}

pub(super) async fn collect_network_topology_inputs(
    client: ListClient,
    cluster_context: &str,
    namespaces: &[String],
) -> Result<NetworkTopologyInputs, AppError> {
    let (
        (pods, mut pod_warnings),
        (services, mut service_warnings),
        (ingresses, mut ingress_warnings),
        (endpoint_slices, mut endpoint_slice_warnings),
    ) = futures_util::try_join!(
        list_namespaced_with_warnings::<Pod>(client.clone(), namespaces),
        list_namespaced_with_warnings::<Service>(client.clone(), namespaces),
        list_namespaced_with_warnings::<Ingress>(client.clone(), namespaces),
        list_namespaced_with_warnings::<EndpointSlice>(client, namespaces),
    )?;

    let mut warnings = Vec::new();
    warnings.append(&mut pod_warnings);
    warnings.append(&mut service_warnings);
    warnings.append(&mut ingress_warnings);
    warnings.append(&mut endpoint_slice_warnings);
    Ok(network_topology_inputs_from_objects_at(
        cluster_context,
        pods,
        services,
        ingresses,
        endpoint_slices,
        warnings,
        Utc::now(),
    ))
}

pub(crate) fn network_topology_inputs_from_objects_at(
    cluster_context: &str,
    pods: Vec<Pod>,
    services: Vec<Service>,
    ingresses: Vec<Ingress>,
    endpoint_slices: Vec<EndpointSlice>,
    warnings: Vec<String>,
    now: DateTime<Utc>,
) -> NetworkTopologyInputs {
    let mut resources =
        Vec::with_capacity(pods.len() + services.len() + ingresses.len() + endpoint_slices.len());
    let mut service_flows = Vec::with_capacity(services.len());
    let mut ingress_backends = Vec::new();
    let mut endpoint_slice_flows = Vec::with_capacity(endpoint_slices.len());

    let mut builder = InputBuilder::new(cluster_context, now);
    resources.par_extend(pod_inputs(
        cluster_context,
        pods,
        now,
        |builder, mut pod| builder.pod_with_ports(&mut pod),
    ));
    for service in services {
        let (input, flow) = builder.service(service);
        resources.push(input);
        service_flows.push(flow);
    }
    for ingress in ingresses {
        let namespace = ingress.metadata.namespace.clone().unwrap_or_default();
        let ingress_name = ingress.metadata.name.clone().unwrap_or_default();
        if let Some(spec) = &ingress.spec {
            if let Some(default_backend) = &spec.default_backend
                && let Some(service_name) = backend_service_name(default_backend)
            {
                ingress_backends.push(NetworkIngressBackend {
                    namespace: namespace.clone(),
                    ingress_name: ingress_name.clone(),
                    service_name,
                });
            }
            for rule in spec.rules.iter().flatten() {
                let Some(http) = &rule.http else {
                    continue;
                };
                for path in &http.paths {
                    if let Some(service_name) = backend_service_name(&path.backend) {
                        ingress_backends.push(NetworkIngressBackend {
                            namespace: namespace.clone(),
                            ingress_name: ingress_name.clone(),
                            service_name,
                        });
                    }
                }
            }
        }
        resources.push(builtin_input(cluster_context, &ingress, now));
    }
    for slice in endpoint_slices {
        let (input, flow) = builder.endpoint_slice(slice);
        resources.push(input);
        endpoint_slice_flows.push(flow);
    }

    NetworkTopologyInputs {
        resources,
        services: service_flows,
        ingress_backends,
        endpoint_slices: endpoint_slice_flows,
        warnings,
    }
}

#[cfg(feature = "bench-support")]
pub fn network_topology_from_objects_at(
    cluster_context: &str,
    pods: Vec<Pod>,
    services: Vec<Service>,
    ingresses: Vec<Ingress>,
    endpoint_slices: Vec<EndpointSlice>,
    warnings: Vec<String>,
    now: DateTime<Utc>,
) -> crate::models::ResourceTopology {
    super::topology_network::build_network_flow_topology(network_topology_inputs_from_objects_at(
        cluster_context,
        pods,
        services,
        ingresses,
        endpoint_slices,
        warnings,
        now,
    ))
}

fn backend_service_name(
    backend: &k8s_openapi::api::networking::v1::IngressBackend,
) -> Option<String> {
    backend.service.as_ref().map(|service| service.name.clone())
}

fn port_hint(name: Option<&str>, port: i32) -> String {
    match name {
        Some(name) if !name.is_empty() => format!("{name}:{port}"),
        _ => port.to_string(),
    }
}
