//! Backend references resolved to live Services, ports, endpoints and grants.

use super::super::request_path::{
    BackendPort, ObservedEndpoints, PortMatch, find_service_port, is_external_name,
};
use super::GATEWAY_GROUP;
use super::lookup::{Lookup, ObjectRead, failure_state, has_more, kube_failure_text, target};
use super::spec::{BackendRef, GrantSpec, ObjectKey};
use super::status::{row, state_text, verdict};
use crate::commands::MAX_LIST_CONCURRENCY;
use crate::commands::helpers::list_params;
use crate::models::{
    AppError, GatewayBackend, GatewayEndpointState, GatewayGrantState, GatewayObjectState,
    GatewayPortState, GatewayTarget, GatewayTone, GatewayVerdict,
};
use k8s_openapi::api::core::v1::{Service, ServicePort, ServiceSpec};
use k8s_openapi::api::discovery::v1::EndpointSlice;
use kube::api::Api;
use kubecove_kube::commands::list_projection::bounded_join_all;
use std::collections::{BTreeMap, BTreeSet};

/// Each distinct backend costs two or three requests.
const BACKEND_LIMIT: usize = 64;
const GRANT_TARGETS: usize = 3;

struct Backend {
    read: ObjectRead,
    service: Option<Service>,
    slices: Slices,
}

enum Slices {
    /// Nothing to list, or no Service to list them for.
    NotListed,
    Failed(GatewayObjectState, String),
    Listed(Vec<EndpointSlice>, bool),
}

enum Grants {
    NotInstalled,
    Failed(GatewayObjectState, String),
    Listed(Vec<(GrantSpec, GatewayTarget)>, bool),
}

/// Everything read for the backends of one route.
pub(super) struct Backends {
    route_kind: String,
    route_namespace: String,
    backends: BTreeMap<ObjectKey, Backend>,
    /// Grants by backend namespace, for namespaces other than the route's.
    grants: BTreeMap<String, Grants>,
}

impl Backends {
    pub async fn read(
        lookup: &Lookup,
        route_kind: &str,
        route_namespace: &str,
        keys: BTreeSet<ObjectKey>,
    ) -> Self {
        // Grants are read only for the backends that are.
        let keys: Vec<_> = keys.into_iter().take(BACKEND_LIMIT).collect();
        let foreign: BTreeSet<_> = keys
            .iter()
            .map(|key| key.namespace.clone())
            .filter(|namespace| namespace != route_namespace)
            .collect();
        let (backends, grants) = futures_util::future::join(
            bounded_join_all(
                keys.into_iter()
                    .map(|key| async move { (key.clone(), read_backend(lookup, &key).await) }),
                MAX_LIST_CONCURRENCY,
            ),
            bounded_join_all(
                foreign.into_iter().map(|namespace| async move {
                    let grants = read_grants(lookup, &namespace).await;
                    (namespace, grants)
                }),
                MAX_LIST_CONCURRENCY,
            ),
        )
        .await;
        Self {
            route_kind: route_kind.to_owned(),
            route_namespace: route_namespace.to_owned(),
            backends: backends.into_iter().collect(),
            grants: grants.into_iter().collect(),
        }
    }

    pub fn resolve(&self, reference: &BackendRef, mirror: bool) -> GatewayBackend {
        let key = reference.key(&self.route_namespace);
        let unread = Backend {
            read: ObjectRead::unread(GatewayObjectState::NotRead),
            service: None,
            slices: Slices::NotListed,
        };
        let backend = self.backends.get(&key).unwrap_or(&unread);
        let (grant, grant_text, grant_targets) = self.grant(&key);
        let (port_state, port, port_text) = service_port(backend.service.as_ref(), reference.port);
        let (endpoints, ready_endpoints, endpoint_text) = backend.endpoints(&key, port);
        let port_text = match reference.port {
            Some(port) => format!("{port} · {port_text}"),
            None => port_text,
        };
        let partial = matches!(backend.slices, Slices::Listed(_, true));

        let mut rows = vec![
            row(
                &key.kind,
                state_text(backend.read.state, backend.read.message.as_deref()),
            ),
            row("Port", port_text),
            row("Endpoints", endpoint_text),
        ];
        if grant != GatewayGrantState::NotRequired {
            rows.push(row("ReferenceGrant", grant_text));
        }
        if !mirror {
            rows.push(row("Weight", reference.weight.unwrap_or(1).to_string()));
        }
        let mut next = backend.read.next.clone();
        next.extend(grant_targets);

        GatewayBackend {
            mirror,
            object: backend.read.describe(&key),
            port: reference.port,
            weight: (!mirror).then(|| reference.weight.unwrap_or(1)),
            port_state,
            endpoints,
            ready_endpoints,
            grant,
            verdict: backend_verdict(
                &key,
                backend.read.state,
                port_state,
                endpoints,
                &ready_text(ready_endpoints, partial),
                grant,
            ),
            rows,
            next,
        }
    }

