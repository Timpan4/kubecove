//! Health of the Argo CD and Flux controllers in one context. It reads
//! workloads, Pods, API discovery and access reviews, and reports each read
//! that was denied instead of treating it as absence.

mod apis;
mod catalog;
mod workloads;

use crate::commands::helpers::validate_namespace;
use crate::commands::{BackendCancellationRegistry, ClusterAccess, FiniteRead, diagnostic_field};
use crate::models::{
    AppError, AppErrorKind, GitOpsAbsentController, GitOpsController, GitOpsControllerHealth,
    GitOpsControllerInstance, GitOpsControllerState, GitOpsProvider, GitOpsProviderHealth,
    GitOpsProviderState, GitOpsReadGap, GitOpsReadOutcome,
};
use crate::runtime::State;
use apis::ProviderApis;
use k8s_openapi::api::apps::v1::{Deployment, ReplicaSet, StatefulSet};
use k8s_openapi::api::core::v1::Pod;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::{ListMeta, ObjectMeta};
use kube::{
    Client, Resource,
    api::{Api, ListParams},
    core::{NamespaceResourceScope, Selector},
};
use kubecove_kube::commands::list_projection::bounded_join_all;
use serde::de::DeserializeOwned;
use std::collections::{BTreeMap, BTreeSet};
use workloads::{Pods, Workload};

/// Requests in flight per group of reads.
const MAX_LIST_CONCURRENCY: usize = 8;
/// Pods, and `ReplicaSets`, read per controller. A controller runs a few replicas.
const POD_LIMIT: u32 = 100;

/// `namespaces` are searched, with each provider's usual namespace, only when
/// the user may not list workloads in every namespace.
pub async fn get_gitops_controller_health(
    cluster_context: String,
    namespaces: Vec<String>,
    kubeconfig_env_var: Option<String>,
    request_id: Option<String>,
    cancel_scope: Option<String>,
    cancellations: State<'_, BackendCancellationRegistry>,
) -> Result<GitOpsControllerHealth, AppError> {
    for namespace in &namespaces {
        validate_namespace(Some(namespace))?;
    }
    FiniteRead::new("get_gitops_controller_health")
        .label("context", &cluster_context)
        .cancellable(&cancellations, cancel_scope, request_id)
        .run(
            Box::pin(async move {
                let client = ClusterAccess::resolve(kubeconfig_env_var.as_deref())?
                    .read_client(&cluster_context)
                    .await?;
                controller_health(&client, cluster_context, namespaces).await
            }),
            |health| {
                let controllers = health
                    .providers
                    .iter()
                    .flat_map(|provider| &provider.instances)
                    .map(|instance| instance.controllers.len())
                    .sum::<usize>();
                vec![diagnostic_field("controllers", controllers)]
            },
        )
        .await
}

pub(super) async fn controller_health(
    client: &Client,
    cluster_context: String,
    namespaces: Vec<String>,
) -> Result<GitOpsControllerHealth, AppError> {
    let requested: BTreeSet<String> = namespaces.iter().cloned().collect();
    let namespaces = searched_namespaces(namespaces);
    let (discovered, deployments, stateful_sets) = futures_util::join!(
        apis::served_kinds(client, MAX_LIST_CONCURRENCY),
        list_workloads::<Deployment>(client, &namespaces, "deployments.apps"),
        list_workloads::<StatefulSet>(client, &namespaces, "statefulsets.apps"),
    );
    let (deployments, stateful_sets) = (deployments?, stateful_sets?);
    let discovered = match discovered {
        // Nothing answered, so the read failed. A partial answer stays a partial answer.
        Err(error) if !deployments.answered() && !stateful_sets.answered() => return Err(error),
        Err(error) if error.kind == AppErrorKind::Cancelled => return Err(error),
        discovered => discovered.ok(),
    };
    let found = Found::new(deployments, stateful_sets);
    let pods = read_pods(client, &found.workloads).await?;
    let mut providers = Vec::new();
    for provider in catalog::PROVIDERS {
        let kinds = catalog::known_kinds(provider);
        let apis = apis::provider_apis(discovered.as_ref(), &kinds);
        let mut gaps = found.gaps(provider, &requested);
        gaps.extend(pod_gaps(provider, &found.workloads, &pods));
        gaps.extend(apis::read_gaps(client, &kinds, &apis.served, MAX_LIST_CONCURRENCY).await);
        providers.push(provider_health(provider, &found, &pods, apis, gaps));
    }
    Ok(GitOpsControllerHealth {
        cluster: cluster_context,
        providers,
    })
}

