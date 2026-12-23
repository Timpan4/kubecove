//! Gateway API evidence in the Details tab of a Gateway, HTTPRoute or GRPCRoute.
//! It opens with the details and reads again on Refresh. Configured rules,
//! controller-reported conditions and live lookups stay apart, and none of them
//! proves that a backend is reachable.

mod sections;
mod view;

use super::Inspector;
use super::detail::{Detail, ResourceDetail};
use super::request::{Fetch, Query};
use gpui_kit::{App, Context, FocusHandle, Window};
use kubecove_lib::models::{
    AppErrorKind, GatewayInspection, GatewayTarget, GatewayTone, ResourceFields, ResourceSummary,
};
use std::cell::RefCell;
use std::collections::HashMap;

const GROUP: &str = "gateway.networking.k8s.io/";

struct Evidence {
    inspection: GatewayInspection,
    sections: Vec<sections::Section>,
}

/// Why an object did not open, and the button that asked for it.
#[derive(Default)]
struct OpenFailure {
    button: String,
    text: String,
}

/// The evidence of one open detail. Dropping it cancels its reads.
#[derive(Default)]
pub(super) struct GatewayState {
    evidence: Query<Evidence>,
    /// The next object being read, or why it did not open.
    opening: Fetch<(), OpenFailure>,
    focus: RefCell<HashMap<String, FocusHandle>>,
}

impl GatewayState {
    /// Whether the evidence reports something that is wrong or could be.
    pub(super) fn problem(&self) -> bool {
        self.evidence.data().is_some_and(|evidence| {
            evidence
                .sections
                .iter()
                .flat_map(|section| &section.cards)
                .any(|card| matches!(card.verdict.tone, GatewayTone::Error | GatewayTone::Warning))
        })
    }

    fn focus_handle(&self, id: &str, cx: &mut App) -> FocusHandle {
        self.focus
            .borrow_mut()
            .entry(id.to_owned())
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone()
    }
}

/// `isGatewayResource` in `src/lib/gateway-inspection.ts`.
fn supported(resource: &ResourceSummary) -> bool {
    resource.dynamic == Some(true)
        && resource.namespace.is_some()
        && resource
            .api_version
            .as_deref()
            .is_some_and(|version| version.starts_with(GROUP))
        && matches!(
            resource.kind.as_str(),
            "Gateway" | "HTTPRoute" | "GRPCRoute"
        )
}

/// The row that `Backend::details` reads for `target`.
fn target_resource(cluster: &str, target: &GatewayTarget) -> ResourceSummary {
    let kind = &target.resource_kind;
    ResourceSummary::from(ResourceFields {
        kind: kind.kind.clone(),
        cluster: cluster.to_owned(),
        name: target.name.clone(),
        namespace: target.namespace.clone(),
        age: String::new(),
        api_version: Some(kind.api_version.clone()),
        group: Some(kind.group.clone()),
        version: Some(kind.version.clone()),
        plural: Some(kind.plural.clone()),
        namespaced: Some(kind.namespaced),
        dynamic: target.dynamic.then_some(true),
        health: Default::default(),
        health_assessment: Default::default(),
        created_at: None,
        status: None,
        ready: None,
        restarts: None,
        owner_ref: None,
        uid: target.uid.clone(),
        controller_owner: None,
        argo_app: None,
        helm_release: None,
        git_ops_ownership_partial: false,
        git_ops_owner: None,
        printer: None,
    })
}

/// Whether the details read returned the object the evidence named. A replaced
/// object keeps its name but gets a new UID.
fn is_target(row: &ResourceSummary, cluster: &str, target: &GatewayTarget) -> bool {
    row.cluster == cluster
        && row.kind == target.resource_kind.kind
        && row.namespace == target.namespace
        && row.name == target.name
        && match (&target.uid, &row.uid) {
            (Some(expected), Some(uid)) => expected == uid,
            _ => true,
        }
}

impl Inspector {
    fn gateway_detail(&mut self) -> Option<&mut ResourceDetail> {
        match &mut self.detail {
            Detail::Ready(detail) => Some(detail),
            _ => None,
        }
    }

    pub(super) fn read_gateway(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = self.gateway_detail() else {
            return;
        };
        let resource = detail.data.summary.clone();
        if !supported(&resource) || detail.gateway.evidence.fetching() {
            return;
        }
        let read = self.backend.gateway_inspection(resource);
        let read = self.timings.measure("get_gateway_inspection", read);
        // The detail owns this task, so it can only settle the detail it read for.
        let task = cx.spawn(async move |this, cx| {
            let result = read.await.map(|inspection| Evidence {
                sections: sections::build(&inspection),
                inspection,
            });
            let _ = this.update(cx, |this, cx| {
                if let Some(detail) = this.gateway_detail() {
                    detail.gateway.evidence.settle(result);
                    cx.notify();
                }
            });
        });
        if let Some(detail) = self.gateway_detail() {
            detail.gateway.evidence.clear_failure();
            detail.gateway.evidence.start(task);
        }
        cx.notify();
    }

    /// Reads `target` before leaving this detail, so a missing, denied or
    /// replaced object is reported beside `button`, in the card that named it.
    fn open_gateway_target(
        &mut self,
        button: String,
        target: GatewayTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(detail) = self.gateway_detail() else {
            return;
        };
        if detail.gateway.opening.loading() {
            return;
        }
        let cluster = detail.data.summary.cluster.clone();
        let resource = target_resource(&cluster, &target);
        let read = self.backend.details(resource);
        let read = self.timings.measure("get_resource_details", read);
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = read.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(detail) = this.gateway_detail() else {
                    return;
                };
                let name = sections::target_name(&target);
                let failed = |text: String| {
                    Fetch::Failed(OpenFailure {
                        button: button.clone(),
                        text,
                    })
                };
                detail.gateway.opening = Fetch::Idle;
                match result {
                    Ok(data) if is_target(&data.summary, &cluster, &target) => {
                        this.navigate_or_defer(window, cx, move |this, window, cx| {
                            let resource = data.summary.clone();
                            this.close_detail(cx);
                            this.visit_resource(&resource, cx);
                            this.show_loaded_detail(resource, None, Ok(data), window, cx);
                        });
                    }
                    Ok(_) => {
                        detail.gateway.opening = failed(format!(
                            "{name} was replaced since this read. Refresh and try again."
                        ));
                    }
                    Err(error) => {
                        detail.gateway.opening = failed(match error.kind {
                            AppErrorKind::NotFound => format!("{name} was not found."),
                            AppErrorKind::Forbidden => format!("Permission denied for {name}."),
                            _ => format!("Could not read {name}."),
                        });
                    }
                }
                cx.notify();
            });
        });
        if let Some(detail) = self.gateway_detail() {
            detail.gateway.opening = Fetch::start(task);
        }
        cx.notify();
    }
}
