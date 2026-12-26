//! Resource detail panel, mirroring `ResourceDetailPanel.svelte`. Each tab
//! lives in its own module; tabs load their data the first time they open.

use super::Inspector;
use super::actions::{ActionsState, actions_tab};
use super::argo::ArgoTab;
use super::details_tab::{DiagnosisState, MetadataDisclosure, details_tab};
use super::events::EventsState;
use super::events_tab::events_tab;
use super::exec::details_uid;
use super::feedback;
use super::friendly_error;
use super::logs_state::LogsState;
use super::revisions_tab::{RevisionsState, revisions_tab};
use super::yaml::{self, YamlApply, YamlMarks, yaml_tab};
use crate::control_motion;
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui;
use gpui_kit::component::input::{EditorState, InputEvent};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, KeyDownEvent, MouseButton, MouseMoveEvent,
    ScrollHandle, SharedString, Subscription, Task, Window, div, prelude::*, px,
};
use kubecove_lib::models::{
    AppError, HealthAssessment, LogTimeRange, ResourceDetailsFull, ResourceSummary,
};
use std::sync::Arc;

mod pane;

pub(super) enum Detail {
    Closed,
    Loading(Box<LoadingDetail>),
    Failed(Box<FailedDetail>),
    Ready(Box<ResourceDetail>),
}

/// A details read in flight. Leaving this state drops the read, which cancels it,
/// and drops `tab`, so a closed panel's tab never reaches the next resource.
pub(super) struct LoadingDetail {
    pub resource: ResourceSummary,
    /// The tab `open_resource_on` asked for or the user picked while the read
    /// runs, shown once the read succeeds.
    pub tab: Option<DetailTab>,
    /// The period its logs open on.
    pub log_range: Option<LogTimeRange>,
    _read: Task<()>,
}

/// A details read that failed. It keeps the resource so the failure can offer
/// the required permission and return to the same object.
pub(super) struct FailedDetail {
    pub resource: ResourceSummary,
    pub error: AppError,
}

