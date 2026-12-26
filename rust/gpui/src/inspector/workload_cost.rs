//! What OpenCost allocates (ADR 0053): "Cost allocation" in the workspace overview, and "Workload
//! cost" in the Details tab of a workload. Both are closed until the user opens them, and read
//! nothing before that. An amount that is missing always reads as missing, never as zero.

mod model;
mod view;

use super::area;
use super::detail::{Detail, ResourceDetail};
use super::external_providers::chosen;
use super::request::Query;
use super::{Inspector, Page};
use gpui_kit::{Context, Window};
use kubecove_lib::models::{
    CostAllocation, CostAllocationRequest, CostGrouping, ExternalProviderKind,
    ExternalProviderList, ExternalProviderProfile, MetricTarget, ResourceSummary,
};
use model::Range;

/// Where a report shows. The overview has one, and each open detail its own.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    Overview,
    Detail,
}

struct Report {
    context: String,
    /// Empty asks for the whole cluster.
    namespaces: Vec<String>,
    grouping: CostGrouping,
    /// The object the cost is shown for, whose owners are asked for too.
    workload: Option<MetricTarget>,
    open: bool,
    range: Range,
    /// The provider the user chose. Otherwise the first one answers.
    provider: Option<String>,
    providers: Query<ExternalProviderList>,
    /// The provider that `cost` belongs to.
    source: Option<String>,
    cost: Query<CostAllocation>,
}

impl Report {
    fn new(context: String, namespaces: Vec<String>, grouping: CostGrouping) -> Self {
        Self {
            context,
            namespaces,
            grouping,
            workload: None,
            open: false,
            range: Range::Day,
            provider: None,
            providers: Query::default(),
            source: None,
            cost: Query::default(),
        }
    }

    fn chosen(&self) -> Option<&ExternalProviderProfile> {
        chosen(
            self.providers.data()?,
            ExternalProviderKind::OpenCost,
            self.provider.as_deref(),
        )
    }

    /// Another range, grouping or provider never shows under the labels of the last one.
    fn forget(&mut self) {
        self.cost = Query::default();
        self.source = None;
    }

    fn stop(&mut self) {
        self.providers.cancel();
        self.cost.cancel();
    }
}

/// The scope that the overview reports on.
#[derive(Clone, Default, PartialEq, Eq)]
struct Scope {
    contexts: Vec<String>,
    namespaces: Vec<String>,
    kubeconfig: Option<String>,
}

/// The state of "Cost allocation". It starts over when the workspace changes.
#[derive(Default)]
pub(super) struct CostOverview {
    scope: Scope,
    report: Option<Report>,
}

pub(super) struct WorkloadCost {
    /// The open object, with the UID the user opened.
    target: ResourceSummary,
    report: Report,
}

impl WorkloadCost {
    /// `None` for an object without this section.
    pub(super) fn new(
        detail: &ResourceDetail,
        _window: &mut Window,
        _cx: &mut Context<Inspector>,
    ) -> Option<Self> {
        let target = area::target(detail, area::WORKLOADS)?;
        let namespaces = target.namespace.iter().cloned().collect();
        let mut report = Report::new(target.cluster.clone(), namespaces, CostGrouping::Workload);
        report.workload = Some(MetricTarget {
            kind: target.kind.clone(),
            namespace: target.namespace.clone().unwrap_or_default(),
            name: target.name.clone(),
        });
        Some(Self { target, report })
    }
}

impl Inspector {
    fn cost_report(&mut self, place: Place) -> Option<&mut Report> {
        match place {
            Place::Overview => self.overview_ui.cost.report.as_mut(),
            Place::Detail => match &mut self.detail {
                Detail::Ready(detail) => detail.workload_cost.as_mut().map(|cost| &mut cost.report),
                _ => None,
            },
        }
    }

    /// Runs when the Details tab opens on the object, and when the user returns to it.
    pub(super) fn load_workload_cost(&mut self, cx: &mut Context<Self>) {
        self.load_cost(Place::Detail, cx);
    }

    /// Runs when a page opens and when the scope changes or refreshes.
    pub(super) fn sync_cost_allocation(&mut self, cx: &mut Context<Self>) {
        let scope = Scope {
            contexts: self.workspace_contexts(),
            namespaces: self.workspace_namespaces(),
            kubeconfig: self.session_env_var(),
        };
        if !self.workspace_open() {
            self.reset_cost_allocation();
            return;
        }
        if self.overview_ui.cost.report.is_none() || self.overview_ui.cost.scope != scope {
            let context = scope.contexts.first().cloned().unwrap_or_default();
            let namespaces = scope.namespaces.clone();
            self.overview_ui.cost = CostOverview {
                scope,
                report: Some(Report::new(context, namespaces, CostGrouping::Namespace)),
            };
        }
        if self.page == Page::Overview {
            self.load_cost(Place::Overview, cx);
        } else if let Some(report) = self.cost_report(Place::Overview) {
            report.stop();
        }
    }