/// The version each Flux controller runs, by component. A controller without a readable version is
/// `None`, and one that could not be found is absent.
pub(crate) async fn flux_versions(
    client: &Client,
) -> Result<Vec<(&'static str, Option<String>)>, AppError> {
    let namespaces = searched_namespaces(Vec::new());
    let deployments = list_workloads::<Deployment>(client, &namespaces, "deployments.apps").await?;
    let mut versions: Vec<_> = deployments
        .rows
        .iter()
        .filter_map(|workload| {
            let (provider, component) = workload.component()?;
            (provider == GitOpsProvider::Flux)
                .then(|| (component, workload.controller(component, None).version))
        })
        .collect();
    versions.sort_unstable();
    versions.dedup();
    Ok(versions)
}

/// Every distinct namespace, because a skipped one could hold the only readable controller.
fn searched_namespaces(requested: Vec<String>) -> Vec<String> {
    let mut namespaces: Vec<String> = catalog::PROVIDERS
        .map(|provider| catalog::usual_namespace(provider).to_owned())
        .to_vec();
    for namespace in requested {
        if !namespaces.contains(&namespace) {
            namespaces.push(namespace);
        }
    }
    namespaces
}

fn outcome(error: &AppError) -> GitOpsReadOutcome {
    if error.kind == AppErrorKind::Forbidden {
        GitOpsReadOutcome::Denied
    } else {
        GitOpsReadOutcome::Failed
    }
}

/// One workload kind's rows, and where they were read.
struct WorkloadList {
    rows: Vec<Workload>,
    cluster_wide: bool,
    /// Namespaces that answered after the cluster-wide list was denied.
    namespaces: BTreeSet<String>,
    gaps: Vec<GitOpsReadGap>,
}

impl WorkloadList {
    fn answered(&self) -> bool {
        self.cluster_wide
            || self
                .gaps
                .iter()
                .any(|gap| gap.outcome == GitOpsReadOutcome::Denied)
    }

    fn covers(&self, namespace: &str) -> bool {
        self.cluster_wide || self.namespaces.contains(namespace)
    }
}

async fn list_in<K>(client: &Client, namespace: Option<&str>) -> Result<Vec<Workload>, AppError>
where
    K: Resource<Scope = NamespaceResourceScope> + Clone + DeserializeOwned + std::fmt::Debug,
    K::DynamicType: Default,
    Workload: From<K>,
{
    let api: Api<K> = match namespace {
        Some(namespace) => Api::namespaced(client.clone(), namespace),
        None => Api::all(client.clone()),
    };
    let [first, second] = catalog::selectors().map(|labels| ListParams::default().labels(&labels));
    let (first, second) = futures_util::try_join!(api.list(&first), api.list(&second))?;
    Ok(first
        .items
        .into_iter()
        .chain(second.items)
        .map(Workload::from)
        .collect())
}