impl Detail {
    /// The resource the panel is open for, which the ownership map selects.
    pub(super) fn resource(&self) -> Option<&ResourceSummary> {
        match self {
            Detail::Loading(loading) => Some(&loading.resource),
            Detail::Ready(detail) => Some(&detail.data.summary),
            Detail::Failed(failed) => Some(&failed.resource),
            Detail::Closed => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DetailTab {
    Details,
    Events,
    Logs,
    Revisions,
    Argo,
    Actions,
    Yaml,
    Forward,
    Exec,
}

const TABS: &[(DetailTab, &str, &str)] = &[
    (DetailTab::Details, "show-details", "Details"),
    (DetailTab::Events, "show-events", "Events"),
    (DetailTab::Logs, "show-logs", "Logs"),
    (DetailTab::Revisions, "show-revisions", "Revisions"),
    (DetailTab::Argo, "show-argo", "Argo CD"),
    (DetailTab::Exec, "show-exec", "Exec"),
    (DetailTab::Forward, "show-forward", "Forward"),
    (DetailTab::Actions, "show-actions", "Actions"),
    (DetailTab::Yaml, "show-yaml", "YAML"),
];

/// `canShowLogs`, `canShowRevisions` and `isArgoApplication`; the other ported
/// tabs always show. Exec and Forward are not ported yet.
pub(super) fn available(tab: DetailTab, resource: &ResourceSummary) -> bool {
    let namespaced = resource.namespace.is_some();
    let stateful = resource.kind == "StatefulSet"
        && resource.dynamic != Some(true)
        && resource
            .api_version
            .as_deref()
            .is_none_or(|api| api == "apps/v1");
    match tab {
        DetailTab::Forward => namespaced && matches!(resource.kind.as_str(), "Pod" | "Service"),
        DetailTab::Exec => namespaced && resource.kind == "Pod",
        DetailTab::Logs => {
            namespaced
                && (stateful || matches!(resource.kind.as_str(), "Pod" | "Deployment" | "Service"))
        }
        DetailTab::Revisions => namespaced && (stateful || resource.kind == "Deployment"),
        DetailTab::Argo => {
            resource.kind == "Application"
                && resource
                    .api_version
                    .as_deref()
                    .is_some_and(|version| version.starts_with("argoproj.io/"))
        }
        _ => true,
    }
}

pub(super) struct ResourceDetail {
    /// Dropped with this detail so a replacement can never resume its navigation.
    pub(super) draft_refusal: Option<super::draft_navigation::DraftRefusal>,
    pub(super) compare: Option<super::compare::Comparison>,
    pub(super) gateway: super::gateway::GatewayState,
    pub(super) listed_uid: Option<String>,
    pub(super) delivery: Option<super::delivery_trace::Delivery>,
    pub(super) profile: Option<super::resource_profile::Profile>,
    pub(super) consumers: Option<super::source_consumers::Consumers>,
    pub(super) capacity_chain: Option<super::capacity_chain::CapacityChain>,
    pub(super) metric_history: Option<super::metric_history::MetricHistory>,
    pub(super) workload_cost: Option<super::workload_cost::WorkloadCost>,
    pub(super) debug_containers: Option<super::debug_containers::DebugContainers>,
    pub(super) container_files: Option<super::container_files::ContainerFiles>,
    pub(super) manifest_owner: Option<super::manifest_owner::ManifestOwner>,
    pub(super) flux_operations: Option<super::flux_operations::FluxOperations>,
    pub data: ResourceDetailsFull,
    /// Whether the rollout diagnosis saw a change that neither `data` nor a running read may have.
    summary_stale: bool,
    /// Reads the summary again. Dropping it cancels the read.
    summary_read: Option<Task<()>>,
    pub timeline_viewport: gpui_kit::Size<gpui_kit::Pixels>,
    pub timeline_source: Arc<[u8]>,
    pub scroll: ScrollHandle,
    pub(super) sections: super::details_tab::SectionAnchors,
    pub editor: Entity<EditorState>,
    pub marks: YamlMarks,
    pub lenses: Vec<yaml::Lens>,
    pub lint: yaml::Lint,
    pub tab: DetailTab,
    pub yaml: YamlApply,
    pub yaml_view: yaml::YamlView,
    pub secrets: super::secret_data::SecretData,
    pub events: EventsState,
    pub(super) storage: super::storage::StorageState,
    pub logs: Option<LogsState>,
    /// The run the Logs tab opens on instead of the first container's current one.
    pub log_target: Option<super::log_view::LogRun>,
    /// The period that the timeline, an incident or a request path finding asked for.
    pub log_range: Option<LogTimeRange>,
    pub(super) diagnosis: DiagnosisState,
    pub revisions: Option<RevisionsState>,
    pub(super) rollout: Option<super::rollout::Rollout>,
    /// The configured path of a Service or Ingress.
    pub request_path: super::request::Query<kubecove_lib::models::RequestPath>,
    /// The Details tab's Flux image or notification path.
    pub flux_automation: super::request::Query<kubecove_lib::models::FluxAutomationTrace>,
    /// The health assessment of the summary the panel opened for. The web's
    /// Argo CD tab reads `resource` (that summary), not the details read.
    pub opened_health: HealthAssessment,
    /// Whether the Details tab's health evidence disclosure is open.
    pub evidence_open: bool,
    pub raw_status_open: bool,
    pub raw_status_focus: gpui_kit::FocusHandle,
    pub argo: Option<ArgoTab>,
    pub actions: Option<ActionsState>,
    pub forward: super::forward_tab::ForwardForm,
    /// Expansion state of the Details metadata sections.
    pub metadata: MetadataDisclosure,
    _draft_changed: Subscription,
    _editor_changed: Subscription,
}

/// The timeline projects only the summary and the status conditions, so they
/// alone key it, not the whole document with its YAML.
fn timeline_source(data: &ResourceDetailsFull) -> Arc<[u8]> {
    serde_json::to_vec(&(&data.summary, &data.status))
        .expect("detail models serialize")
        .into()
}

impl ResourceDetail {
    /// `timeRange` of the opened tab state: Events and logs share one period.
    pub(super) fn set_period(&mut self, period: Option<LogTimeRange>) {
        self.events.range.clone_from(&period);
        self.log_range = period;
    }

    pub fn new(
        data: ResourceDetailsFull,
        window: &mut Window,
        cx: &mut Context<Inspector>,
    ) -> Self {
        let viewport = window.viewport_size();
        let timeline_source = timeline_source(&data);
        let (factory, syntax) = yaml::fold_factory();
        let editor = cx.new(|cx| {
            let mut editor = yaml::viewer(data.yaml.clone(), window, cx)
                // The web marks indentation with tints instead of guide lines.
                .indent_guides(false);
            editor.set_highlighter_factory(factory, cx);
            editor
        });
        let marks = YamlMarks::new(&editor, cx);
        let editor_changed = cx.observe(&editor, |_, _, cx| cx.notify());
        let _draft_changed = cx.subscribe_in(&editor, window, |this, _, event, window, cx| {
            if !matches!(event, InputEvent::Change) {
                return;
            }
            if let Detail::Ready(detail) = &mut this.detail {
                detail.yaml.draft_changed();
            }
            this.schedule_yaml_lint(window, cx);
            cx.notify();
        });
        let forward = super::forward_tab::ForwardForm::new(
            &data.yaml,
            data.summary.kind == "Service",
            window,
            cx,
        );
        let scroll = ScrollHandle::default();
        Self {
            draft_refusal: None,
            compare: None,
            gateway: Default::default(),
            listed_uid: None,
            delivery: None,
            profile: None,
            consumers: None,
            capacity_chain: None,
            metric_history: None,
            workload_cost: None,
            debug_containers: None,
            container_files: None,
            manifest_owner: None,
            flux_operations: None,
            metadata: Default::default(),
            lenses: Vec::new(),
            lint: yaml::Lint::new(syntax),
            secrets: Default::default(),
            forward,
            opened_health: data.summary.health_assessment.clone(),
            evidence_open: false,
            raw_status_open: false,
            raw_status_focus: cx.focus_handle().tab_stop(true),
            data,
            summary_stale: false,
            summary_read: None,
            timeline_viewport: viewport,
            timeline_source,
            sections: super::details_tab::SectionAnchors::new(&scroll, cx),
            scroll,
            editor,
            marks,
            tab: DetailTab::Details,
            yaml: YamlApply::default(),
            yaml_view: yaml::YamlView::new(window, cx),
            events: EventsState::new(window, cx),
            storage: Default::default(),
            logs: None,
            log_target: None,
            log_range: None,
            diagnosis: Default::default(),
            revisions: None,
            rollout: None,
            request_path: Default::default(),
            flux_automation: Default::default(),
            argo: None,
            actions: None,
            _draft_changed,
            _editor_changed: editor_changed,
        }
    }

    pub fn dirty(&self, cx: &App) -> bool {
        self.yaml.dirty(self.editor.read(cx).value().as_ref())
            || self
                .actions
                .as_ref()
                .is_some_and(|actions| actions.pending() > 0)
    }
}

impl Inspector {
    pub(super) fn set_tab(&mut self, tab: DetailTab, window: &mut Window, cx: &mut Context<Self>) {
        self.request_view();
        let changed = match &mut self.detail {
            Detail::Ready(detail) => {
                detail.secrets = Default::default();
                let previous = std::mem::replace(&mut detail.tab, tab);
                if previous != tab {
                    detail.compare = None;
                    detail.scroll.set_offset(Default::default());
                }
                if previous == DetailTab::Forward && previous != tab {
                    detail.forward.pod_ports = Default::default();
                }
                previous != tab
            }
            // `settle_detail` opens the tab picked while the read runs.
            Detail::Loading(loading) => {
                loading.tab = Some(tab);
                cx.notify();
                return;
            }
            Detail::Closed | Detail::Failed(_) => return,
        };
        match tab {
            DetailTab::Forward if changed => self.refresh_pod_ports(cx),
            DetailTab::Logs => self.open_logs(window, cx),
            DetailTab::Revisions => self.open_revisions(window, cx),
            DetailTab::Argo => {
                self.open_argo(window, cx);
                self.load_delivery(cx);
            }
            DetailTab::Actions => {
                self.open_actions(window, cx);
                self.open_flux_operations(cx);
            }
            DetailTab::Yaml => self.reload_yaml_view(window, cx),
            DetailTab::Exec => self.load_debug_containers(cx),
            DetailTab::Details => {
                self.load_delivery(cx);
                self.load_consumers(cx);
                self.load_profile(cx);
                self.load_detail_areas(cx);
            }
            _ => {}
        }
        if changed {
            self.sync_detail_rollout(cx);
        }
        cx.notify();
    }

    /// Opens a resource on a tab, as the GitOps page's Details button opens an
    /// Application on its Argo CD tab (`openGitOpsDetails` in `GitOpsSurface.svelte`).
    pub(super) fn open_resource_on(
        &mut self,
        resource: ResourceSummary,
        tab: Option<DetailTab>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.defer_leave(
            super::exec::LeaveIntent::Resource(Box::new(resource.clone()), tab),
            cx,
        ) {
            return;
        }
        if !self.can_leave(cx) {
            return;
        }
        let opened = self.opened_from(&resource);
        self.close_detail(cx);
        self.load_closed_detail(resource, tab, opened, window, cx);
    }

    /// Passive restoration fills an empty pane without cancelling a pending workspace review.
    /// `opened` is where closing these details goes back to.
    pub(super) fn load_closed_detail(
        &mut self,
        resource: ResourceSummary,
        tab: Option<DetailTab>,
        opened: super::table_return::TableReturn,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        debug_assert!(matches!(self.detail, Detail::Closed));
        self.table_scroll.opened = Some(opened);
        self.table_scroll.returned = None;
        self.visit_resource(&resource, cx);
        self.arrive_from_workload(&resource);
        let read = self.backend.details(resource.clone());
        let read = self.timings.measure("get_resource_details", read);
        let read = cx.spawn_in(window, async move |this, cx| {
            let result = read.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.settle_detail(result, window, cx);
                cx.notify();
            });
        });
        self.detail = Detail::Loading(Box::new(LoadingDetail {
            resource,
            tab,
            log_range: None,
            _read: read,
        }));
        cx.notify();
    }

    pub(super) fn mark_summary_stale(&mut self) {
        if let Detail::Ready(detail) = &mut self.detail {
            detail.summary_stale = true;
        }
    }

    /// Reads the open object again when the rollout diagnosis is ahead of its
    /// summary. The YAML and the other tabs keep what they read. One read runs at
    /// a time, and a change seen meanwhile is read after it. After a failed read,
    /// the next diagnosis tries again.
    pub(super) fn refresh_stale_summary(&mut self, cx: &mut Context<Self>) {
        let Detail::Ready(detail) = &mut self.detail else {
            return;
        };
        if !detail.summary_stale || detail.summary_read.is_some() {
            return;
        }
        detail.summary_stale = false;
        let read = self.backend.details(detail.data.summary.clone());
        let read = self.timings.measure("get_resource_details", read);
        detail.summary_read = Some(cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                // The detail owns this read, so it only settles the detail that started it.
                let Detail::Ready(detail) = &mut this.detail else {
                    return;
                };
                detail.summary_read = None;
                let Ok(data) = result else {
                    detail.summary_stale = true;
                    return;
                };
                // A recreated object has the same name. This detail stays with the one it opened.
                if details_uid(&data) == details_uid(&detail.data) {
                    detail.timeline_source = timeline_source(&data);
                    detail.data.summary = data.summary;
                    detail.data.metadata = data.metadata;
                    detail.data.status = data.status;
                    detail.data.detail_sections = data.detail_sections;
                    cx.notify();
                }
                this.refresh_stale_summary(cx);
            });
        }));
    }

    /// Replaces the loading panel with the read's result, then loads events and
    /// applies the tab `open_resource_on` requested, if the loaded resource shows it.
    fn settle_detail(
        &mut self,
        result: Result<ResourceDetailsFull, AppError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let loading = match std::mem::replace(&mut self.detail, Detail::Closed) {
            Detail::Loading(loading) => *loading,
            other => {
                self.detail = other;
                return;
            }
        };
        let LoadingDetail {
            resource,
            tab,
            log_range,
            ..
        } = loading;
        // The Logs tab starts its stream as it opens, so it opens once the period is set.
        let logs = log_range.is_some() && tab == Some(DetailTab::Logs);
        self.show_loaded_detail(resource, tab.filter(|_| !logs), result, window, cx);
        if let Detail::Ready(detail) = &mut self.detail {
            detail.set_period(log_range);
            if logs && available(DetailTab::Logs, &detail.data.summary) {
                self.set_tab(DetailTab::Logs, window, cx);
            }
        }
    }

    pub(super) fn show_loaded_detail(
        &mut self,
        resource: ResourceSummary,
        tab: Option<DetailTab>,
        result: Result<ResourceDetailsFull, AppError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.detail = match result {
            Ok(data) => {
                let mut detail = ResourceDetail::new(data, window, cx);
                detail.listed_uid = resource.uid.clone();
                detail.delivery = super::delivery_trace::Delivery::new(&detail);
                detail.profile = super::resource_profile::Profile::new(
                    &detail,
                    &self.persisted.disabled_profiles,
                );
                detail.consumers = super::source_consumers::Consumers::new(&detail);
                super::area::open_detail(&mut detail, window, cx);
                detail.flux_operations = super::flux_operations::FluxOperations::new(&detail);
                detail.opened_health = resource.health_assessment.clone();
                detail.events.default_open = self.persisted.preferences.expand_timeline_by_default;
                Detail::Ready(Box::new(detail))
            }
            Err(error) => Detail::Failed(Box::new(FailedDetail { resource, error })),
        };
        self.apply_yaml_defaults(cx, window);
        self.load_events(window, cx);
        self.load_storage(cx);
        self.read_gateway(cx);
        self.load_request_path(cx);
        self.load_diagnosis(window, cx);
        self.load_flux_automation(cx);
        if let Some(tab) = tab
            && let Detail::Ready(detail) = &mut self.detail
            && available(tab, &detail.data.summary)
        {
            if tab == DetailTab::Forward {
                // The opening read already supplied current Pod ports.
                detail.tab = tab;
            } else {
                self.set_tab(tab, window, cx);
            }
        }
        self.load_delivery(cx);
        self.load_consumers(cx);
        self.sync_detail_rollout(cx);
        self.load_profile(cx);
        self.load_detail_areas(cx);
    }
}
