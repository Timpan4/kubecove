//! Slices of the endpoint controller that are behind the Service's target port.

use super::endpoints::ObservedEndpoints;
use super::evaluate::{Evidence, Listing, count, finding, selector, slice_object};
use super::ports::{PodPort, resolve_on_pod, target};
use crate::models::{PathFinding, PathFindingCode, PathFindingSeverity};
use k8s_openapi::api::core::v1::{Pod, ServicePort};
use k8s_openapi::apimachinery::pkg::util::intstr::IntOrString;

/// A target that cannot be resolved is left out: missing evidence is no mismatch.
/// It stays a warning, since the old port may still answer.
pub(super) fn outdated_port(
    evidence: &Evidence<'_>,
    port: &ServicePort,
    label: &str,
    endpoints: &ObservedEndpoints<'_>,
) -> Option<PathFinding> {
    if selector(evidence.service).is_empty() {
        return None;
    }
    let pods: &[Pod] = match &evidence.pods {
        Listing::Read { items, .. } => items,
        Listing::Unreadable(_) | Listing::NotRead => &[],
    };
    let expected = |uid: &str| match target(port) {
        IntOrString::Int(number) => Some(number),
        IntOrString::String(_) => {
            let pod = pods
                .iter()
                .find(|pod| pod.metadata.uid.as_deref() == Some(uid))?;
            match resolve_on_pod(port, pod) {
                PodPort::Declared(number) | PodPort::Undeclared(number) => Some(number),
                PodPort::NameMissing => None,
            }
        }
    };
    let differing = endpoints.ready_on_another_port(port, expected);
    let next = differing
        .keys()
        .next()
        .and_then(|(_, published)| endpoints.slice_on_port(port, *published))
        .map(|slice| slice_object(evidence.namespace, slice));
    let pairs: Vec<_> = differing
        .into_iter()
        .map(|((wanted, published), pods)| {
            let pods = count(pods.len(), "ready Pod");
            format!("{published} instead of {wanted} for {pods}")
        })
        .collect();
    (!pairs.is_empty()).then(|| {
        finding(
            PathFindingCode::EndpointPortDiffers,
            PathFindingSeverity::Warning,
            format!(
                "{label} is published on {}. The EndpointSlices may be behind the Service, so requests can go to the old port.",
                pairs.join(", ")
            ),
            next,
        )
    })
}