/// Lists one workload kind in every namespace, or in `namespaces` when that is
/// denied. Only cancellation is an error; other failures become gaps.
async fn list_workloads<K>(
    client: &Client,
    namespaces: &[String],
    resource: &str,
) -> Result<WorkloadList, AppError>
where
    K: Resource<Scope = NamespaceResourceScope> + Clone + DeserializeOwned + std::fmt::Debug,
    K::DynamicType: Default,
    Workload: From<K>,
{
    let gap = |namespace: Option<&String>, error: &AppError| GitOpsReadGap {
        permission: format!("list {resource}"),
        namespace: namespace.cloned(),
        outcome: outcome(error),
    };
    let mut list = WorkloadList {
        rows: Vec::new(),
        cluster_wide: false,
        namespaces: BTreeSet::new(),
        gaps: Vec::new(),
    };
    match list_in::<K>(client, None).await {
        Ok(rows) => {
            list.rows = rows;
            list.cluster_wide = true;
            return Ok(list);
        }
        Err(error) if error.kind == AppErrorKind::Cancelled => return Err(error),
        Err(error) => {
            list.gaps.push(gap(None, &error));
            if error.kind != AppErrorKind::Forbidden {
                return Ok(list);
            }
        }
    }
    let reads: Vec<_> = namespaces
        .iter()
        .map(|namespace| list_in::<K>(client, Some(namespace)))
        .collect();
    for (namespace, read) in namespaces
        .iter()
        .zip(bounded_join_all(reads, MAX_LIST_CONCURRENCY).await)
    {
        match read {
            Ok(rows) => {
                list.rows.extend(rows);
                list.namespaces.insert(namespace.clone());
            }
            Err(error) if error.kind == AppErrorKind::Cancelled => return Err(error),
            Err(error) => list.gaps.push(gap(Some(namespace), &error)),
        }
    }
    Ok(list)
}

/// The recognized controllers of both providers, each once.
struct Found {
    workloads: Vec<(GitOpsProvider, &'static str, Workload)>,
    deployments: WorkloadList,
    stateful_sets: WorkloadList,
}

impl Found {
    fn new(mut deployments: WorkloadList, mut stateful_sets: WorkloadList) -> Self {
        let mut seen = BTreeSet::new();
        let workloads = std::mem::take(&mut deployments.rows)
            .into_iter()
            .chain(std::mem::take(&mut stateful_sets.rows))
            .filter_map(|workload| {
                let (provider, component) = workload.component()?;
                let (kind, namespace, name) = workload.identity();
                seen.insert((kind, namespace.to_owned(), name.to_owned()))
                    .then_some((provider, component, workload))
            })
            .collect();
        Self {
            workloads,
            deployments,
            stateful_sets,
        }
    }

    /// Flux runs Deployments only.
    fn lists(&self, provider: GitOpsProvider) -> Vec<&WorkloadList> {
        match provider {
            GitOpsProvider::Argo => vec![&self.deployments, &self.stateful_sets],
            GitOpsProvider::Flux => vec![&self.deployments],
        }
    }

    fn cluster_wide(&self, provider: GitOpsProvider) -> bool {
        self.lists(provider).iter().all(|list| list.cluster_wide)
    }

    fn covers(&self, provider: GitOpsProvider, namespace: &str) -> bool {
        self.lists(provider)
            .iter()
            .all(|list| list.covers(namespace))
    }

