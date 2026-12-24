//! Where each Service port lands on the Pods and in the `EndpointSlices`.

use super::super::endpoints::ObservedEndpoints;
use super::super::outdated_port::outdated_port;
use super::super::ports::{PodPort, protocol, resolve_on_pod, target_text};
use super::{Builder, Code, DRAINING, Severity, count, finding, slice_object};
use k8s_openapi::api::core::v1::{Pod, ServicePort};
use std::collections::BTreeMap;
use std::fmt::Write as _;

/// A declaration informs only: a container can listen on a port that it does not declare.
const NOT_CHECKED: &str = "KubeCove did not check what the containers listen on.";

impl Builder<'_> {
    pub(super) fn port(
        &mut self,
        index: usize,
        port: &ServicePort,
        endpoints: Option<&ObservedEndpoints>,
    ) {
        let target = target_text(port);
        let mut resolved: BTreeMap<PodPort, Vec<&Pod>> = BTreeMap::new();
        for pod in &self.active_pods {
            resolved
                .entry(resolve_on_pod(port, pod))
                .or_default()
                .push(pod);
        }
        let label = match port.name.as_deref().filter(|name| !name.is_empty()) {
            Some(name) => format!("Port {name}"),
            None => format!("Port {}", port.port),
        };
        let mut value = format!(
            "{}/{} to targetPort {target}",
            port.port,
            protocol(port.protocol.as_ref())
        );
        let per_pod: Vec<_> = resolved
            .iter()
            .map(|(result, pods)| {
                let pods = count(pods.len(), "Pod");
                match result {
                    PodPort::Declared(number) => format!("{number} on {pods}"),
                    PodPort::Undeclared(number) => format!("{number} not declared on {pods}"),
                    PodPort::NameMissing => format!("missing on {pods}"),
                }
            })
            .collect();
        if !per_pod.is_empty() {
            let _ = write!(value, ": {}", per_pod.join(", "));
        }
        if let Some(endpoints) = endpoints.filter(|endpoints| !endpoints.endpoints.is_empty()) {
            let published = endpoints.published_ports(port);
            if published.is_empty() {
                value.push_str(if self.slices_truncated() {
                    ". The EndpointSlices read publish no port for it. More exist"
                } else {
                    ". EndpointSlices publish no port for it"
                });
            } else {
                let numbers: Vec<_> = published.iter().map(ToString::to_string).collect();
                let _ = write!(value, ". EndpointSlices publish {}", numbers.join(", "));
            }
        }
        self.step(label.clone(), value, Vec::new());

        for (result, pods) in &resolved {
            let affected = format!("{} of {}", pods.len(), count(self.active_pods.len(), "Pod"));
            let everywhere = pods.len() == self.active_pods.len() && !self.pods_truncated;
            let (code, severity, message) = match result {
                PodPort::Declared(_) => continue,
                PodPort::NameMissing => (
                    Code::NamedPortMissing,
                    if everywhere && !self.headless {
                        Severity::Break
                    } else {
                        Severity::Warning
                    },
                    format!(
                        "{label} targets container port \"{target}\", which {affected} {} not declare. {NOT_CHECKED}{}",
                        if pods.len() == 1 { "does" } else { "do" },
                        if self.headless {
                            " Clients of a headless Service connect to the Pod port directly."
                        } else {
                            ""
                        }
                    ),
                ),
                PodPort::Undeclared(number) => (
                    Code::PortNotDeclared,
                    Severity::Warning,
                    format!(
                        "{label} targets {number}, which no container declares on {affected}. Declaring ports is optional, so the port may still be correct. {NOT_CHECKED}"
                    ),
                ),
            };
            let next = self.pod_object(pods[0]);
            self.ports
                .push((index, finding(code, severity, message, Some(next))));
        }
        if let Some(endpoints) = endpoints {
            self.port_without_ready_endpoint(index, port, &label, endpoints);
            let outdated = outdated_port(self.evidence, port, &label, endpoints);
            self.ports.extend(outdated.map(|finding| (index, finding)));
        }
    }

    /// Ready endpoints of another port do not serve this one. `endpoints` reports a
    /// Service that has none at all.
    fn port_without_ready_endpoint(
        &mut self,
        index: usize,
        port: &ServicePort,
        label: &str,
        endpoints: &ObservedEndpoints,
    ) {
        let explained = self
            .ports
            .iter()
            .any(|(at, finding)| *at == index && finding.severity == Severity::Break);
        if explained || endpoints.ready_for_port(port) > 0 {
            return;
        }
        let truncated = self.slices_truncated();
        let draining = !self.headless && endpoints.draining_for_port(port);
        let any_ready = endpoints.count(|endpoint| endpoint.ready) > 0;
        if !any_ready && (draining || !self.draining) {
            return;
        }
        let severity = if truncated {
            Severity::Unverified
        } else if draining || self.headless {
            // Clients of a headless Service connect to the Pod port directly.
            Severity::Warning
        } else {
            Severity::Break
        };
        let message = match (truncated, any_ready) {
            (true, _) => format!(
                "{label} has no ready endpoint in the EndpointSlices read. More exist, so it is unverified."
            ),
            (false, true) => format!(
                "{label} has no ready endpoint. The ready endpoints do not publish it.{}",
                if draining { DRAINING } else { "" }
            ),
            (false, false) => format!(
                "{label} has no endpoint that serves. The terminating endpoints that still serve do not publish it."
            ),
        };
        let namespace = self.evidence.namespace;
        let next = endpoints
            .slices
            .first()
            .map(|slice| slice_object(namespace, slice));
        self.ports.push((
            index,
            finding(Code::EndpointsMissing, severity, message, next),
        ));
    }
}
