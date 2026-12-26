//! What a reviewed Flux operation shows about delivery, read with the trace's own adapters.
pub(crate) use super::flux::source::SourceArtifact;

use super::flux::object::{FluxObject, Reader};
use super::flux::source;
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

/// The artifact that a Kustomization or `HelmRelease` applies next. `None` when its source offers none.
pub(crate) async fn artifact(
    client: &Client,
    reference: &DeliveryObjectRef,
    object: &DynamicObject,
) -> Result<Option<SourceArtifact>, AppError> {
    let reader = Reader::discover(client, &reference.cluster, &reference.kind).await?;
    let object = FluxObject::new(reference, object.clone());
    Ok(source::resolve(&reader, &object, None).await?.artifact())
}

/// Controllers that claim the Flux object itself.
pub(crate) fn owners(reference: &DeliveryObjectRef, object: &DynamicObject) -> Vec<DeliveryClaim> {
    flux::managed_by(&FluxObject::new(reference, object.clone()))
}