    /// The workload lists that failed. The other provider's usual namespace counts only when it
    /// was requested or holds a controller of this provider.
    fn gaps(&self, provider: GitOpsProvider, requested: &BTreeSet<String>) -> Vec<GitOpsReadGap> {
        let other = catalog::PROVIDERS
            .into_iter()
            .find(|candidate| *candidate != provider)
            .map(catalog::usual_namespace)
            .filter(|namespace| {
                !requested.contains(*namespace)
                    && !self.workloads.iter().any(|(owner, _, workload)| {
                        *owner == provider && workload.namespace() == *namespace
                    })
            });
        self.lists(provider)
            .into_iter()
            .flat_map(|list| &list.gaps)
            .filter(|gap| gap.namespace.is_none() || gap.namespace.as_deref() != other)
            .cloned()
            .collect()
    }
}

/// A controller's Pods, or the read that kept them out.
type PodRead = Result<Pods, GitOpsReadGap>;

/// Reads each controller's own Pods, in the order of `workloads`.
async fn read_pods(
    client: &Client,
    workloads: &[(GitOpsProvider, &'static str, Workload)],
) -> Result<Vec<PodRead>, AppError> {
    // Collected, because a closure held across the await makes the command's future not `Send`.
    let reads: Vec<_> = workloads
        .iter()
        .map(|(.., workload)| owned_pods(client, workload))
        .collect();
    bounded_join_all(reads, MAX_LIST_CONCURRENCY)
        .await
        .into_iter()
        .collect()
}

/// Reads the Pods `workload` controls. Its selector only narrows the list: another
/// workload's Pods can carry the same labels, so the owner UID decides.
async fn owned_pods(client: &Client, workload: &Workload) -> Result<PodRead, AppError> {
    let unread = |permission: &str, outcome| {
        Ok(Err(GitOpsReadGap {
            permission: permission.to_owned(),
            namespace: Some(workload.namespace().to_owned()),
            outcome,
        }))
    };
    // An empty selector would match every Pod in the namespace.
    let selector = Selector::try_from(workload.selector.clone())
        .ok()
        .filter(|selector| !selector.selects_all());
    let (Some(selector), Some(uid)) = (selector, workload.metadata.uid.clone()) else {
        return unread("list pods", GitOpsReadOutcome::Failed);
    };
    let params = ListParams::default()
        .labels_from(&selector)
        .limit(POD_LIMIT);
    let mut owners = vec![uid];
    let mut partial = false;
    // A Deployment controls its Pods through ReplicaSets.
    if workload.identity().0 == "Deployment" {
        let sets: Api<ReplicaSet> = Api::namespaced(client.clone(), workload.namespace());
        match sets.list_metadata(&params).await.map_err(AppError::from) {
            Ok(list) => {
                partial = has_more(&list.metadata);
                owners = list
                    .items
                    .into_iter()
                    .filter(|set| controlled_by(&set.metadata, &owners))
                    .filter_map(|set| set.metadata.uid)
                    .collect();
            }
            Err(error) if error.kind == AppErrorKind::Cancelled => return Err(error),
            Err(error) => return unread("list replicasets.apps", outcome(&error)),
        }
    }
    let pods: Api<Pod> = Api::namespaced(client.clone(), workload.namespace());
    match pods.list(&params).await.map_err(AppError::from) {
        Ok(list) => Ok(Ok(Pods {
            partial: partial || has_more(&list.metadata),
            items: list
                .items
                .into_iter()
                .filter(|pod| controlled_by(&pod.metadata, &owners))
                .collect(),
        })),
        Err(error) if error.kind == AppErrorKind::Cancelled => Err(error),
        Err(error) => unread("list pods", outcome(&error)),
    }
}

fn has_more(list: &ListMeta) -> bool {
    list.continue_
        .as_deref()
        .is_some_and(|token| !token.is_empty())
}

fn controlled_by(object: &ObjectMeta, owners: &[String]) -> bool {
    object
        .owner_references
        .iter()
        .flatten()
        .any(|owner| owner.controller == Some(true) && owners.contains(&owner.uid))
}

fn pod_gaps(
    provider: GitOpsProvider,
    workloads: &[(GitOpsProvider, &'static str, Workload)],
    pods: &[PodRead],
) -> Vec<GitOpsReadGap> {
    let mut gaps: Vec<GitOpsReadGap> = Vec::new();
    for ((owner, ..), pods) in workloads.iter().zip(pods) {
        let Err(gap) = pods else { continue };
        if *owner == provider && !gaps.contains(gap) {
            gaps.push(gap.clone());
        }
    }
    gaps
}

fn instances(
    provider: GitOpsProvider,
    found: &Found,
    pods: &[PodRead],
    apis: &ProviderApis,
) -> Vec<GitOpsControllerInstance> {
    let order = catalog::components(provider);
    let served: Vec<&str> = apis.served.iter().map(|api| api.kind.as_str()).collect();
    let mut groups: BTreeMap<(String, Option<String>), Vec<GitOpsController>> = BTreeMap::new();
    for ((owner, component, workload), pods) in found.workloads.iter().zip(pods) {
        if *owner != provider {
            continue;
        }
        let instance = workload.label(catalog::INSTANCE).map(str::to_owned);
        groups
            .entry((workload.namespace().to_owned(), instance))
            .or_default()
            .push(workload.controller(component, pods.as_ref().ok()));
    }
    groups
        .into_iter()
        .map(|((namespace, instance), mut controllers)| {
            controllers.sort_by_cached_key(|controller| {
                let position = order.iter().position(|name| *name == controller.component);
                (position, controller.name.clone())
            });
            let has = |component: &str| {
                controllers
                    .iter()
                    .any(|controller| controller.component == component)
            };
            let complete = found.covers(provider, &namespace);
            let absent = order
                .iter()
                .filter(|component| complete && !has(component))
                .map(|component| GitOpsAbsentController {
                    component: (*component).to_owned(),
                    expected: catalog::expected(provider, component, &served),
                })
                .collect();
            let core = provider == GitOpsProvider::Argo
                && complete
                && has("application-controller")
                && has("repo-server")
                && !has("server")
                && !has("dex-server");
            GitOpsControllerInstance {
                namespace,
                instance,
                core,
                complete,
                controllers,
                absent,
            }
        })
        .collect()
}

fn provider_health(
    provider: GitOpsProvider,
    found: &Found,
    pods: &[PodRead],
    apis: ProviderApis,
    read_gaps: Vec<GitOpsReadGap>,
) -> GitOpsProviderHealth {
    let instances = instances(provider, found, pods, &apis);
    let (state, detail) = assess(provider, &instances, &apis, found.cluster_wide(provider));
    GitOpsProviderHealth {
        provider,
        state,
        detail,
        instances,
        served_apis: apis.served,
        missing_kinds: apis.missing,
        unknown_kinds: apis.unknown,
        read_gaps,
    }
}

fn assess(
    provider: GitOpsProvider,
    instances: &[GitOpsControllerInstance],
    apis: &ProviderApis,
    cluster_wide: bool,
) -> (GitOpsProviderState, String) {
    let name = catalog::label(provider);
    if instances.is_empty() {
        return if !cluster_wide {
            (
                GitOpsProviderState::Unreadable,
                format!(
                    "No {name} controller was found where reads are allowed. It may be unreadable or run in another cluster."
                ),
            )
        } else if !apis.served.is_empty() {
            (
                GitOpsProviderState::NotFound,
                format!(
                    "{name} CRDs are served, but no controller was found. It may run in another cluster."
                ),
            )
        } else if !apis.unknown.is_empty() {
            (
                GitOpsProviderState::Unreadable,
                format!("No {name} controller was found, and API discovery did not answer."),
            )
        } else {
            (
                GitOpsProviderState::NotInstalled,
                format!("No {name} controllers or CRDs were found in this cluster."),
            )
        };
    }
    let served: Vec<&str> = apis.served.iter().map(|api| api.kind.as_str()).collect();
    let mut degraded = Vec::new();
    let mut incomplete = Vec::new();
    let mut optional_stopped = false;
    for instance in instances {
        let place = &instance.namespace;
        for controller in &instance.controllers {
            let component = &controller.component;
            match controller.state {
                GitOpsControllerState::Ready => {}
                GitOpsControllerState::Degraded => {
                    degraded.push(format!("{component} in {place} is degraded."));
                }
                GitOpsControllerState::ScaledToZero => {
                    if catalog::expected(provider, component, &served) {
                        incomplete.push(format!("{component} in {place} is scaled to zero."));
                    } else {
                        optional_stopped = true;
                    }
                }
                GitOpsControllerState::Unknown => {
                    incomplete.push(format!("{component} in {place} has no current status."));
                }
            }
        }
        for absent in instance.absent.iter().filter(|absent| absent.expected) {
            incomplete.push(format!("{} was not found in {place}.", absent.component));
        }
        if !instance.complete {
            incomplete.push(format!("Some controllers in {place} may be unreadable."));
        }
    }
    let state = if !degraded.is_empty() {
        GitOpsProviderState::Degraded
    } else if !incomplete.is_empty() {
        GitOpsProviderState::Incomplete
    } else {
        GitOpsProviderState::Ready
    };
    let mut sentences = degraded;
    sentences.append(&mut incomplete);
    if sentences.is_empty() {
        let ready = if optional_stopped {
            "All required controllers are ready."
        } else {
            "Every controller found is ready."
        };
        sentences.push(ready.to_owned());
    }
    if !cluster_wide {
        sentences.push("Other namespaces could not be read.".to_owned());
    }
    (state, sentences.join(" "))
}

#[cfg(test)]
mod tests;