    /// Whether a grant covers `key`, the text for it, and the grants to open
    /// when none does.
    fn grant(&self, key: &ObjectKey) -> (GatewayGrantState, String, Vec<GatewayTarget>) {
        if key.namespace == self.route_namespace {
            return (GatewayGrantState::NotRequired, String::new(), Vec::new());
        }
        match self.grants.get(&key.namespace) {
            Some(Grants::Listed(grants, partial)) => {
                let allowing = grants
                    .iter()
                    .find(|(grant, _)| grant.allows(&self.route_kind, &self.route_namespace, key));
                if let Some((_, grant)) = allowing {
                    return (
                        GatewayGrantState::Granted,
                        format!("Granted by {}", grant.name),
                        Vec::new(),
                    );
                }
                if *partial {
                    return (
                        GatewayGrantState::Unknown,
                        "Unknown. Only part of the grants were read".into(),
                        Vec::new(),
                    );
                }
                (
                    GatewayGrantState::NotGranted,
                    format!(
                        "Not granted. No grant in {} allows {} from {}",
                        key.namespace, self.route_kind, self.route_namespace
                    ),
                    grants
                        .iter()
                        .take(GRANT_TARGETS)
                        .map(|(_, target)| target.clone())
                        .collect(),
                )
            }
            Some(Grants::NotInstalled) => (
                GatewayGrantState::NotGranted,
                "Not granted. ReferenceGrant is not installed".into(),
                Vec::new(),
            ),
            Some(Grants::Failed(state, message)) => (
                GatewayGrantState::Unknown,
                format!("Unknown. {}", state_text(*state, Some(message))),
                Vec::new(),
            ),
            None => (
                GatewayGrantState::Unknown,
                "Unknown. Not checked".into(),
                Vec::new(),
            ),
        }
    }
}

impl Backend {
    fn endpoints(
        &self,
        key: &ObjectKey,
        port: Option<&ServicePort>,
    ) -> (GatewayEndpointState, u32, String) {
        if self.service.as_ref().is_some_and(is_external_name) {
            return (
                GatewayEndpointState::Unknown,
                0,
                "Not checked. An ExternalName Service has no EndpointSlices".into(),
            );
        }
        match &self.slices {
            Slices::NotListed => (GatewayEndpointState::Unknown, 0, "Not checked".into()),
            Slices::Failed(GatewayObjectState::Denied, _) => (
                GatewayEndpointState::Denied,
                0,
                "Permission denied for EndpointSlices".into(),
            ),
            Slices::Failed(_, message) => (
                GatewayEndpointState::Unknown,
                0,
                kube_failure_text(Some(message)),
            ),
            Slices::Listed(slices, partial) => {
                let (Some(service), Some(port)) = (&self.service, port) else {
                    return (GatewayEndpointState::Unknown, 0, "Not checked".into());
                };
                let observed = ObservedEndpoints::new(
                    slices,
                    &key.namespace,
                    &key.name,
                    service.metadata.uid.as_deref(),
                );
                let ready = u32::try_from(observed.ready_for_port(port)).unwrap_or(u32::MAX);
                match (ready, partial) {
                    (0, true) => (
                        GatewayEndpointState::Unknown,
                        0,
                        "Unknown. Only part of the EndpointSlices were read".into(),
                    ),
                    (0, false) => (
                        GatewayEndpointState::NoneReady,
                        0,
                        "None ready for this port".into(),
                    ),
                    (ready, partial) => (
                        GatewayEndpointState::Ready,
                        ready,
                        format!("{} for this port", ready_text(ready, *partial)),
                    ),
                }
            }
        }
    }
}

/// A count from one page of `EndpointSlices` is only a minimum.
fn ready_text(ready: u32, partial: bool) -> String {
    format!("{}{ready} ready", if partial { "At least " } else { "" })
}

/// The port state, the Service port when a route can use it, and the text for both.
fn service_port(
    service: Option<&Service>,
    port: Option<i64>,
) -> (GatewayPortState, Option<&ServicePort>, String) {
    let Some(service) = service else {
        return (GatewayPortState::Unknown, None, "Not checked".into());
    };
    let Some(port) = port else {
        return (
            GatewayPortState::Unspecified,
            None,
            "Not set. A Service backend needs a port".into(),
        );
    };
    let found = i32::try_from(port).map_or(PortMatch::Missing, |port| {
        find_service_port(service, &BackendPort::Number(port))
    });
    match found {
        PortMatch::Tcp(index) => (
            GatewayPortState::Exists,
            service
                .spec
                .as_ref()
                .and_then(|spec| spec.ports.as_ref()?.get(index)),
            "Exposed by the Service".into(),
        ),
        PortMatch::OtherProtocol(protocol) => (
            GatewayPortState::Missing,
            None,
            format!("Exposed for {protocol}, not for TCP. This route needs TCP"),
        ),
        PortMatch::Missing => (
            GatewayPortState::Missing,
            None,
            "Not exposed by the Service".into(),
        ),
    }
}

