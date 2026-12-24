//! Follows a request from an Ingress or Service to Pods, read-only.
//! It reads configuration and observed endpoint state and never probes the path.

mod endpoints;
mod evaluate;
mod outdated_port;
mod pod_state;
mod ports;
mod related;
#[cfg(test)]
mod tests;

pub(super) use self::endpoints::ObservedEndpoints;
pub(super) use self::evaluate::is_external_name;
use self::evaluate::{
    Evaluation, Evidence, Listing, Nearest, clear_summary, evaluate, matched_labels,
};
pub(super) use self::ports::{BackendPort, PortMatch, find_service_port};
use crate::commands::helpers::{validate_namespace, validate_path_segment};
use crate::commands::{BackendCancellationRegistry, ClusterAccess, FiniteRead, diagnostic_field};
use crate::models::{
    AppError, AppErrorKind, PathFinding, PathFindingCode, PathFindingSeverity, RequestPath,
    RequestRoute, ServicePath,
};
use crate::runtime::State;
use chrono::{SecondsFormat, Utc};
use futures_util::{StreamExt, stream};
use k8s_openapi::NamespaceResourceScope;
use k8s_openapi::api::{
    core::v1::{Pod, Service},
    networking::v1::{Ingress, IngressBackend, NetworkPolicy},
};
use kube::{Api, Client, api::ListParams, core::ObjectMeta};
use std::collections::BTreeSet;

const MAX_PODS: u32 = 100;
const MAX_SLICES: u32 = 100;
const MAX_POLICIES: u32 = 200;
const MAX_NEAREST_CANDIDATES: u32 = 200;
const MAX_ROUTES: usize = 50;
const MAX_SERVICES: usize = 10;
const SERVICE_CONCURRENCY: usize = 4;

pub async fn get_request_path(
    cluster_context: String,
    kind: String,
    name: String,
    namespace: String,
    uid: Option<String>,
    kubeconfig_env_var: Option<String>,
    request_id: Option<String>,
    cancel_scope: Option<String>,
    cancellations: State<'_, BackendCancellationRegistry>,
) -> Result<RequestPath, AppError> {
    if cluster_context.trim().is_empty() {
        return Err(validation("A context is required to follow a request"));
    }
    validate_namespace(Some(&namespace))?;
    validate_path_segment(&name, "resource name")?;
    FiniteRead::new("get_request_path")
        .label("context", &cluster_context)
        .label("kind", &kind)
        .label("namespace", &namespace)
        .label("name", &name)
        .cancellable(&cancellations, cancel_scope, request_id)
        .run(
            Box::pin(async move {
                let client = ClusterAccess::resolve(kubeconfig_env_var.as_deref())?
                    .read_client(&cluster_context)
                    .await?;
                match kind.as_str() {
                    "Service" => {
                        service_request_path(client, cluster_context, namespace, name, uid).await
                    }
                    "Ingress" => {
                        ingress_request_path(client, cluster_context, namespace, name, uid).await
                    }
                    _ => Err(validation("Only a Service or an Ingress can be followed")),
                }
            }),
            |path| vec![diagnostic_field("services", path.services.len())],
        )
        .await
}

fn read_at() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn validation(message: &str) -> AppError {
    AppError::new(message, AppErrorKind::Validation)
}

/// A replaced object keeps its name, so the opened UID must still match.
fn check_uid(metadata: &ObjectMeta, expected: Option<&str>) -> Result<(), AppError> {
    match (expected, metadata.uid.as_deref()) {
        (Some(expected), current) if current != Some(expected) => Err(AppError::new(
            "This object was replaced after it was opened. Open it again to follow the new one.",
            AppErrorKind::NotFound,
        )),
        _ => Ok(()),
    }
}

async fn service_request_path(
    client: Client,
    cluster_context: String,
    namespace: String,
    name: String,
    uid: Option<String>,
) -> Result<RequestPath, AppError> {
    let service = Api::<Service>::namespaced(client.clone(), &namespace)
        .get(&name)
        .await
        .map_err(AppError::from)?;
    check_uid(&service.metadata, uid.as_deref())?;
    let policies = list(&client, &namespace, &limited(MAX_POLICIES)).await;
    let evaluation = follow_service(&client, &namespace, &service, None, &policies).await;
    Ok(RequestPath {
        cluster_context,
        kind: "Service".to_owned(),
        namespace,
        name,
        uid: service.metadata.uid,
        read_at: read_at(),
        routes: Vec::new(),
        omitted_routes: 0,
        services: vec![evaluation.path],
        omitted_services: 0,
    })
}

