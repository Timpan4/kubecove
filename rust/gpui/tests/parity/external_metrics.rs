//! Historical metrics and cost from external providers (ADRs 0052 and 0053).
use super::*;
use gpui_kit::test::ElementSnapshot;
use gpui_kit::{App, ElementId, Role, Window};

const HISTORY: &str = "area-section:Metric history";
const COST: &str = "area-section:Cost allocation";
const WORKLOAD_COST: &str = "area-section:Workload cost";
const DIALOG: &str = "metrics-providers-dialog";
const DETAIL: &str = "detail-body";

/// Applies a step that changes or counts what the fixture saw, before the window acts.
pub(super) fn prepare(backend: &Fixture, step: &Value) {
    let metrics = &backend.areas.external_metrics;
    match string(step, "action") {
        "configureExternalMetrics" => metrics.configure(string(step, "state")),
        "expectExternalMetricsQueries" => {
            assert_eq!(metrics.queries(), number(step, "count"), "provider queries");
        }
        _ => {}
    }
}

fn name(element: &ElementSnapshot) -> String {
    match element.path().last() {
        Some(ElementId::Name(name)) => name.to_string(),
        _ => String::new(),
    }
}

/// The labels of the elements inside `scope` whose ID starts with `prefix`, in render order.
fn labels(window: &Window, scope: &'static str, prefix: &str) -> Vec<String> {
    window
        .elements()
        .iter()
        .filter(|element| {
            name(element).starts_with(prefix)
                && element.path().contains(&ElementId::Name(scope.into()))
        })
        .map(|element| element.label().unwrap_or_default().to_owned())
        .collect()
}

fn expect_text(window: &mut Window, scope: &'static str, text: &str) {
    assert!(
        !window.within(scope).find_all_by_label(text).is_empty(),
        "{scope} does not show {text:?}"
    );
}

fn click(window: &mut Window, anchor: &str, id: &str, cx: &mut App) {
    reveal(window, anchor, id, cx);
    window.click(id.to_owned(), cx);
}

/// Clicks inside the dialog, whose content can be longer than the window.
fn click_provider(window: &mut Window, id: String, cx: &mut App) {
    locate::click_in(window, "metrics-providers-scroll", id.into(), cx);
}

fn open(window: &mut Window, anchor: &str, section: &str, cx: &mut App) {
    let toggle = format!("{section}-toggle");
    reveal(window, anchor, &toggle, cx);
    assert_eq!(window.find(toggle.clone()).role(), Some(Role::Button));
    assert!(
        window.try_find(format!("{section}-manage")).is_none(),
        "{section} is already open"
    );
    window.click(toggle, cx);
}

/// The ID of the provider named `name` in the dialog.
fn provider(window: &mut Window, shown: &str) -> String {
    let group = window
        .within(DIALOG)
        .find_all_by_label(shown)
        .into_iter()
        .map(|element| name(&element))
        .find_map(|id| id.strip_prefix("metrics-provider:").map(str::to_owned));
    group.unwrap_or_else(|| panic!("no provider {shown}"))
}

/// The cells of one row of a cost table, in column order.
fn cost_cells(window: &mut Window, section: &str, row: &str) -> Vec<String> {
    let viewport =
        (section == "workload-cost").then(|| window.find("workload-cost-scroll").bounds());
    (0..4)
        .map(|column| {
            let cell = window.find(format!("{section}-cell:{row}:{column}"));
            if let Some(viewport) = viewport {
                let bounds = cell.bounds();
                assert!(
                    bounds.left() >= viewport.left()
                        && bounds.right() <= viewport.right()
                        && bounds.right() > bounds.left(),
                    "workload cost column {column} is clipped"
                );
            }
            cell.label().unwrap_or_default().to_owned()
        })
        .collect()
}

fn expect_history(window: &mut Window, step: &Value) {
    let metric = string(step, "metric");
    let coverage = window.find(format!("metric-coverage:{metric}"));
    assert_eq!(coverage.label(), Some(string(step, "coverage")), "{metric}");
    if let Some(message) = step["message"].as_str() {
        let shown = window.find(format!("metric-message:{metric}"));
        assert_eq!(shown.label(), Some(message), "{metric}");
    }
    if step["series"].is_array() {
        let shown = labels(window, HISTORY, &format!("metric-series:{metric}:"));
        assert_eq!(shown, strings(step, "series"), "{metric}");
    }
}

fn expect_provider(window: &mut Window, step: &Value) {
    let shown = string(step, "name");
    let id = provider(window, shown);
    let endpoint = window.find(format!("metrics-provider-endpoint:{id}"));
    assert_eq!(endpoint.label(), Some(string(step, "endpoint")));
    let managed = step["managed"] == true;
    let note = window.try_find(format!("metrics-provider-managed:{id}"));
    assert_eq!(note.is_some(), managed, "{shown} managed");
    let remove = window.try_find(format!("metrics-provider-remove:{id}"));
    assert_eq!(remove.is_none(), managed, "{shown} remove");
}

fn field(label: &str) -> &'static str {
    match label {
        "Name" => "metrics-provider-field:Name",
        "Namespace" => "metrics-provider-field:Namespace",
        "Service" => "metrics-provider-field:Service",
        "Port" => "metrics-provider-field:Port",
        "Path prefix" => "metrics-provider-field:Path prefix",
        "URL" => "metrics-provider-field:URL",
        "Username" => "metrics-provider-field:Username",
        "Token" => "metrics-provider-field:Token",
        "Password" => "metrics-provider-field:Password",
        "Cluster labels" => "metrics-provider-field:Cluster labels",
        _ => panic!("unknown provider field {label}"),
    }
}