fn backend_verdict(
    key: &ObjectKey,
    state: GatewayObjectState,
    port: GatewayPortState,
    endpoints: GatewayEndpointState,
    ready: &str,
    grant: GatewayGrantState,
) -> GatewayVerdict {
    use GatewayTone::{Error, Neutral, Success, Warning};
    let kind = &key.kind;
    match state {
        GatewayObjectState::Missing => return verdict(Error, format!("{kind} not found")),
        _ if grant == GatewayGrantState::NotGranted => {
            return verdict(Error, "Cross-namespace reference not granted");
        }
        GatewayObjectState::Denied => {
            return verdict(Warning, format!("{kind} unknown: permission denied"));
        }
        GatewayObjectState::Failed => return verdict(Warning, format!("{kind} unknown")),
        GatewayObjectState::Unsupported | GatewayObjectState::NotRead => {
            return verdict(Neutral, format!("{kind} not checked"));
        }
        GatewayObjectState::Found => {}
    }
    match port {
        GatewayPortState::Missing => return verdict(Error, "Port not exposed"),
        GatewayPortState::Unspecified => return verdict(Error, "Port not set"),
        GatewayPortState::Exists | GatewayPortState::Unknown => {}
    }
    if grant == GatewayGrantState::Unknown {
        return verdict(Warning, "ReferenceGrant unknown");
    }
    match endpoints {
        GatewayEndpointState::Ready => verdict(Success, format!("{ready} endpoints")),
        GatewayEndpointState::NoneReady => verdict(Error, "No ready endpoints"),
        GatewayEndpointState::Denied => verdict(Warning, "Endpoints unknown: permission denied"),
        GatewayEndpointState::Unknown => verdict(Warning, "Endpoints unknown"),
    }
}

async fn read_backend(lookup: &Lookup, key: &ObjectKey) -> Backend {
    let mut read = lookup.object(key).await;
    let mut service = None;
    if key.group.is_empty()
        && let Some(object) = &read.object
    {
        match super::decoded::<ServiceSpec>(&object.data, "spec") {
            Ok(spec) => {
                service = Some(Service {
                    metadata: object.metadata.clone(),
                    spec: Some(spec),
                    status: None,
                });
            }
            Err(error) => {
                read.state = GatewayObjectState::Failed;
                read.message = Some(error.message);
            }
        }
    }
    let slices = if service.is_some() {
        read_slices(lookup, key).await
    } else {
        Slices::NotListed
    };
    Backend {
        read,
        service,
        slices,
    }
}

async fn read_slices(lookup: &Lookup, key: &ObjectKey) -> Slices {
    let api: Api<EndpointSlice> = Api::namespaced(lookup.client.clone(), &key.namespace);
    let params = list_params()
        .labels(&format!("kubernetes.io/service-name={}", key.name))
        .limit(super::lookup::PAGE_LIMIT);
    match api.list(&params).await.map_err(AppError::from) {
        Ok(list) => {
            let partial = has_more(list.metadata.continue_.as_deref());
            Slices::Listed(list.items, partial)
        }
        Err(error) => Slices::Failed(failure_state(&error), error.message),
    }
}

async fn read_grants(lookup: &Lookup, namespace: &str) -> Grants {
    let Some(kind) = lookup.gateway_kind("ReferenceGrant") else {
        return match &lookup.undiscovered {
            Some(message) => Grants::Failed(GatewayObjectState::Failed, message.clone()),
            None => Grants::NotInstalled,
        };
    };
    debug_assert_eq!(kind.group, GATEWAY_GROUP);
    if let Err(error) = crate::commands::helpers::validate_namespace(Some(namespace)) {
        return Grants::Failed(GatewayObjectState::Failed, error.message);
    }
    let (objects, mut partial) = match lookup.page(kind, Some(namespace)).await {
        Ok(page) => page,
        Err(error) => return Grants::Failed(failure_state(&error), error.message),
    };
    let mut grants = Vec::new();
    for object in objects {
        let Ok(spec) = super::decoded::<GrantSpec>(&object.data, "spec") else {
            // An unreadable grant could be the one that allows the reference.
            partial = true;
            continue;
        };
        let name = object.metadata.name.as_deref().unwrap_or_default();
        let target = target(kind, Some(namespace), name, object.metadata.uid.clone());
        grants.push((spec, target));
    }
    Grants::Listed(grants, partial)
}
