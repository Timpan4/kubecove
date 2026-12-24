//! What a reviewed Flux operation shows about delivery, read with the trace's own adapters.
use super::flux::object::FluxObject;
use super::{ControllerQuery, flux};
use crate::models::{AppError, DeliveryClaim, DeliveryController, DeliveryGap, DeliveryObjectRef};
use kube::Client;
use kube::api::DynamicObject;

/// The sources, revisions and blockers of one Kustomization or `HelmRelease`.
pub(crate) async fn controller(
    client: &Client,
    object: &DeliveryObjectRef,
) -> Result<Result<DeliveryController, DeliveryGap>, AppError> {
    let read = flux::read(&ControllerQuery {
        client,
        cluster: &object.cluster,
        kind: &object.kind,
        name: &object.name,
        namespace: object.namespace.as_deref(),
        uid: object.uid.as_deref(),
        managed: None,
    })
    .await?;
    Ok(read.map(|read| read.controller))
}

/// Controllers that claim the Flux object itself.
pub(crate) fn owners(reference: &DeliveryObjectRef, object: &DynamicObject) -> Vec<DeliveryClaim> {
    flux::managed_by(&FluxObject::new(reference, object.clone()))
}