async fn ingress_request_path(
    client: Client,
    cluster_context: String,
    namespace: String,
    name: String,
    uid: Option<String>,
) -> Result<RequestPath, AppError> {
    let ingress = Api::<Ingress>::namespaced(client.clone(), &namespace)
        .get(&name)
        .await
        .map_err(AppError::from)?;
    check_uid(&ingress.metadata, uid.as_deref())?;
    let mut routes = ingress_routes(&ingress);
    let omitted_routes = routes.len().saturating_sub(MAX_ROUTES);
    routes.truncate(MAX_ROUTES);

    let backends: Vec<_> = routes
        .iter()
        .filter_map(|route| route.backend.as_ref().ok().cloned())
        .collect();
    let followed = follow_service_backends(&client, &namespace, &backends).await;
    let mut findings = followed.findings.into_iter();
    let routes = routes
        .into_iter()
        .map(|route| match route.backend {
            Ok(backend) => {
                let finding = findings.next().flatten();
                let name = &backend.service;
                let external_name = followed
                    .services
                    .iter()
                    .any(|path| path.service.name == *name && path.service_type == "ExternalName");
                RequestRoute {
                    label: route.label,
                    backend: backend.label(),
                    service: Some(name.clone()),
                    clear: finding
                        .is_none()
                        .then(|| clear_summary(&namespace, name, external_name)),
                    finding,
                }
            }
            Err(message) => RequestRoute {
                label: route.label,
                backend: "Not a Service".to_owned(),
                service: None,
                finding: Some(PathFinding {
                    code: PathFindingCode::BackendUnsupported,
                    severity: PathFindingSeverity::Unverified,
                    message,
                    next: None,
                }),
                clear: None,
            },
        })
        .collect();
    Ok(RequestPath {
        cluster_context,
        kind: "Ingress".to_owned(),
        namespace,
        name,
        uid: ingress.metadata.uid,
        read_at: read_at(),
        routes,
        omitted_routes,
        services: followed.services,
        omitted_services: followed.omitted_services,
    })
}

struct IngressRoute {
    label: String,
    /// The Service backend, or why there is none to follow.
    backend: Result<ServiceBackend, String>,
}

fn ingress_routes(ingress: &Ingress) -> Vec<IngressRoute> {
    let Some(spec) = &ingress.spec else {
        return Vec::new();
    };
    let default_backend = || match &spec.default_backend {
        Some(backend) => service_backend(backend),
        None => {
            Err("No backend is declared. The Ingress controller decides how it answers.".to_owned())
        }
    };
    let mut routes = Vec::new();
    for rule in spec.rules.iter().flatten() {
        let host = rule
            .host
            .as_deref()
            .filter(|host| !host.is_empty())
            .unwrap_or("*");
        let Some(http) = &rule.http else {
            routes.push(IngressRoute {
                label: format!("{host} (default backend)"),
                backend: default_backend(),
            });
            continue;
        };
        for path in &http.paths {
            routes.push(IngressRoute {
                label: format!(
                    "{host}{} ({})",
                    path.path.as_deref().unwrap_or("/"),
                    path.path_type
                ),
                backend: service_backend(&path.backend),
            });
        }
    }
    if spec.default_backend.is_some() {
        routes.push(IngressRoute {
            label: "Default backend".to_owned(),
            backend: default_backend(),
        });
    }
    routes
}

fn service_backend(backend: &IngressBackend) -> Result<ServiceBackend, String> {
    if let Some(service) = &backend.service {
        let port = service.port.as_ref().and_then(|port| {
            let name = port.name.clone().filter(|name| !name.is_empty());
            name.map(BackendPort::Name)
                .or_else(|| port.number.map(BackendPort::Number))
        });
        return Ok(ServiceBackend {
            service: service.name.clone(),
            port,
        });
    }
    Err(match &backend.resource {
        Some(resource) => format!(
            "This backend is {}/{}, not a Service. KubeCove does not follow it.",
            resource.kind, resource.name
        ),
        None => "This path declares no backend.".to_owned(),
    })
}

/// A Service and port that a route names, whichever routing API declared it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ServiceBackend {
    pub service: String,
    pub port: Option<BackendPort>,
}

impl ServiceBackend {
    fn label(&self) -> String {
        match &self.port {
            Some(port) => format!("Service {} port {port}", self.service),
            None => format!("Service {}, no port", self.service),
        }
    }
}

pub(super) struct FollowedBackends {
    /// The first break of each backend, in the order given.
    pub findings: Vec<Option<PathFinding>>,
    pub services: Vec<ServicePath>,
    pub omitted_services: usize,
}

