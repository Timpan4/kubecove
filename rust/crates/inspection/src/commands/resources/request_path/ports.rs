//! Resolves route ports to Service ports, and Service ports to container ports.

use k8s_openapi::api::core::v1::{Container, Pod, Service, ServicePort};
use k8s_openapi::apimachinery::pkg::util::intstr::IntOrString;
use std::fmt;

/// The Service port that a route names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in super::super) enum BackendPort {
    Name(String),
    Number(i32),
}

impl fmt::Display for BackendPort {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Name(name) => formatter.write_str(name),
            Self::Number(number) => write!(formatter, "{number}"),
        }
    }
}

/// What a Service declares for the port that a route names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum PortMatch<'a> {
    /// The position in `spec.ports`.
    Tcp(usize),
    /// Declared, but only for this other protocol.
    OtherProtocol(&'a str),
    Missing,
}

/// The Service port of an HTTP or gRPC route. Those need TCP, and a Service can
/// list one port number for both TCP and UDP.
pub(in super::super) fn find_service_port<'a>(
    service: &'a Service,
    wanted: &BackendPort,
) -> PortMatch<'a> {
    let ports = service.spec.iter().flat_map(|spec| spec.ports.iter());
    let mut other = PortMatch::Missing;
    for (index, port) in ports.flatten().enumerate() {
        let named = match wanted {
            BackendPort::Name(name) => port.name.as_ref() == Some(name),
            BackendPort::Number(number) => port.port == *number,
        };
        if !named {
            continue;
        }
        match protocol(port.protocol.as_ref()) {
            "TCP" => return PortMatch::Tcp(index),
            protocol => other = PortMatch::OtherProtocol(protocol),
        }
    }
    other
}

/// Where a Service port lands on one Pod.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum PodPort {
    Declared(i32),
    /// A numeric target that no container declares. Declaring ports is optional.
    Undeclared(i32),
    /// A named target that no container of the Pod declares.
    NameMissing,
}

pub(super) fn protocol(protocol: Option<&String>) -> &str {
    protocol.map_or("TCP", String::as_str)
}

pub(super) fn target(port: &ServicePort) -> IntOrString {
    port.target_port
        .clone()
        .unwrap_or(IntOrString::Int(port.port))
}

pub(super) fn target_text(port: &ServicePort) -> String {
    match target(port) {
        IntOrString::Int(number) => number.to_string(),
        IntOrString::String(name) => name,
    }
}

/// Matches as the endpoint controllers do: name or number, and protocol, over the
/// regular containers and then the sidecar init containers.
pub(super) fn resolve_on_pod(port: &ServicePort, pod: &Pod) -> PodPort {
    let wanted_protocol = protocol(port.protocol.as_ref());
    let mut declared = serving_containers(pod)
        .flat_map(|container| container.ports.iter().flatten())
        .filter(|declared| protocol(declared.protocol.as_ref()) == wanted_protocol);
    match target(port) {
        IntOrString::Int(number) => {
            if declared.any(|declared| declared.container_port == number) {
                PodPort::Declared(number)
            } else {
                PodPort::Undeclared(number)
            }
        }
        IntOrString::String(name) => declared
            .find(|declared| declared.name.as_ref() == Some(&name))
            .map_or(PodPort::NameMissing, |declared| {
                PodPort::Declared(declared.container_port)
            }),
    }
}

fn serving_containers(pod: &Pod) -> impl Iterator<Item = &Container> {
    pod.spec.iter().flat_map(|spec| {
        let sidecars = spec
            .init_containers
            .iter()
            .flatten()
            .filter(|container| container.restart_policy.as_deref() == Some("Always"));
        spec.containers.iter().chain(sidecars)
    })
}
