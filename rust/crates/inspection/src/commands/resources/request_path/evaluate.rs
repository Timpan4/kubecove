//! Turns one Service and its related objects into the steps of its configured path.

use super::super::topology_network::selector_matches;
use super::endpoints::ObservedEndpoints;
use super::outdated_port::outdated_port;
use super::pod_state::{is_finished, is_ready, pod_state};
use super::ports::{PodPort, protocol, resolve_on_pod, target_text};
use crate::models::{
    PathFinding, PathFindingCode as Code, PathFindingSeverity as Severity, PathObject, PathStep,
    ServicePath,
};
use k8s_openapi::api::core::v1::{Pod, Service, ServicePort};
use k8s_openapi::api::discovery::v1::EndpointSlice;
use k8s_openapi::api::networking::v1::NetworkPolicy;
use kube::core::{ObjectMeta, Selector, SelectorExt};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

const MAX_STEP_OBJECTS: usize = 10;

/// One related list, or why it is absent.
#[derive(Debug)]
pub(super) enum Listing<K> {
    Read {
        items: Vec<K>,
        truncated: bool,
    },
    Unreadable(String),
    /// The Service has nothing to read here, for example no selector.
    NotRead,
}

pub(super) struct Evidence<'a> {
    pub namespace: &'a str,
    pub service: &'a Service,
    pub pods: Listing<Pod>,
    pub slices: Listing<EndpointSlice>,
    pub policies: &'a Listing<NetworkPolicy>,
    pub nearest: Option<Nearest>,
}

pub(super) const DRAINING: &str =
    " Terminating Pods still serve and can get traffic until they stop.";

/// The closest Pod when the selector matches none. Its detail names the difference.
#[derive(Clone)]
pub(super) struct Nearest {
    pub pod: PathObject,
    /// How many Pods were compared, when the namespace holds more.
    pub only_first: Option<usize>,
}

/// A Service path, with its findings kept by position so that a route sees only its own port.
pub(super) struct Evaluation {
    pub path: ServicePath,
    before_ports: Vec<PathFinding>,
    ports: Vec<(usize, PathFinding)>,
    after_ports: Vec<PathFinding>,
}

impl Evaluation {
    /// The first break for a route to `port`, else its first unverified part or warning.
    pub fn route_finding(&self, port: Option<usize>) -> Option<PathFinding> {
        let port_findings = self
            .ports
            .iter()
            .filter(|(index, _)| Some(*index) == port)
            .map(|(_, finding)| finding);
        first_break_first(&self.before_ports, port_findings, &self.after_ports)
            .into_iter()
            .next()
    }
}

pub(super) fn selector(service: &Service) -> &BTreeMap<String, String> {
    static NONE: BTreeMap<String, String> = BTreeMap::new();
    service
        .spec
        .as_ref()
        .and_then(|spec| spec.selector.as_ref())
        .unwrap_or(&NONE)
}

pub(in super::super) fn is_external_name(service: &Service) -> bool {
    service.spec.as_ref().and_then(|spec| spec.type_.as_deref()) == Some("ExternalName")
}

pub(super) fn matched_labels(selector: &BTreeMap<String, String>, metadata: &ObjectMeta) -> usize {
    let Some(labels) = &metadata.labels else {
        return 0;
    };
    selector
        .iter()
        .filter(|(key, value)| labels.get(*key) == Some(value))
        .count()
}

pub(super) fn object(
    api_version: &str,
    kind: &str,
    namespace: &str,
    metadata: &ObjectMeta,
) -> PathObject {
    PathObject {
        api_version: api_version.to_owned(),
        kind: kind.to_owned(),
        namespace: namespace.to_owned(),
        name: metadata.name.clone().unwrap_or_default(),
        uid: metadata.uid.clone(),
        detail: None,
    }
}