/// Follows route backends in one namespace. Each Service is read once.
pub(super) async fn follow_service_backends(
    client: &Client,
    namespace: &str,
    backends: &[ServiceBackend],
) -> FollowedBackends {
    // Owned names keep the stream below free of borrowed closure arguments.
    let mut names: Vec<String> = Vec::new();
    for backend in backends {
        if !names.contains(&backend.service) {
            names.push(backend.service.clone());
        }
    }
    let omitted_services = names.len().saturating_sub(MAX_SERVICES);
    names.truncate(MAX_SERVICES);
    if names.is_empty() {
        return FollowedBackends {
            findings: Vec::new(),
            services: Vec::new(),
            omitted_services,
        };
    }

    let policies = list(client, namespace, &limited(MAX_POLICIES)).await;
    let api: Api<Service> = Api::namespaced(client.clone(), namespace);
    let followed: Vec<(String, FollowedService)> = stream::iter(names)
        .map(|name| {
            let (api, policies) = (&api, &policies);
            async move {
                let service = match api.get_opt(&name).await {
                    Ok(Some(service)) => service,
                    Ok(None) => return (name, FollowedService::Missing),
                    Err(error) => {
                        return (name, FollowedService::Unreadable(unreadable_reason(&error)));
                    }
                };
                let routed_ports = backends
                    .iter()
                    .filter(|backend| backend.service == name)
                    .filter_map(|backend| {
                        match find_service_port(&service, backend.port.as_ref()?) {
                            PortMatch::Tcp(index) => Some(index),
                            PortMatch::OtherProtocol(_) | PortMatch::Missing => None,
                        }
                    })
                    .collect();
                let evaluation =
                    follow_service(client, namespace, &service, Some(&routed_ports), policies)
                        .await;
                (
                    name,
                    FollowedService::Found(Box::new(service), Box::new(evaluation)),
                )
            }
        })
        .buffered(SERVICE_CONCURRENCY)
        .collect()
        .await;

    let findings = backends
        .iter()
        .map(|backend| {
            let followed = followed.iter().find(|(name, _)| *name == backend.service);
            backend_finding(namespace, backend, followed.map(|(_, service)| service))
        })
        .collect();
    let services = followed
        .into_iter()
        .filter_map(|(_, service)| match service {
            FollowedService::Found(_, evaluation) => Some(evaluation.path),
            _ => None,
        })
        .collect();
    FollowedBackends {
        findings,
        services,
        omitted_services,
    }
}

enum FollowedService {
    Found(Box<Service>, Box<Evaluation>),
    Missing,
    Unreadable(String),
}

fn backend_finding(
    namespace: &str,
    backend: &ServiceBackend,
    followed: Option<&FollowedService>,
) -> Option<PathFinding> {
    let name = &backend.service;
    let finding = |code, severity, message, next| {
        Some(PathFinding {
            code,
            severity,
            message,
            next,
        })
    };
    let (service, evaluation) = match followed {
        Some(FollowedService::Found(service, evaluation)) => (service, evaluation),
        Some(FollowedService::Missing) => {
            return finding(
                PathFindingCode::BackendServiceMissing,
                PathFindingSeverity::Break,
                format!("Service {name} does not exist in namespace {namespace}."),
                None,
            );
        }
        Some(FollowedService::Unreadable(reason)) => {
            return finding(
                PathFindingCode::ReadIncomplete,
                PathFindingSeverity::Unverified,
                format!("Service {name} could not be read: {reason}. This route is unverified."),
                None,
            );
        }
        None => {
            return finding(
                PathFindingCode::ReadIncomplete,
                PathFindingSeverity::Unverified,
                format!("Service {name} was not followed. Only the first {MAX_SERVICES} are."),
                None,
            );
        }
    };
    let port = backend
        .port
        .as_ref()
        .map(|port| (port, find_service_port(service, port)));
    let index = match port {
        Some((_, PortMatch::Tcp(index))) => Some(index),
        _ => None,
    };
    // An ExternalName Service may declare no ports, and controllers differ on its use.
    if index.is_none() && !is_external_name(service) {
        let message = match port {
            Some((port, PortMatch::OtherProtocol(protocol))) => format!(
                "Service {name} declares port {port} for {protocol}, not for TCP. This route needs TCP."
            ),
            Some((port, _)) => format!("Service {name} declares no port {port}."),
            None => format!("This backend names no port of Service {name}."),
        };
        return finding(
            PathFindingCode::BackendPortMissing,
            PathFindingSeverity::Break,
            message,
            Some(evaluation.path.service.clone()),
        );
    }
    evaluation.route_finding(index)
}