/// The providers are configured and counted in `prepare`.
fn act_history(window: &mut Window, cx: &mut App, step: &Value) -> bool {
    match string(step, "action") {
        "configureExternalMetrics" | "expectExternalMetricsQueries" => {}
        "openMetricHistory" => open(window, DETAIL, "metric-history", cx),
        "expectMetricHistoryText" => expect_text(window, HISTORY, string(step, "text")),
        "expectMetricHistory" => expect_history(window, step),
        "expectMetricHistoryError" => {
            let error = window.find("metric-history-error");
            assert_eq!(error.role(), Some(Role::Alert));
            assert_eq!(error.description(), Some(string(step, "text")));
            assert!(
                labels(window, HISTORY, "metric-group:").is_empty(),
                "metrics show although the Pods could not be read"
            );
        }
        "chooseMetricRange" => {
            let id = format!("metric-history-range:{}", string(step, "range"));
            click(window, DETAIL, &id, cx);
        }
        "readMetricSample" => {
            let id = format!("metric-chart:{}", string(step, "metric"));
            reveal(window, DETAIL, &id, cx);
            resource_table::tab_to(window, id.clone(), cx);
            window.press("end", cx);
            let back = number(step, "back");
            // The handler reads the step of the last frame.
            for key in (0..back / 10)
                .map(|_| "pageup")
                .chain((0..back % 10).map(|_| "left"))
            {
                window.render_frame(cx);
                window.press(key, cx);
            }
        }
        _ => return false,
    }
    true
}

fn act_providers(window: &mut Window, cx: &mut App, step: &Value) -> bool {
    match string(step, "action") {
        "openMetricsProviders" => {
            let (anchor, id) = if window.try_find("metric-history-manage").is_some() {
                (DETAIL, "metric-history-manage")
            } else if window.try_find("workload-cost-manage").is_some() {
                (DETAIL, "workload-cost-manage")
            } else {
                ("page", "cost-manage")
            };
            click(window, anchor, id, cx);
        }
        "closeMetricsProviders" => window.click("metrics-providers-done", cx),
        "expectMetricsProviders" => {
            let expected = strings(step, "providers");
            assert_eq!(labels(window, DIALOG, "metrics-provider:"), expected);
            let empty = window.try_find("metrics-providers-empty").is_some();
            assert_eq!(empty, expected.is_empty());
        }
        "expectSettingsProviders" => {
            assert!(window.try_find(DIALOG).is_none());
            let shown: Vec<_> = window
                .elements()
                .iter()
                .filter(|element| name(element).starts_with("metrics-provider:"))
                .map(|element| element.label().unwrap_or_default().to_owned())
                .collect();
            assert_eq!(shown, strings(step, "providers"));
        }
        "expectMetricsProvider" => expect_provider(window, step),
        "checkMetricsProvider" => {
            let id = provider(window, string(step, "name"));
            click_provider(window, format!("metrics-provider-check:{id}"), cx);
        }
        "expectMetricsProviderCheck" => {
            let id = provider(window, string(step, "name"));
            let status = window.find(format!("metrics-provider-status:{id}"));
            assert_eq!(status.role(), Some(Role::Status));
            assert_eq!(status.label(), Some(string(step, "state")));
            assert_eq!(status.description(), Some(string(step, "message")));
        }
        "removeMetricsProvider" => {
            let id = provider(window, string(step, "name"));
            click_provider(window, format!("metrics-provider-remove:{id}"), cx);
        }
        "addMetricsProvider" => click_provider(window, "metrics-providers-add".into(), cx),
        "expectMetricsProviderUrlOffered" => {
            let connection = labels(window, DIALOG, "metrics-provider-option:Connection:");
            assert!(connection.contains(&"Kubernetes Service".to_owned()));
            assert_eq!(
                connection.contains(&"URL".to_owned()),
                step["offered"] == true
            );
        }
        "chooseMetricsProviderOption" => {
            let id = format!(
                "metrics-provider-option:{}:{}",
                string(step, "field"),
                string(step, "value")
            );
            click_provider(window, id, cx);
        }
        "fillMetricsProviderField" => {
            let id = field(string(step, "field"));
            // The click scrolls the field into view and focuses it.
            click_provider(window, id.into(), cx);
            window.render_frame(cx);
            replace_text(window, cx, id, string(step, "value"));
        }
        "saveMetricsProvider" => click_provider(window, "metrics-provider-save".into(), cx),
        _ => return false,
    }
    true
}

fn act_cost(window: &mut Window, cx: &mut App, step: &Value) -> bool {
    match string(step, "action") {
        "openCostAllocation" => open(window, "page", "cost", cx),
        "expectCostText" => expect_text(window, COST, string(step, "text")),
        "expectCostRow" => assert_eq!(
            cost_cells(window, "cost", string(step, "name")),
            strings(step, "cells")
        ),
        "groupCostBy" => {
            let id = format!("cost-grouping:{}", string(step, "grouping"));
            click(window, "page", &id, cx);
        }
        "openWorkloadCost" => open(window, DETAIL, "workload-cost", cx),
        "expectWorkloadCostText" => expect_text(window, WORKLOAD_COST, string(step, "text")),
        "expectWorkloadCost" => {
            let row = string(step, "name");
            assert_eq!(labels(window, WORKLOAD_COST, "workload-cost-row:"), [row]);
            assert_eq!(
                cost_cells(window, "workload-cost", row),
                strings(step, "cells")
            );
        }
        _ => return false,
    }
    true
}

pub(super) fn act(window: &mut Window, cx: &mut App, step: &Value) -> bool {
    act_history(window, cx, step) || act_providers(window, cx, step) || act_cost(window, cx, step)
}