/// `routed_ports` limits the port steps to those an Ingress uses. `None` follows every port.
pub(super) fn evaluate(
    evidence: &Evidence<'_>,
    routed_ports: Option<&BTreeSet<usize>>,
) -> Evaluation {
    let mut builder = Builder::new(evidence);
    if is_external_name(evidence.service) {
        return builder.finish();
    }
    let endpoints = match &evidence.slices {
        Listing::Read { items, .. } => Some(ObservedEndpoints::new(
            items,
            evidence.namespace,
            evidence
                .service
                .metadata
                .name
                .as_deref()
                .unwrap_or_default(),
            evidence.service.metadata.uid.as_deref(),
        )),
        _ => None,
    };
    // Clients of a headless Service resolve only its ready addresses.
    builder.draining = !builder.headless
        && endpoints.as_ref().is_some_and(|endpoints| {
            endpoints.count(|endpoint| endpoint.ready) == 0
                && endpoints.count(|endpoint| endpoint.serving && endpoint.terminating) > 0
        });
    builder.selector_and_pods();
    let spec = evidence.service.spec.as_ref();
    for (index, port) in spec
        .iter()
        .flat_map(|spec| spec.ports.iter().flatten())
        .enumerate()
    {
        if routed_ports.is_none_or(|routed| routed.contains(&index)) {
            builder.port(index, port, endpoints.as_ref());
        }
    }
    builder.endpoints(endpoints.as_ref());
    builder.policies();
    builder.finish()
}

/// The outcome of a path without a finding. It names the Service, so it cannot
/// read as a verdict on other backends.
pub(super) fn clear_summary(namespace: &str, name: &str, external_name: bool) -> String {
    if external_name {
        format!(
            "Service {namespace}/{name} is an ExternalName: there is nothing to follow inside the cluster."
        )
    } else {
        format!("No break found on the path to Service {namespace}/{name}.")
    }
}

struct Builder<'a> {
    evidence: &'a Evidence<'a>,
    /// Matched Pods that can still serve. A finished Pod gets no endpoint.
    active_pods: Vec<&'a Pod>,
    pods_truncated: bool,
    headless: bool,
    /// No endpoint is ready, but kube-proxy can still send traffic to terminating ones.
    draining: bool,
    steps: Vec<PathStep>,
    before_ports: Vec<PathFinding>,
    ports: Vec<(usize, PathFinding)>,
    after_ports: Vec<PathFinding>,
}

impl<'a> Builder<'a> {
    fn new(evidence: &'a Evidence<'a>) -> Self {
        let spec = evidence.service.spec.as_ref();
        Self {
            evidence,
            active_pods: Vec::new(),
            pods_truncated: false,
            headless: spec.and_then(|spec| spec.cluster_ip.as_deref()) == Some("None"),
            draining: false,
            steps: Vec::new(),
            before_ports: Vec::new(),
            ports: Vec::new(),
            after_ports: Vec::new(),
        }
    }

    fn step(&mut self, label: impl Into<String>, value: String, mut objects: Vec<PathObject>) {
        let omitted = objects.len().saturating_sub(MAX_STEP_OBJECTS);
        objects.truncate(MAX_STEP_OBJECTS);
        self.steps.push(PathStep {
            label: label.into(),
            value,
            objects,
            omitted,
        });
    }

    fn pod_object(&self, pod: &Pod) -> PathObject {
        PathObject {
            detail: Some(pod_state(pod)),
            ..object("v1", "Pod", self.evidence.namespace, &pod.metadata)
        }
    }

