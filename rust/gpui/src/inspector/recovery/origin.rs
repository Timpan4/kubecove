//! The workload a user leaves to look at the controller that delivers it. An operation on that
//! controller is then about this workload, not about every workload it manages.

use super::super::Inspector;
use super::super::delivery_trace::{opened_uid, workload_version};
use super::super::detail::Detail;
use super::super::navigation_state::same_resource;
use gpui_kit::{Context, Window};
use kubecove_lib::models::{DeliveryObjectRef, ResourceSummary};

#[derive(Default)]
pub(super) struct Origin {
    /// Set until the next detail opens, with the controller it is for. Unsaved changes can hold
    /// that detail back, and the user can then open another one.
    leaving: Option<(ResourceSummary, DeliveryObjectRef)>,
    /// The open detail was reached from this workload.
    arrived: Option<DeliveryObjectRef>,
}

/// The object as a workload whose recovery can be read, or `None` for any other kind.
pub(in crate::inspector) fn recovery_workload(
    object: DeliveryObjectRef,
) -> Option<DeliveryObjectRef> {
    let version = workload_version(&object.kind)?;
    if object
        .api_version
        .as_ref()
        .is_some_and(|given| given != version)
    {
        return None;
    }
    Some(DeliveryObjectRef {
        api_version: Some(version.to_owned()),
        ..object
    })
}

impl Inspector {
    /// Opens an object that the Delivery section names, and remembers the open workload for it.
    pub(in crate::inspector) fn open_from_delivery(
        &mut self,
        target: ResourceSummary,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let workload = match &self.detail {
            Detail::Ready(detail) => {
                let open = &detail.data.summary;
                recovery_workload(DeliveryObjectRef {
                    cluster: open.cluster.clone(),
                    api_version: open.api_version.clone(),
                    kind: open.kind.clone(),
                    namespace: open.namespace.clone(),
                    name: open.name.clone(),
                    uid: opened_uid(detail),
                })
            }
            _ => None,
        };
        // A comparison can name a controller in another context.
        self.recovery.origin.leaving = workload
            .filter(|workload| workload.cluster == target.cluster)
            .map(|workload| (target.clone(), workload));
        self.open_resource_on(target, None, window, cx);
    }

    /// Runs when a detail opens. Only the controller the user left for keeps the workload.
    pub(in crate::inspector) fn arrive_from_workload(&mut self, opened: &ResourceSummary) {
        let origin = &mut self.recovery.origin;
        origin.arrived = origin
            .leaving
            .take()
            .filter(|(controller, _)| same_resource(controller, opened))
            .map(|(_, workload)| workload);
    }

    /// The workload the open detail was reached from.
    pub(in crate::inspector) fn recovery_origin(&self) -> Option<DeliveryObjectRef> {
        self.recovery.origin.arrived.clone()
    }
}
