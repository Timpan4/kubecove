//! The Metric history section of the Details tab: past usage from an external provider (ADR 0052).
//!
//! It is closed until the user opens it, and reads nothing before that. The state belongs to the
//! open detail, so closing it or opening another object drops the state and cancels its reads.

mod chart;
mod model;
mod view;

use super::Inspector;
use super::area;
use super::detail::{Detail, ResourceDetail};
use super::external_providers::chosen;
use super::request::Query;
use chart::Chart;
use gpui_kit::{Context, FocusHandle, Subscription, Window};
use kubecove_lib::models::{
    ExternalProviderKind, ExternalProviderList, ExternalProviderProfile, MetricHistory as Answer,
    MetricHistoryRequest, MetricTarget, MetricTemplate, ResourceSummary,
};
use model::{Plot, Range, TEMPLATES};
use std::collections::HashMap;
use std::rc::Rc;

struct Shown {
    answer: Answer,
    /// One for each result, in order. `None` without a sample.
    charts: Vec<Option<Rc<Chart>>>,
    colors: HashMap<String, usize>,
}

impl Shown {
    fn new(answer: Answer) -> Self {
        let colors = model::color_slots(&answer.results);
        let charts = answer
            .results
            .iter()
            .map(|result| Plot::new(result, &colors).map(Chart::new))
            .collect();
        Self {
            answer,
            charts,
            colors,
        }
    }
}

pub(super) struct MetricHistory {
    /// The open object, with the UID the user opened.
    target: ResourceSummary,
    open: bool,
    range: Range,
    /// The provider the user chose. Otherwise the first one answers.
    provider: Option<String>,
    providers: Query<ExternalProviderList>,
    /// The provider that `history` belongs to.
    source: Option<String>,
    history: Query<Shown>,
    /// The step being read in one chart. Without one the lists show each last sample.
    read: Option<(MetricTemplate, usize)>,
    focus: Vec<(MetricTemplate, FocusHandle)>,
    _blur: Vec<Subscription>,
}

impl MetricHistory {
    /// `None` for an object without this section. A CronJob runs no Pods itself: its Jobs do.
    pub(super) fn new(
        detail: &ResourceDetail,
        window: &mut Window,
        cx: &mut Context<Inspector>,
    ) -> Option<Self> {
        let target =
            area::target(detail, area::WORKLOADS).filter(|target| target.kind != "CronJob")?;
        let focus: Vec<_> = TEMPLATES
            .into_iter()
            .map(|template| (template, cx.focus_handle().tab_stop(true)))
            .collect();
        let blur = focus
            .iter()
            .map(|(template, focus)| {
                let template = *template;
                cx.on_blur(focus, window, move |this, _, cx| {
                    this.read_metric_step(template, None, cx);
                })
            })
            .collect();
        Some(Self {
            target,
            open: false,
            range: Range::SixHours,
            provider: None,
            providers: Query::default(),
            source: None,
            history: Query::default(),
            read: None,
            focus,
            _blur: blur,
        })
    }

    fn chosen(&self) -> Option<&ExternalProviderProfile> {
        chosen(
            self.providers.data()?,
            ExternalProviderKind::Prometheus,
            self.provider.as_deref(),
        )
    }

    /// Another range or provider never shows under the labels of the last one.
    fn forget(&mut self) {
        self.history = Query::default();
        self.source = None;
        self.read = None;
    }
}

impl Inspector {
    fn metric_history_mut(&mut self) -> Option<&mut MetricHistory> {
        match &mut self.detail {
            Detail::Ready(detail) => detail.metric_history.as_mut(),
            _ => None,
        }
    }

    /// Runs when the Details tab opens on the object, and when the user returns to it. A read that
    /// was stopped starts again, and only in an open section.
    pub(super) fn load_metric_history(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.metric_history_mut() else {
            return;
        };
        if !state.open {
            return;
        }
        if state.providers.pending() {
            if !state.providers.fetching() {
                self.read_history_providers(cx);
            }
        } else if state.history.pending() && !state.history.fetching() {
            self.read_metric_history(cx);
        }
    }