    fn selector_and_pods(&mut self) {
        let evidence = self.evidence;
        let selector = selector(evidence.service);
        if selector.is_empty() {
            self.step("Selector", "None".to_owned(), Vec::new());
            return;
        }
        let selector_text = selector
            .iter()
            .map(|(key, value)| format!("{key}={value}"))
            .collect::<Vec<_>>()
            .join(", ");
        self.step("Selector", selector_text.clone(), Vec::new());
        let (pods, truncated) = match &evidence.pods {
            Listing::Read { items, truncated } => (items, *truncated),
            Listing::Unreadable(reason) => {
                self.step("Pods", format!("Unverified: {reason}"), Vec::new());
                self.before_ports.push(finding(
                    Code::ReadIncomplete,
                    Severity::Unverified,
                    format!(
                        "Pods could not be listed: {reason}. The selector match, readiness and target ports are unverified."
                    ),
                    None,
                ));
                return;
            }
            Listing::NotRead => return,
        };
        self.pods_truncated = truncated;
        let mut matched: Vec<&Pod> = pods
            .iter()
            .filter(|pod| {
                let labels = pod.metadata.labels.as_ref();
                labels.is_some_and(|labels| selector_matches(selector, labels))
            })
            .collect();
        if matched.is_empty() && truncated {
            // A filtered page can be empty while later pages hold matches.
            self.step(
                "Pods",
                "None in the first page. More exist.".to_owned(),
                Vec::new(),
            );
            self.before_ports.push(finding(
                Code::SelectorMatchesNoPod,
                Severity::Unverified,
                format!(
                    "The first page of Pods holds no match for selector {selector_text}. More exist, so the selector is unverified."
                ),
                None,
            ));
            return;
        }
        if matched.is_empty() {
            self.step("Pods", "0 matched".to_owned(), Vec::new());
            let nearest = evidence.nearest.clone();
            let hint = nearest.as_ref().map_or_else(String::new, |nearest| {
                let difference = nearest.pod.detail.as_deref().unwrap_or_default();
                let compared = match nearest.only_first {
                    Some(read) => format!("closest of the first {read} Pods"),
                    None => "closest Pod".to_owned(),
                };
                format!(" The {compared} is {}: {difference}.", nearest.pod.name)
            });
            self.before_ports.push(finding(
                Code::SelectorMatchesNoPod,
                Severity::Break,
                format!(
                    "Selector {selector_text} matches no Pod in namespace {}.{hint}",
                    evidence.namespace
                ),
                nearest.map(|nearest| nearest.pod),
            ));
            return;
        }

        // Pods that need attention come first, so a bounded list keeps them.
        matched.sort_by_key(|pod| (is_ready(pod), is_finished(pod)));
        self.active_pods = matched
            .iter()
            .copied()
            .filter(|pod| !is_finished(pod))
            .collect();
        let ready = matched.iter().filter(|pod| is_ready(pod)).count();
        let value = if truncated {
            format!(
                "First {} matched, {ready} ready. More exist.",
                matched.len()
            )
        } else {
            format!("{} matched, {ready} ready", matched.len())
        };
        let objects = matched.iter().map(|pod| self.pod_object(pod)).collect();
        self.step("Pods", value, objects);
        if ready > 0 {
            return;
        }
        let first = self.pod_object(matched[0]);
        let state = first.detail.as_deref().unwrap_or_default();
        let (severity, scope) = if truncated {
            (
                Severity::Unverified,
                format!("None of the first {}", matched.len()),
            )
        } else if self.publishes_not_ready() || self.draining {
            (Severity::Warning, format!("None of the {}", matched.len()))
        } else {
            (Severity::Break, format!("None of the {}", matched.len()))
        };
        let published = if self.publishes_not_ready() {
            " This Service publishes addresses that are not ready."
        } else if self.draining {
            DRAINING
        } else {
            ""
        };
        self.before_ports.push(finding(
            Code::NoReadyPod,
            severity,
            format!(
                "{scope} matched Pods is ready. {}: {state}.{published}",
                first.name
            ),
            Some(first),
        ));
    }

