//! The section with its controls, and one group for each metric. `MetricHistory.svelte`.

use super::chart::{self, Chart};
use super::model::{self, Range};
use super::{MetricHistory, Shown};
use crate::inspector::Inspector;
use crate::inspector::detail::ResourceDetail;
use crate::inspector::external_providers::controls as external;
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui;
use gpui_kit::{
    AnyElement, Context, FocusHandle, KeyDownEvent, MouseMoveEvent, Role, SharedString, div,
    prelude::*, px,
};
use kubecove_lib::models::{
    AppErrorKind, MetricHistoryResult, MetricWindow, RbacAccessReviewTarget, ResourceSummary,
};
use std::collections::HashMap;
use std::rc::Rc;

impl Inspector {
    pub(in crate::inspector) fn metric_history_section(
        &self,
        detail: &ResourceDetail,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let state = detail.metric_history.as_ref()?;
        let mut body = vec![external::disclosure(
            "metric-history-toggle".into(),
            "Metric history",
            state.open,
            |this, cx| this.toggle_metric_history(cx),
            cx,
        )];
        if state.open {
            body.extend(self.metric_history_body(state, cx));
        }
        Some(external::region("Metric history", body))
    }

    fn metric_history_body(
        &self,
        state: &MetricHistory,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let context = &state.target.cluster;
        let list = state.providers.data();
        let provider = state.chosen();
        let mut controls = Vec::new();
        if let Some((list, provider)) = list.zip(provider) {
            controls.push(external::radio_group(
                "metric-history-range",
                "Time range",
                Range::ALL
                    .into_iter()
                    .map(|range| (range, range.label().into()))
                    .collect(),
                &state.range,
                |this, range, _, cx| this.choose_metric_range(range, cx),
                cx,
            ));
            controls.extend(external::provider_choice(
                "metric-history-provider",
                list,
                provider,
                |this, provider, _, cx| this.choose_history_provider(provider, cx),
                cx,
            ));
        } else if list.is_some() {
            controls.push(external::note(
                "metric-history-none",
                format!("No metrics provider is registered for {context}."),
            ));
        }
        controls.push(external::section_actions(
            "metric-history",
            context.clone(),
            provider.map(|_| state.history.fetching()),
            |this, cx| this.read_metric_history(cx),
            cx,
        ));
        let mut body = vec![external::controls(controls)];
        if let Some(error) = state
            .providers
            .failure()
            .or(state.providers.refresh_error())
        {
            body.push(external::read_error(
                "metric-history-providers-error",
                "Metrics providers could not be read",
                error,
                state.providers.fetching(),
                |this, cx| this.read_history_providers(cx),
                cx,
            ));
        }
        if let Some(provider) = provider {
            body.push(external::note(
                "metric-history-caption",
                format!(
                    "Stored samples from {}. The live usage above comes from metrics-server.",
                    provider.name
                ),
            ));
            if let Some(error) = state.history.failure().or(state.history.refresh_error()) {
                body.push(external::read_error(
                    "metric-history-error",
                    "Metric history could not be read",
                    error,
                    state.history.fetching(),
                    |this, cx| this.read_metric_history(cx),
                    cx,
                ));
                if error.kind == AppErrorKind::Forbidden {
                    body.push(self.pods_permission(&state.target, cx));
                }
            }
            if let Some(shown) = state.history.data() {
                body.extend(self.metric_charts(state, shown, cx));
            }
        }
        let pending = (state.providers.pending() && state.providers.fetching())
            || (state.history.pending() && state.history.fetching());
        if self.loading.phase("metric-history", pending).shown() {
            body.push(external::note(
                "metric-history-loading",
                "Loading metric history…",
            ));
        }
        body
    }

    /// The Pods come from Kubernetes with the user's own access.
    fn pods_permission(&self, target: &ResourceSummary, cx: &mut Context<Self>) -> AnyElement {
        let cluster = target.cluster.clone();
        let review = RbacAccessReviewTarget::Resource {
            verb: "list".into(),
            resource: "pods".into(),
            api_group: String::new(),
            namespace: target.namespace.clone(),
            subresource: None,
            name: None,
        };
        let inspect = external::small_button(
            "metric-history-permission".into(),
            "Inspect required permission",
            false,
            move |this, window, cx| {
                this.inspect_permission(cluster.clone(), review.clone(), window, cx);
            },
            cx,
        );
        div().flex().child(inspect).into_any_element()
    }

    fn metric_charts(
        &self,
        state: &MetricHistory,
        shown: &Shown,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let answer = &shown.answer;
        let message = answer
            .message
            .as_ref()
            .map(|message| external::note("metric-history-message", message.clone()));
        let charts = answer
            .results
            .iter()
            .zip(&shown.charts)
            .map(|(result, chart)| {
                let read = state
                    .read
                    .filter(|(template, _)| *template == result.template)
                    .map(|(_, step)| step.min(model::last_step(result)));
                let focus = state
                    .focus
                    .iter()
                    .find(|(template, _)| *template == result.template)
                    .map(|(_, focus)| focus);
                self.metric_group(
                    result,
                    chart.as_ref().zip(focus),
                    answer.window,
                    &shown.colors,
                    read,
                    cx,
                )
            });
        message
            .into_iter()
            .chain(charts.collect::<Vec<_>>())
            .collect()
    }