    pub(super) fn reset_cost_allocation(&mut self) {
        self.overview_ui.cost = CostOverview::default();
    }

    /// Starts what an open report still has to read.
    fn load_cost(&mut self, place: Place, cx: &mut Context<Self>) {
        let Some(report) = self.cost_report(place) else {
            return;
        };
        if !report.open {
            return;
        }
        if report.providers.pending() {
            if !report.providers.fetching() {
                self.read_cost_providers(place, cx);
            }
        } else if report.cost.pending() && !report.cost.fetching() {
            self.read_cost(place, cx);
        }
    }

    fn toggle_cost(&mut self, place: Place, cx: &mut Context<Self>) {
        let Some(report) = self.cost_report(place) else {
            return;
        };
        report.open = !report.open;
        if !report.open {
            report.stop();
        }
        self.load_cost(place, cx);
        cx.notify();
    }

    /// A provider of `context` was added or removed.
    pub(super) fn cost_providers_changed(&mut self, context: &str, cx: &mut Context<Self>) {
        for place in [Place::Overview, Place::Detail] {
            let shown = place == Place::Detail || self.page == Page::Overview;
            let Some(report) = self.cost_report(place) else {
                continue;
            };
            if report.context != context {
                continue;
            }
            if report.open && shown {
                self.read_cost_providers(place, cx);
            } else {
                report.providers = Query::default();
            }
        }
    }

    fn read_cost_providers(&mut self, place: Place, cx: &mut Context<Self>) {
        let Some(report) = self.cost_report(place) else {
            return;
        };
        let context = report.context.clone();
        let read = self.list_providers(context);
        let task = cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                // The report owns this read, so it only settles the report that started it.
                let Some(report) = this.cost_report(place) else {
                    return;
                };
                report.providers.settle(result);
                let provider = report.chosen().map(|provider| provider.id.clone());
                if provider.is_none() || provider != report.source {
                    report.forget();
                    if provider.is_some() {
                        this.read_cost(place, cx);
                    }
                } else if report.cost.pending() && !report.cost.fetching() {
                    this.read_cost(place, cx);
                }
                cx.notify();
            });
        });
        if let Some(report) = self.cost_report(place) {
            report.providers.start(task);
        }
        cx.notify();
    }

    fn read_cost(&mut self, place: Place, cx: &mut Context<Self>) {
        let kubeconfig = self.session_env_var();
        let Some(report) = self.cost_report(place) else {
            return;
        };
        let Some(provider) = report.chosen().map(|provider| provider.id.clone()) else {
            return;
        };
        let (start, end) = report.range.window(chrono::Utc::now().timestamp());
        let request = CostAllocationRequest {
            provider_id: provider.clone(),
            cluster_context: report.context.clone(),
            namespaces: report.namespaces.clone(),
            grouping: report.grouping,
            workload: report.workload.clone(),
            start,
            end,
            kubeconfig_env_var: kubeconfig,
        };
        report.source = Some(provider);
        let read = self
            .timings
            .measure("get_cost_allocation", self.backend.cost_allocation(request));
        let task = cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(report) = this.cost_report(place) {
                    report.cost.settle(result);
                    cx.notify();
                }
            });
        });
        if let Some(report) = self.cost_report(place) {
            report.cost.start(task);
        }
        cx.notify();
    }

    /// Applies a choice of the user and reads again when it changes the question.
    fn choose_cost(
        &mut self,
        place: Place,
        change: impl FnOnce(&mut Report) -> bool,
        cx: &mut Context<Self>,
    ) {
        let Some(report) = self.cost_report(place) else {
            return;
        };
        if change(report) {
            report.forget();
            self.read_cost(place, cx);
        }
    }

    /// A provider belongs to one context, so another one starts over.
    fn choose_cost_context(&mut self, context: String, cx: &mut Context<Self>) {
        let Some(report) = self.cost_report(Place::Overview) else {
            return;
        };
        if report.context == context {
            return;
        }
        let mut next = Report::new(context, report.namespaces.clone(), report.grouping);
        next.open = report.open;
        next.range = report.range;
        *report = next;
        self.load_cost(Place::Overview, cx);
    }
}
