//! What the areas with their own page, Details section or task share: the calls that start and stop
//! their reads, the page frame, and the target of a Details section.

use super::Inspector;
use super::controls::{Variant, button};
use super::delivery_trace::live_uid;
use super::delivery_ui as dui;
use super::detail::ResourceDetail;
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui;
use gpui_kit::{AnyElement, Context, SharedString, Window, div, prelude::*, px};
use kubecove_lib::models::ResourceSummary;

/// The kinds with a Capacity, Metric history and Workload cost section.
pub(super) const WORKLOADS: &[(&str, &str)] = &[
    ("Pod", "v1"),
    ("Deployment", "apps/v1"),
    ("ReplicaSet", "apps/v1"),
    ("StatefulSet", "apps/v1"),
    ("DaemonSet", "apps/v1"),
    ("Job", "batch/v1"),
    ("CronJob", "batch/v1"),
];

/// The kind with a Debug containers and Container files section.
pub(super) const PODS: &[(&str, &str)] = &[("Pod", "v1")];

/// The open object when it is one of `kinds`, with the UID the user opened. A custom resource can
/// have the same kind name, so a known API version must match too.
pub(super) fn target(detail: &ResourceDetail, kinds: &[(&str, &str)]) -> Option<ResourceSummary> {
    let summary = &detail.data.summary;
    let listed = kinds.iter().any(|(kind, api)| {
        summary.kind == *kind
            && summary
                .api_version
                .as_deref()
                .is_none_or(|version| version == *api)
    });
    if !listed || summary.dynamic == Some(true) || summary.namespace.is_none() {
        return None;
    }
    let mut target = summary.clone();
    target.uid = detail.listed_uid.clone().or_else(|| live_uid(detail));
    Some(target)
}

/// Creates the state of each Details section the open object has.
pub(super) fn open_detail(
    detail: &mut ResourceDetail,
    window: &mut Window,
    cx: &mut Context<Inspector>,
) {
    detail.capacity_chain = super::capacity_chain::CapacityChain::new(detail, window, cx);
    detail.metric_history = super::metric_history::MetricHistory::new(detail, window, cx);
    detail.workload_cost = super::workload_cost::WorkloadCost::new(detail, window, cx);
    detail.debug_containers = super::debug_containers::DebugContainers::new(detail, window, cx);
    detail.container_files = super::container_files::ContainerFiles::new(detail, window, cx);
    detail.manifest_owner = super::manifest_owner::ManifestOwner::new(detail);
}

impl Inspector {
    /// Runs when a page opens, when the scope changes or refreshes, and when the GitOps node or
    /// the Helm task changes. Each area checks whether it shows, then starts or drops its reads.
    pub(super) fn sync_areas(&mut self, cx: &mut Context<Self>) {
        self.sync_fleet(cx);
        self.sync_manifest_projects(cx);
        self.sync_gitops_definitions(cx);
        self.sync_gitops_admin(cx);
        self.sync_helm_operations(cx);
    }

    /// Runs when the Details tab opens on an object, and when the user returns to it.
    pub(super) fn load_detail_areas(&mut self, cx: &mut Context<Self>) {
        self.load_capacity_chain(cx);
        self.load_metric_history(cx);
        self.load_workload_cost(cx);
        self.load_debug_containers(cx);
        self.load_container_files(cx);
    }
}

/// A page with its heading, the context it reads and its header actions. The shell scrolls it.
/// `AreaPage.svelte`.
pub(super) fn page(
    icon: &str,
    title: &'static str,
    context: String,
    actions: Vec<AnyElement>,
    body: impl IntoElement,
) -> AnyElement {
    let badge = ui::truncated_outline_badge(context.clone(), px(240.))
        .id("area-context")
        .test_support()
        .aria_label(format!("Context: {context}"));
    let mut header = vec![badge.into_any_element()];
    header.extend(actions);
    div()
        .flex()
        .flex_col()
        .gap(px(16.))
        .w_full()
        .p(px(20.))
        .child(
            dui::frame_header(icon, title, header)
                .flex_wrap()
                .id("area-title")
                .test_support()
                .aria_label(title),
        )
        .child(body)
        .into_any_element()
}

/// The header action that leaves a page for the one it belongs to.
pub(super) fn back(
    label: &'static str,
    leave: fn(&mut Inspector, &mut Context<Inspector>),
    cx: &mut Context<Inspector>,
) -> AnyElement {
    button(Variant::Ghost, 24., false)
        .child(ui::icon("arrow-left", 12., Tokens::foreground()))
        .child(label)
        .id("area-back")
        .test_support()
        .aria_label(label)
        .on_click(cx.listener(move |this, _, _, cx| leave(this, cx)))
        .into_any_element()
}

/// A Details section, or any other card, with its heading. `AreaSection.svelte`.
pub(super) fn section(title: &'static str, body: impl IntoElement) -> AnyElement {
    div()
        .id(SharedString::from(format!("area-section:{title}")))
        .test_support()
        .role(gpui_kit::Role::Group)
        .aria_label(title)
        .flex()
        .flex_col()
        .min_w_0()
        .gap(px(12.))
        .p(px(12.))
        .rounded(px(8.))
        .border_1()
        .border_color(Tokens::border())
        .bg(Tokens::background().opacity(0.7))
        .child(ui::caps(title, 12.))
        .child(body)
        .into_any_element()
}

/// The button that starts and repeats a section's read. It keeps its ID and its listener while the
/// read runs, so it keeps the keyboard focus. The listener ignores a click during a read.
pub(super) fn read_button(
    id: &'static str,
    text: &'static str,
    name: &'static str,
    fetching: bool,
    read: impl Fn(&mut Inspector, &mut Context<Inspector>) + 'static,
    cx: &mut Context<Inspector>,
) -> AnyElement {
    button(Variant::Outline, 24., fetching)
        .id(id)
        .test_support()
        .aria_label(name)
        .child(text)
        .on_click(cx.listener(move |this, _, _, cx| {
            if !fetching {
                read(this, cx);
            }
        }))
        .into_any_element()
}

/// The text of a section that has nothing to show yet.
pub(super) fn note(id: &'static str, text: String) -> AnyElement {
    ui::muted(ui::xs(text.clone()))
        .id(id)
        .test_support()
        .aria_label(text)
        .into_any_element()
}

/// The body of a page that has nothing to show yet.
pub(super) fn empty(id: &str, title: &str, description: &str) -> AnyElement {
    div()
        .flex()
        .items_center()
        .min_h(px(208.))
        .rounded(px(10.))
        .border_1()
        .border_dashed()
        .border_color(Tokens::border())
        .bg(Tokens::card().opacity(0.5))
        .child(dui::empty(id, title, description, None))
        .into_any_element()
}