    fn metric_group(
        &self,
        result: &MetricHistoryResult,
        chart: Option<(&Rc<Chart>, &FocusHandle)>,
        window: MetricWindow,
        colors: &HashMap<String, usize>,
        read: Option<usize>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let title = model::title(result.template);
        let id = format!("metric-group:{title}");
        let mut group = div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap(px(6.))
            .pt(px(8.))
            .border_t_1()
            .border_color(Tokens::border())
            .id(SharedString::from(id.clone()))
            .test_support()
            .role(Role::Group)
            .aria_label(title)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_x(px(12.))
                    .child(ui::medium(ui::xs(title)))
                    .child(external::coverage_badge(
                        format!("metric-coverage:{title}"),
                        result.coverage,
                    )),
            );
        if let Some(message) = &result.message {
            group = group.child(external::note(
                format!("metric-message:{title}"),
                message.clone(),
            ));
        }
        if let Some((chart, focus)) = chart {
            group = group.child(self.metric_chart(result, chart, focus, window, read, cx));
        }
        if !result.series.is_empty() {
            let rows = result.series.iter().map(|series| {
                let name = model::series_name(series);
                let sample = model::sample_text(series, result.unit, read);
                let slot = colors.get(&name).copied().unwrap_or(0);
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .min_w_0()
                    .gap(px(8.))
                    .id(SharedString::from(format!("metric-series:{title}:{name}")))
                    .test_support()
                    .role(Role::ListItem)
                    .aria_label(format!("{name}: {sample}"))
                    .child(
                        div()
                            .flex_none()
                            .w(px(12.))
                            .h(px(2.))
                            .rounded_full()
                            .bg(chart::color(slot)),
                    )
                    .child(ui::xs(name).flex_1().min_w_0().truncate())
                    .child(ui::muted(ui::xs(sample)).flex_none())
            });
            group = group.child(
                div()
                    .id(SharedString::from(format!("metric-list:{title}")))
                    .test_support()
                    .role(Role::List)
                    .aria_label(format!("{title} series"))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .max_h(px(128.))
                    .overflow_y_scroll()
                    .children(rows),
            );
        }
        if result.truncated {
            group = group.child(external::note(
                format!("metric-truncated:{title}"),
                "More series match than are shown.",
            ));
        }
        group.into_any_element()
    }

    fn metric_chart(
        &self,
        result: &MetricHistoryResult,
        chart: &Rc<Chart>,
        focus: &FocusHandle,
        window: MetricWindow,
        read: Option<usize>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let template = result.template;
        let title = model::title(template);
        let timezone = self.persisted.preferences.timestamp_timezone;
        let time = |seconds| external::time_text(seconds, timezone);
        let last = chart.plot.last;
        let at = match read {
            Some(step) => time(window.start + step as i64 * i64::from(window.step_seconds)),
            None => "Last sample".to_owned(),
        };
        let spoken: Vec<_> = result
            .series
            .iter()
            .map(|series| {
                format!(
                    "{} {}",
                    model::series_name(series),
                    model::sample_text(series, result.unit, read)
                )
            })
            .collect();
        let ends = |left: String, right: String| {
            div()
                .flex()
                .flex_wrap()
                .justify_between()
                .gap_x(px(8.))
                .child(ui::muted(ui::xs(left)))
                .child(ui::muted(ui::xs(right)))
        };
        let hovered = chart.clone();
        let slider = div()
            .id(SharedString::from(format!("metric-chart:{title}")))
            .test_support()
            .track_focus(focus)
            .role(Role::Slider)
            .aria_label(format!("{title} samples"))
            .aria_numeric_value(read.unwrap_or(last) as f64)
            .aria_value(format!("{at}: {}", spoken.join(", ")))
            .cursor_crosshair()
            .rounded(px(4.))
            .border_1()
            .border_color(gpui_kit::transparent_black())
            .bg(Tokens::card().opacity(0.6))
            .focus_visible(|style| style.border_color(Tokens::ring()))
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                if let Some(step) = hovered.step_at(event.position.x) {
                    this.read_metric_step(template, Some(step), cx);
                }
            }))
            .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                if !over {
                    this.read_metric_step(template, None, cx);
                }
            }))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                let keys = &event.keystroke;
                if keys.modifiers.modified() {
                    return;
                }
                if let Some(step) = model::step_for_key(&keys.key, read, last) {
                    this.read_metric_step(template, Some(step), cx);
                    cx.stop_propagation();
                }
            }))
            .child(chart.element(read));
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(ends(model::format(chart.plot.max, result.unit), at))
            .child(slider)
            .child(ends(time(window.start), time(window.end)))
            .children(
                chart
                    .plot
                    .reference_texts
                    .iter()
                    .enumerate()
                    .map(|(index, text)| {
                        external::note(format!("metric-reference:{title}:{index}"), text.clone())
                    }),
            )
            .into_any_element()
    }
}
