//! Observed endpoint state of one Service, from its `EndpointSlices`.

use super::ports::protocol;
use k8s_openapi::api::core::v1::ServicePort;
use k8s_openapi::api::discovery::v1::{Endpoint, EndpointPort, EndpointSlice};
use std::collections::{BTreeMap, BTreeSet};

/// Shared with the Gateway API backends, so both count the same endpoints.
pub(in super::super) struct ObservedEndpoints<'a> {
    namespace: &'a str,
    pub slices: Vec<&'a EndpointSlice>,
    /// Slices that belong to an earlier Service with the same name.
    pub foreign_slices: usize,
    pub unowned_slices: usize,
    pub endpoints: Vec<ObservedEndpoint<'a>>,
}

/// One target. A dual-stack Pod has an endpoint in several slices.
#[derive(Debug, Clone, Default)]
pub(in super::super) struct ObservedEndpoint<'a> {
    /// Set only for a target that is a Pod of this namespace.
    pub pod_uid: Option<&'a str>,
    pub ready: bool,
    pub serving: bool,
    pub terminating: bool,
}

impl<'a> ObservedEndpoints<'a> {
    pub fn new(
        slices: &'a [EndpointSlice],
        namespace: &'a str,
        service_name: &str,
        service_uid: Option<&str>,
    ) -> Self {
        let mut observed = Self {
            namespace,
            slices: Vec::new(),
            foreign_slices: 0,
            unowned_slices: 0,
            endpoints: Vec::new(),
        };
        let mut targets: BTreeMap<String, ObservedEndpoint<'a>> = BTreeMap::new();
        for slice in slices {
            let labelled = slice
                .metadata
                .labels
                .as_ref()
                .and_then(|labels| labels.get("kubernetes.io/service-name"))
                .is_some_and(|name| name == service_name);
            if !labelled {
                continue;
            }
            let mut owners = slice
                .metadata
                .owner_references
                .iter()
                .flatten()
                .filter(|owner| owner.api_version == "v1" && owner.kind == "Service")
                .peekable();
            if owners.peek().is_none() {
                observed.unowned_slices += 1;
            } else if !owners.any(|owner| Some(owner.uid.as_str()) == service_uid) {
                observed.foreign_slices += 1;
                continue;
            }
            observed.slices.push(slice);
            for endpoint in slice.endpoints.iter().flatten() {
                let (key, state) = observe(endpoint, namespace);
                let target = targets.entry(key).or_insert_with(|| ObservedEndpoint {
                    pod_uid: state.pod_uid,
                    ..ObservedEndpoint::default()
                });
                target.ready |= state.ready;
                target.serving |= state.serving;
                target.terminating |= state.terminating;
            }
        }
        observed.endpoints = targets.into_values().collect();
        observed
    }

    pub fn count(&self, state: impl Fn(&ObservedEndpoint<'_>) -> bool) -> usize {
        self.endpoints.iter().filter(|item| state(item)).count()
    }

    /// Port numbers that slices with endpoints publish for a Service port.
    pub fn published_ports(&self, port: &ServicePort) -> BTreeSet<i32> {
        self.slices
            .iter()
            .filter(|slice| slice.endpoints.iter().flatten().next().is_some())
            .flat_map(|slice| slice.ports.iter().flatten())
            .filter(|published| publishes(published, port))
            .filter_map(|published| published.port)
            .collect()
    }

    /// Ready Pods, by UID, that the endpoint controller publishes on another number than
    /// `expected` gives, grouped by the expected and the published number.
    pub fn ready_on_another_port(
        &self,
        port: &ServicePort,
        expected: impl Fn(&str) -> Option<i32>,
    ) -> BTreeMap<(i32, i32), BTreeSet<&'a str>> {
        let mut found: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
        for &slice in self.slices.iter().filter(|slice| from_selector(slice)) {
            let number = slice
                .ports
                .iter()
                .flatten()
                .find(|published| publishes(published, port))
                .and_then(|published| published.port);
            let Some(number) = number else { continue };
            for endpoint in slice.endpoints.iter().flatten() {
                let (_, state) = observe(endpoint, self.namespace);
                let Some(uid) = state.pod_uid.filter(|_| state.ready) else {
                    continue;
                };
                if let Some(expected) = expected(uid).filter(|expected| *expected != number) {
                    found.entry((expected, number)).or_default().insert(uid);
                }
            }
        }
        found
    }