async fn follow_service(
    client: &Client,
    namespace: &str,
    service: &Service,
    routed_ports: Option<&BTreeSet<usize>>,
    policies: &Listing<NetworkPolicy>,
) -> Evaluation {
    let (pods, slices) = if is_external_name(service) {
        (Listing::NotRead, Listing::NotRead)
    } else {
        let slice_params = limited(MAX_SLICES).labels(&format!(
            "kubernetes.io/service-name={}",
            service.metadata.name.as_deref().unwrap_or_default()
        ));
        tokio::join!(
            selected_pods(client, namespace, service),
            list(client, namespace, &slice_params)
        )
    };
    let nearest = match &pods {
        // Only a complete empty list proves that the selector matches nothing.
        Listing::Read {
            items,
            truncated: false,
        } if items.is_empty() => nearest_pod(client, namespace, service).await,
        _ => None,
    };
    let evidence = Evidence {
        namespace,
        service,
        pods,
        slices,
        policies,
        nearest,
    };
    let mut evaluation = evaluate(&evidence, routed_ports);
    evaluation.path.related = related::related(client, &evidence, &evaluation.path.findings).await;
    evaluation
}

async fn selected_pods(client: &Client, namespace: &str, service: &Service) -> Listing<Pod> {
    let selector = evaluate::selector(service);
    if selector.is_empty() {
        return Listing::NotRead;
    }
    let labels: Vec<_> = selector
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect();
    list(
        client,
        namespace,
        &limited(MAX_PODS).labels(&labels.join(",")),
    )
    .await
}

/// The Pod that shares the most labels with a selector that matches none.
/// Best effort: only its labels are read, and a failure leaves it out.
async fn nearest_pod(client: &Client, namespace: &str, service: &Service) -> Option<Nearest> {
    let selector = evaluate::selector(service);
    if selector.is_empty() {
        return None;
    }
    let api: Api<Pod> = Api::namespaced(client.clone(), namespace);
    let pods = api
        .list_metadata(&limited(MAX_NEAREST_CANDIDATES))
        .await
        .ok()?;
    let nearest = pods
        .items
        .iter()
        .map(|pod| (matched_labels(selector, &pod.metadata), &pod.metadata))
        // A Pod that matches it all appeared after the selector's own read, so nothing differs.
        .filter(|(matched, _)| (1..selector.len()).contains(matched))
        .max_by(|(a, pod_a), (b, pod_b)| a.cmp(b).then_with(|| pod_b.name.cmp(&pod_a.name)))?
        .1;
    let labels = nearest.labels.as_ref();
    let differences: Vec<_> = selector
        .iter()
        .filter_map(
            |(key, wanted)| match labels.and_then(|labels| labels.get(key)) {
                Some(value) if value == wanted => None,
                Some(value) => Some(format!("{key} is {value}, not {wanted}")),
                None => Some(format!("{key} is not set, not {wanted}")),
            },
        )
        .collect();
    let mut object = evaluate::object("v1", "Pod", namespace, nearest);
    object.detail = Some(differences.join(", "));
    let more = pods.metadata.continue_.as_deref();
    Some(Nearest {
        pod: object,
        metadata: nearest.clone(),
        only_first: more
            .is_some_and(|token| !token.is_empty())
            .then_some(pods.items.len()),
    })
}

fn limited(limit: u32) -> ListParams {
    ListParams::default().limit(limit)
}

/// One bounded list. A refusal stays local to its part of the path.
async fn list<K>(client: &Client, namespace: &str, params: &ListParams) -> Listing<K>
where
    K: kube::Resource<DynamicType = (), Scope = NamespaceResourceScope>
        + Clone
        + std::fmt::Debug
        + serde::de::DeserializeOwned,
{
    let api: Api<K> = Api::namespaced(client.clone(), namespace);
    match api.list(params).await {
        Ok(page) => Listing::Read {
            truncated: page
                .metadata
                .continue_
                .is_some_and(|token| !token.is_empty()),
            items: page.items,
        },
        Err(error) => Listing::Unreadable(unreadable_reason(&error)),
    }
}

fn unreadable_reason(error: &kube::Error) -> String {
    match error {
        kube::Error::Api(status) if status.code == 403 => "permission denied".to_owned(),
        kube::Error::Api(status) => format!("read failed with HTTP {}", status.code),
        _ => "read failed".to_owned(),
    }
}