    fn toggle_metric_history(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.metric_history_mut() else {
            return;
        };
        state.open = !state.open;
        if !state.open {
            state.providers.cancel();
            state.history.cancel();
            state.read = None;
        }
        self.load_metric_history(cx);
        cx.notify();
    }

    /// A provider of `context` was added or removed.
    pub(super) fn history_providers_changed(&mut self, context: &str, cx: &mut Context<Self>) {
        let Some(state) = self.metric_history_mut() else {
            return;
        };
        if state.target.cluster != context {
            return;
        }
        if state.open {
            self.read_history_providers(cx);
        } else {
            state.providers = Query::default();
        }
    }

    fn read_history_providers(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.metric_history_mut() else {
            return;
        };
        let context = state.target.cluster.clone();
        let read = self.list_providers(context);
        let task = cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                // The detail owns this read, so it only settles the detail that started it.
                let Some(state) = this.metric_history_mut() else {
                    return;
                };
                state.providers.settle(result);
                let provider = state.chosen().map(|provider| provider.id.clone());
                if provider.is_none() || provider != state.source {
                    state.forget();
                    if provider.is_some() {
                        this.read_metric_history(cx);
                    }
                } else if state.history.pending() && !state.history.fetching() {
                    this.read_metric_history(cx);
                }
                cx.notify();
            });
        });
        if let Some(state) = self.metric_history_mut() {
            state.providers.start(task);
        }
        cx.notify();
    }

    /// Reads the chosen provider for the chosen range. What shows stays until the answer comes.
    fn read_metric_history(&mut self, cx: &mut Context<Self>) {
        let source = self.session_env_var();
        let Some(state) = self.metric_history_mut() else {
            return;
        };
        let Some(provider) = state.chosen().map(|provider| provider.id.clone()) else {
            return;
        };
        let request = MetricHistoryRequest {
            provider_id: provider.clone(),
            cluster_context: state.target.cluster.clone(),
            target: MetricTarget {
                kind: state.target.kind.clone(),
                namespace: state.target.namespace.clone().unwrap_or_default(),
                name: state.target.name.clone(),
            },
            templates: TEMPLATES.to_vec(),
            window: state.range.window(chrono::Utc::now().timestamp()),
            kubeconfig_env_var: source,
        };
        state.source = Some(provider);
        let read = self
            .timings
            .measure("get_metric_history", self.backend.metric_history(request));
        let task = cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                let Some(state) = this.metric_history_mut() else {
                    return;
                };
                state.read = None;
                state.history.settle(result.map(Shown::new));
                cx.notify();
            });
        });
        if let Some(state) = self.metric_history_mut() {
            state.history.start(task);
        }
        cx.notify();
    }

    fn choose_metric_range(&mut self, range: Range, cx: &mut Context<Self>) {
        let Some(state) = self.metric_history_mut() else {
            return;
        };
        if state.range == range {
            return;
        }
        state.range = range;
        state.forget();
        self.read_metric_history(cx);
    }

    fn choose_history_provider(&mut self, provider: String, cx: &mut Context<Self>) {
        let Some(state) = self.metric_history_mut() else {
            return;
        };
        if state.source.as_ref() == Some(&provider) {
            return;
        }
        state.provider = Some(provider);
        state.forget();
        self.read_metric_history(cx);
    }

    fn read_metric_step(
        &mut self,
        template: MetricTemplate,
        step: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.metric_history_mut() else {
            return;
        };
        let read = step.map(|step| (template, step));
        // Leaving one chart does not stop the reading of another.
        if state.read == read
            || (read.is_none() && state.read.is_some_and(|(shown, _)| shown != template))
        {
            return;
        }
        state.read = read;
        cx.notify();
    }
}