    /// The first slice that names a Pod whose UID passes `wanted`.
    pub fn slice_with_pod(&self, wanted: impl Fn(&str) -> bool) -> Option<&'a EndpointSlice> {
        self.slices.iter().copied().find(|slice| {
            let mut endpoints = slice.endpoints.iter().flatten();
            endpoints.any(|endpoint| {
                let (_, state) = observe(endpoint, self.namespace);
                state.pod_uid.is_some_and(&wanted)
            })
        })
    }

    /// The first slice of the endpoint controller that publishes a port on this number.
    pub fn slice_on_port(&self, port: &ServicePort, number: i32) -> Option<&'a EndpointSlice> {
        self.slices.iter().copied().find(|slice| {
            let mut ports = slice.ports.iter().flatten();
            from_selector(slice)
                && ports
                    .any(|published| publishes(published, port) && published.port == Some(number))
        })
    }

    /// Ready targets in the slices that publish a Service port.
    pub fn ready_for_port(&self, port: &ServicePort) -> usize {
        self.for_port(port, |state| state.ready)
    }

    /// Whether a Service port has a target that kube-proxy uses while it has no ready one.
    pub fn draining_for_port(&self, port: &ServicePort) -> bool {
        self.for_port(port, |state| state.serving && state.terminating) > 0
    }

    fn for_port(&self, port: &ServicePort, state: impl Fn(&ObservedEndpoint<'_>) -> bool) -> usize {
        self.slices
            .iter()
            .filter(|slice| {
                let mut ports = slice.ports.iter().flatten();
                ports.any(|published| publishes(published, port))
            })
            .flat_map(|slice| slice.endpoints.iter().flatten())
            .map(|endpoint| observe(endpoint, self.namespace))
            .filter(|(_, observed)| state(observed))
            .map(|(key, _)| key)
            .collect::<BTreeSet<_>>()
            .len()
    }
}

/// Whether the endpoint controller wrote this slice from the Service's selector. Another
/// writer names itself in the label and chooses its own ports. Foreign owners are already out.
fn from_selector(slice: &EndpointSlice) -> bool {
    let manager = slice
        .metadata
        .labels
        .as_ref()
        .and_then(|labels| labels.get("endpointslice.kubernetes.io/managed-by"));
    let owned = slice
        .metadata
        .owner_references
        .iter()
        .flatten()
        .any(|owner| owner.api_version == "v1" && owner.kind == "Service");
    owned && manager.is_none_or(|manager| manager == "endpointslice-controller.k8s.io")
}

/// A slice names its ports after the Service's ports. Like kube-proxy, this skips an
/// entry without a port number.
fn publishes(published: &EndpointPort, port: &ServicePort) -> bool {
    published.port.is_some_and(|number| number != 0)
        && published.name.as_deref().unwrap_or_default() == port.name.as_deref().unwrap_or_default()
        && protocol(published.protocol.as_ref()) == protocol(port.protocol.as_ref())
}

/// Unset conditions follow the API: ready means ready, serving follows ready,
/// and terminating means not terminating.
fn observe<'a>(endpoint: &'a Endpoint, namespace: &str) -> (String, ObservedEndpoint<'a>) {
    let conditions = endpoint.conditions.as_ref();
    let ready = conditions.and_then(|state| state.ready).unwrap_or(true);
    let pod = endpoint.target_ref.as_ref().filter(|target| {
        target.kind.as_deref() == Some("Pod")
            && target
                .namespace
                .as_deref()
                .is_none_or(|target| target == namespace)
    });
    let pod_uid = pod.and_then(|pod| pod.uid.as_deref());
    let key = match (pod_uid, pod.and_then(|pod| pod.name.as_deref())) {
        (Some(uid), _) => format!("uid:{uid}"),
        (None, Some(name)) => format!("name:{name}"),
        (None, None) => format!("address:{}", endpoint.addresses.join(",")),
    };
    (
        key,
        ObservedEndpoint {
            pod_uid,
            ready,
            serving: conditions.and_then(|state| state.serving).unwrap_or(ready),
            terminating: conditions
                .and_then(|state| state.terminating)
                .unwrap_or(false),
        },
    )
}