    fn port(&mut self, index: usize, port: &ServicePort, endpoints: Option<&ObservedEndpoints>) {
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
                        "{label} targets container port \"{target}\", which {affected} {} not declare.{}",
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
                        "{label} targets {number}, which no container declares on {affected}. Declaring ports is optional, so the port may still be correct."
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

    fn publishes_not_ready(&self) -> bool {
        let spec = self.evidence.service.spec.as_ref();
        spec.and_then(|spec| spec.publish_not_ready_addresses) == Some(true)
    }

    fn slices_truncated(&self) -> bool {
        matches!(
            self.evidence.slices,
            Listing::Read {
                truncated: true,
                ..
            }
        )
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
        let next = endpoints.slices.first().map(|slice| {
            object(
                "discovery.k8s.io/v1",
                "EndpointSlice",
                namespace,
                &slice.metadata,
            )
        });
        self.ports.push((
            index,
            finding(Code::EndpointsMissing, severity, message, next),
        ));
    }

    fn endpoints(&mut self, endpoints: Option<&ObservedEndpoints>) {
        let evidence = self.evidence;
        let truncated = self.slices_truncated();
        let Some(observed) = endpoints else {
            if let Listing::Unreadable(reason) = &evidence.slices {
                self.step(
                    "EndpointSlices",
                    format!("Unverified: {reason}"),
                    Vec::new(),
                );
                self.after_ports.push(finding(
                    Code::ReadIncomplete,
                    Severity::Unverified,
                    format!(
                        "EndpointSlices could not be listed: {reason}. Endpoint state is unverified."
                    ),
                    None,
                ));
            }
            return;
        };
        let mut value = count(observed.slices.len(), "slice");
        if truncated {
            value = format!("First {value}. More exist.");
        }
        if observed.unowned_slices > 0 {
            let _ = write!(
                value,
                ", {} without this Service as owner",
                observed.unowned_slices
            );
        }
        if observed.foreign_slices > 0 {
            let _ = write!(
                value,
                ", {} left out: owned by an earlier Service with this name",
                observed.foreign_slices
            );
        }
        let slices: Vec<_> = observed
            .slices
            .iter()
            .map(|slice| {
                object(
                    "discovery.k8s.io/v1",
                    "EndpointSlice",
                    evidence.namespace,
                    &slice.metadata,
                )
            })
            .collect();
        let first_slice = slices.first().cloned();
        self.step("EndpointSlices", value, slices);
        let ready = observed.count(|endpoint| endpoint.ready);
        self.step(
            "Endpoints",
            format!(
                "{ready} ready, {} serving, {} terminating{}",
                observed.count(|endpoint| endpoint.serving),
                observed.count(|endpoint| endpoint.terminating),
                if truncated {
                    ", in the slices read"
                } else {
                    ""
                }
            ),
            Vec::new(),
        );
        self.outdated_endpoints(observed);

        // A Service without a selector needs endpoints too. Something else manages them.
        if ready > 0 {
            return;
        }
        let ready_pod = self.active_pods.iter().find(|pod| is_ready(pod));
        let expected = match ready_pod {
            Some(_) => " although a matched Pod is ready",
            None => "",
        };
        let message = if observed.slices.is_empty() {
            format!("No EndpointSlice exists for this Service{expected}.")
        } else {
            format!(
                "{} list no ready endpoint{expected}.{}{}",
                if truncated {
                    "The EndpointSlices read"
                } else {
                    "Its EndpointSlices"
                },
                if truncated {
                    " More exist, so it is unverified."
                } else {
                    ""
                },
                if self.draining { DRAINING } else { "" }
            )
        };
        let next = first_slice.or_else(|| ready_pod.map(|pod| self.pod_object(pod)));
        self.after_ports.push(finding(
            Code::EndpointsMissing,
            if truncated {
                Severity::Unverified
            } else if self.draining {
                Severity::Warning
            } else {
                Severity::Break
            },
            message,
            next,
        ));
    }

    /// Endpoints name Pods by UID. One that no longer matches is behind the Pod list.
    fn outdated_endpoints(&mut self, observed: &ObservedEndpoints) {
        let evidence = self.evidence;
        let Listing::Read {
            items,
            truncated: false,
        } = &evidence.pods
        else {
            return;
        };
        let current: BTreeSet<&str> = items
            .iter()
            .filter_map(|pod| pod.metadata.uid.as_deref())
            .collect();
        let outdated =
            observed.count(|endpoint| endpoint.pod_uid.is_some_and(|uid| !current.contains(uid)));
        if outdated > 0 {
            self.after_ports.push(finding(
                Code::EndpointsOutdated,
                Severity::Warning,
                format!(
                    "{} to a Pod that the selector does not match now. It may have been replaced.",
                    if outdated == 1 {
                        "1 endpoint refers".to_owned()
                    } else {
                        format!("{outdated} endpoints refer")
                    }
                ),
                None,
            ));
        }
    }

    fn policies(&mut self) {
        if self.active_pods.is_empty() {
            return;
        }
        let evidence = self.evidence;
        let (value, objects) = match evidence.policies {
            Listing::NotRead => return,
            Listing::Unreadable(reason) => (format!("Unverified: {reason}"), Vec::new()),
            Listing::Read { items, truncated } => {
                let objects: Vec<_> = items
                    .iter()
                    .filter_map(|policy| self.selecting_policy(policy))
                    .collect();
                let scope = match (*truncated, self.pods_truncated) {
                    (true, _) => " More policies exist.",
                    (false, true) => " Only the listed Pods were compared.",
                    (false, false) => "",
                };
                let value = match objects.len() {
                    0 if *truncated => {
                        format!("None of the policies read selects these Pods.{scope}")
                    }
                    0 => format!("None selects these Pods.{scope}"),
                    1 => format!(
                        "1 selects these Pods and may restrict traffic. Not evaluated.{scope}"
                    ),
                    n => format!(
                        "{n} select these Pods and may restrict traffic. Not evaluated.{scope}"
                    ),
                };
                (value, objects)
            }
        };
        self.step("NetworkPolicies", value, objects);
    }

    fn selecting_policy(&self, policy: &NetworkPolicy) -> Option<PathObject> {
        let spec = policy.spec.as_ref()?;
        let none = BTreeMap::new();
        // A selector this client cannot parse stays listed: it may select the Pods.
        let selector = match &spec.pod_selector {
            Some(selector) => Selector::try_from(selector.clone()).ok(),
            None => Some(Selector::default()),
        };
        let selects = self.active_pods.iter().any(|pod| {
            let labels = pod.metadata.labels.as_ref().unwrap_or(&none);
            selector
                .as_ref()
                .is_none_or(|selector| selector.matches(labels))
        });
        if !selects {
            return None;
        }
        let types = spec.policy_types.clone().unwrap_or_else(|| {
            let mut types = vec!["Ingress".to_owned()];
            types.extend(spec.egress.as_ref().map(|_| "Egress".to_owned()));
            types
        });
        Some(PathObject {
            detail: Some(types.join(", ")),
            ..object(
                "networking.k8s.io/v1",
                "NetworkPolicy",
                self.evidence.namespace,
                &policy.metadata,
            )
        })
    }

    fn note(&self) -> Option<String> {
        let service = self.evidence.service;
        let spec = service.spec.as_ref();
        if is_external_name(service) {
            let name = spec
                .and_then(|spec| spec.external_name.as_deref())
                .unwrap_or("an external name");
            return Some(format!(
                "Cluster DNS answers with an alias to {name}. This Service has no selector, Pods or EndpointSlices to follow."
            ));
        }
        let headless = self.headless.then_some(
            "Headless Service: DNS returns the endpoint addresses, and clients connect to the Pods directly.",
        );
        let selectorless = selector(service).is_empty().then_some(
            "No selector: Kubernetes does not choose Pods for this Service. Its endpoints are managed separately.",
        );
        let notes: Vec<_> = headless.into_iter().chain(selectorless).collect();
        (!notes.is_empty()).then(|| notes.join(" "))
    }

    fn finish(self) -> Evaluation {
        let evidence = self.evidence;
        let findings = first_break_first(
            &self.before_ports,
            self.ports.iter().map(|(_, finding)| finding),
            &self.after_ports,
        );
        let has = |severity| findings.iter().any(|item| item.severity == severity);
        let namespace = evidence.namespace;
        let name = evidence
            .service
            .metadata
            .name
            .as_deref()
            .unwrap_or_default();
        let summary = if has(Severity::Break) {
            format!("The path to Service {namespace}/{name} breaks.")
        } else if has(Severity::Unverified) {
            format!(
                "No break found in the parts of the path to Service {namespace}/{name} that could be read."
            )
        } else {
            clear_summary(namespace, name, is_external_name(evidence.service))
        };
        let spec = evidence.service.spec.as_ref();
        Evaluation {
            path: ServicePath {
                service: object(
                    "v1",
                    "Service",
                    evidence.namespace,
                    &evidence.service.metadata,
                ),
                service_type: spec
                    .and_then(|spec| spec.type_.clone())
                    .unwrap_or_else(|| "ClusterIP".to_owned()),
                note: self.note(),
                summary,
                findings,
                steps: self.steps,
            },
            before_ports: self.before_ports,
            ports: self.ports,
            after_ports: self.after_ports,
        }
    }
}

/// Keeps the breaks of the first stage that has one, because later stages usually
/// follow from it. Ports are parallel, so each keeps its own break.
fn first_break_first<'f>(
    before_ports: &'f [PathFinding],
    ports: impl Iterator<Item = &'f PathFinding>,
    after_ports: &'f [PathFinding],
) -> Vec<PathFinding> {
    let is_break = |finding: &&PathFinding| finding.severity == Severity::Break;
    let mut first = Vec::new();
    let mut others = Vec::new();
    for stage in [
        before_ports.iter().collect(),
        ports.collect::<Vec<_>>(),
        after_ports.iter().collect(),
    ] {
        let (breaks, rest): (Vec<_>, Vec<_>) = stage.into_iter().partition(is_break);
        if first.is_empty() {
            first = breaks;
        }
        others.extend(rest);
    }
    first.into_iter().chain(others).cloned().collect()
}

pub(super) fn finding(
    code: Code,
    severity: Severity,
    message: String,
    next: Option<PathObject>,
) -> PathFinding {
    PathFinding {
        code,
        severity,
        message,
        next,
    }
}

pub(super) fn count(number: usize, noun: &str) -> String {
    if number == 1 {
        format!("1 {noun}")
    } else {
        format!("{number} {noun}s")
    }
}
