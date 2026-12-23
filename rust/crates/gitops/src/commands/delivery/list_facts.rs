//! Delivery facts for the rows of the existing Argo CD and Flux lists, without another read.
use super::{argo, flux};
use crate::models::{DeliveryListFacts, DeliveryObjectRef};
use kube::api::DynamicObject;

/// The facts and the identity they are about, which the row shows too.
pub(crate) fn application(
    cluster: &str,
    app: &DynamicObject,
) -> (DeliveryListFacts, DeliveryObjectRef) {
    argo::list_facts(cluster, app)
}

/// `None` for Flux kinds that deliver nothing themselves, such as sources and alerts. `reference`
/// names `object`, and comes back for the row to show.
pub(crate) fn flux_object(
    reference: DeliveryObjectRef,
    object: &DynamicObject,
) -> (Option<DeliveryListFacts>, DeliveryObjectRef) {
    if !matches!(reference.kind.as_str(), "Kustomization" | "HelmRelease") {
        return (None, reference);
    }
    let (facts, reference) = flux::list_facts(reference, object);
    (Some(facts), reference)
}

#[cfg(test)]
#[path = "list_facts_tests.rs"]
mod tests;
