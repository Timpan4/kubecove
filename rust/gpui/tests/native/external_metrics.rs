//! Historical metrics and cost from external providers (ADRs 0052 and 0053). Failure modes: a
//! provider that is asked before the user opens a section, a read that outlives its section, samples
//! of one window under the labels of another, a gap that reads as a value, and a credential that is
//! sent twice or kept in the form.
use crate::argo::{scroll, step};
use crate::*;
use gpui_kit::test::TestEventExt;
use gpui_kit::{AnyWindowHandle, MouseButton};
use kubecove_lib::models::{
    CostAllocation, CostAllocationRequest, ExternalProviderList, ExternalProviderProfile,
    ExternalProviderRequest, ExternalProviderSaveRequest, MetricHistory, MetricHistoryRequest,
};
use std::sync::atomic::AtomicUsize;
use tokio::sync::oneshot;

const SERIES: &str = "metric-series:CPU:payments-api-0 / app";

#[derive(Default)]
pub(crate) struct ExternalMetricsControls {
    providers: Mutex<Vec<ExternalProviderProfile>>,
    lists: AtomicUsize,
    histories: Mutex<Vec<MetricHistoryRequest>>,
    costs: Mutex<Vec<CostAllocationRequest>>,
    saves: Mutex<Vec<ExternalProviderSaveRequest>>,
    /// Holds the answer to the next history read.
    history_gate: Mutex<Option<oneshot::Receiver<()>>>,
    /// Holds the answer to the next save.
    save_gate: Mutex<Option<oneshot::Receiver<()>>>,
    refuse_saves: AtomicBool,
}

async fn wait(gate: Option<oneshot::Receiver<()>>) {
    if let Some(gate) = gate {
        let _ = gate.await;
    }
}

fn provider(id: &str, kind: &str) -> ExternalProviderProfile {
    serde_json::from_value(json!({
        "id": id, "name": id, "kind": kind, "clusterContext": "mock-dev",
        "endpoint": {
            "type": "serviceProxy", "namespace": "monitoring", "service": id,
            "port": 9090, "scheme": "http",
        },
        "auth": "none", "credentialStored": false, "clusterLabels": {}, "managed": false,
    }))
    .unwrap()
}

impl ExternalMetricsControls {
    pub(crate) fn list(&self) -> Read<ExternalProviderList> {
        self.lists.fetch_add(1, Ordering::SeqCst);
        let providers = self.providers.lock().unwrap().clone();
        Box::pin(async move {
            Ok(ExternalProviderList {
                providers,
                url_allowed: true,
            })
        })
    }

    pub(crate) fn save(
        &self,
        request: ExternalProviderSaveRequest,
    ) -> Read<ExternalProviderProfile> {
        self.saves.lock().unwrap().push(request.clone());
        let gate = self.save_gate.lock().unwrap().take();
        if self.refuse_saves.load(Ordering::SeqCst) {
            return Box::pin(async move {
                wait(gate).await;
                Err(AppError::new(
                    "The secure store is locked.",
                    AppErrorKind::Validation,
                ))
            });
        }
        let mut saved = provider(&request.name, "prometheus");
        saved.endpoint = request.endpoint;
        self.providers.lock().unwrap().push(saved.clone());
        Box::pin(async move {
            wait(gate).await;
            Ok(saved)
        })
    }

    pub(crate) fn remove(&self, request: &ExternalProviderRequest) -> Read<()> {
        self.providers
            .lock()
            .unwrap()
            .retain(|provider| provider.id != request.provider_id);
        Box::pin(async { Ok(()) })
    }

    /// The step before the last one has no sample.
    pub(crate) fn history(&self, request: MetricHistoryRequest) -> Read<MetricHistory> {
        self.histories.lock().unwrap().push(request.clone());
        let gate = self.history_gate.lock().unwrap().take();
        let (start, step) = (request.window.start, i64::from(request.window.step_seconds));
        let history = json!({
            "providerId": request.provider_id, "providerName": request.provider_id,
            "target": request.target, "window": request.window, "pods": ["payments-api-0"],
            "results": [{
                "template": "cpuUsage", "unit": "cores", "coverage": "partial", "truncated": false,
                "series": [{
                    "pod": "payments-api-0", "container": "app",
                    "points": [
                        { "time": start, "value": 0.2 },
                        { "time": start + step, "value": null },
                        { "time": start + 2 * step, "value": 0.3 },
                    ],
                }],
            }],
        });
        Box::pin(async move {
            wait(gate).await;
            Ok(serde_json::from_value(history).unwrap())
        })
    }

    pub(crate) fn cost(&self, request: CostAllocationRequest) -> Read<CostAllocation> {
        self.costs.lock().unwrap().push(request.clone());
        let row = |name: &str| {
            json!({
                "namespace": "payments", "workloadKind": "deployment", "workloadName": name,
                "cpuCoreHours": 2.0, "memoryByteHours": null, "cost": null, "covered": 0.999,
            })
        };
        let cost = json!({
            "providerId": request.provider_id, "providerName": request.provider_id,
            "coverage": "partial", "start": request.start, "end": request.end,
            "rows": [row("payments-api"), row("payments-worker")], "idleCost": null, "gaps": [],
        });
        Box::pin(async move { Ok(serde_json::from_value(cost).unwrap()) })
    }
}

/// The `Backend` methods of `Controlled` that these controls answer.
macro_rules! controlled {
    () => {
        fn external_providers(
            &self,
            _request: kubecove_lib::models::ExternalProviderListRequest,
        ) -> Read<kubecove_lib::models::ExternalProviderList> {
            self.external_metrics.list()
        }
        fn save_external_provider(
            &self,
            request: kubecove_lib::models::ExternalProviderSaveRequest,
        ) -> Read<kubecove_lib::models::ExternalProviderProfile> {
            self.external_metrics.save(request)
        }
        fn remove_external_provider(
            &self,
            request: kubecove_lib::models::ExternalProviderRequest,
        ) -> Read<()> {
            self.external_metrics.remove(&request)
        }
        fn metric_history(
            &self,
            request: kubecove_lib::models::MetricHistoryRequest,
        ) -> Read<kubecove_lib::models::MetricHistory> {
            self.external_metrics.history(request)
        }
        fn cost_allocation(
            &self,
            request: kubecove_lib::models::CostAllocationRequest,
        ) -> Read<kubecove_lib::models::CostAllocation> {
            self.external_metrics.cost(request)
        }
    };
}
pub(crate) use controlled;

/// Opens the Details tab of the Deployment.
fn opened(
    cx: &mut TestAppContext,
    providers: Vec<ExternalProviderProfile>,
) -> (Arc<Controlled>, AnyWindowHandle) {
    let backend = Arc::new(Controlled::default());
    *backend.external_metrics.providers.lock().unwrap() = providers;
    let h = open(cx, backend.clone());
    step(cx, h, |w, cx| {
        w.click("resource:Deployment:payments:payments-api:mock-dev", cx);
    });
    (backend, h)
}

/// Clicks in the Details tab.
fn click(cx: &mut TestAppContext, h: AnyWindowHandle, id: &'static str) {
    step(cx, h, |w, cx| {
        scroll::reveal(w, "detail-body", id, cx);
        w.click(id, cx);
    });
}

/// Clicks in the providers dialog.
fn press(cx: &mut TestAppContext, h: AnyWindowHandle, id: &'static str) {
    step(cx, h, |w, cx| w.click(id, cx));
}

fn fill(cx: &mut TestAppContext, h: AnyWindowHandle, id: &'static str, text: &str) {
    press(cx, h, id);
    step(cx, h, |w, cx| w.input(text, cx));
}

fn expect_label(cx: &mut TestAppContext, h: AnyWindowHandle, id: &'static str, label: &str) {
    step(cx, h, |w, _| assert_eq!(w.find(id).label(), Some(label)));
}

fn expect_missing(cx: &mut TestAppContext, h: AnyWindowHandle, id: &'static str) {
    step(cx, h, |w, _| {
        assert!(w.try_find(id).is_none(), "{id} shows");
    });
}

#[gpui_kit::test]
fn no_provider_is_asked_before_a_section_opens(cx: &mut TestAppContext) {
    let (backend, h) = opened(
        cx,
        vec![
            provider("prometheus", "prometheus"),
            provider("opencost", "openCost"),
        ],
    );
    let metrics = &backend.external_metrics;
    assert_eq!(metrics.lists.load(Ordering::SeqCst), 0);
    click(cx, h, "metric-history-toggle");
    assert_eq!(metrics.histories.lock().unwrap().len(), 1);
    assert!(metrics.costs.lock().unwrap().is_empty());
    let request = metrics.histories.lock().unwrap()[0].clone();
    assert_eq!(request.provider_id, "prometheus");
    assert_eq!(request.window.end - request.window.start, 21_600);
}

#[gpui_kit::test]
fn a_gap_reads_as_no_sample_with_the_keyboard(cx: &mut TestAppContext) {
    let (_, h) = opened(cx, vec![provider("prometheus", "prometheus")]);
    click(cx, h, "metric-history-toggle");
    expect_label(cx, h, SERIES, "payments-api-0 / app: 0.3 cores");
    click(cx, h, "metric-history-refresh");
    step(cx, h, |w, cx| {
        for _ in 0..12 {
            if w.find("metric-chart:CPU").focused() == Some(true) {
                return;
            }
            w.press("tab", cx);
            w.render_frame(cx);
        }
        panic!("Tab does not reach the chart");
    });
    step(cx, h, |w, cx| w.press("left", cx));
    expect_label(cx, h, SERIES, "payments-api-0 / app: No sample");
    step(cx, h, |w, _| {
        let chart = w.find("metric-chart:CPU");
        assert!(chart.value().unwrap().ends_with("app No sample"));
    });
    step(cx, h, |w, cx| w.press("home", cx));
    expect_label(cx, h, SERIES, "payments-api-0 / app: 0.2 cores");
}

#[gpui_kit::test]
fn closing_the_section_cancels_its_read(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx, vec![provider("prometheus", "prometheus")]);
    let (send, gate) = oneshot::channel();
    *backend.external_metrics.history_gate.lock().unwrap() = Some(gate);
    click(cx, h, "metric-history-toggle");
    assert!(!send.is_closed());
    click(cx, h, "metric-history-toggle");
    assert!(send.is_closed(), "the read still runs");
    click(cx, h, "metric-history-toggle");
    expect_label(cx, h, SERIES, "payments-api-0 / app: 0.3 cores");
}

#[gpui_kit::test]
fn another_range_hides_the_samples_of_the_last_one(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx, vec![provider("prometheus", "prometheus")]);
    click(cx, h, "metric-history-toggle");
    let (send, gate) = oneshot::channel();
    *backend.external_metrics.history_gate.lock().unwrap() = Some(gate);
    click(cx, h, "metric-history-range:1 hour");
    expect_missing(cx, h, "metric-group:CPU");
    send.send(()).unwrap();
    cx.run_until_parked();
    expect_label(cx, h, SERIES, "payments-api-0 / app: 0.3 cores");
    let requests = backend.external_metrics.histories.lock().unwrap();
    let window = requests.last().unwrap().window;
    assert_eq!(
        (window.end - window.start, window.step_seconds),
        (3_600, 30)
    );
}

#[gpui_kit::test]
fn a_removed_provider_takes_its_samples_with_it(cx: &mut TestAppContext) {
    let (_, h) = opened(cx, vec![provider("prometheus", "prometheus")]);
    click(cx, h, "metric-history-toggle");
    click(cx, h, "metric-history-manage");
    press(cx, h, "metrics-provider-remove:prometheus");
    press(cx, h, "metrics-providers-done");
    expect_missing(cx, h, "metrics-providers-dialog");
    expect_missing(cx, h, "metric-group:CPU");
    expect_label(
        cx,
        h,
        "metric-history-none",
        "No metrics provider is registered for mock-dev.",
    );
}

#[gpui_kit::test]
fn a_secret_is_sent_once_and_leaves_the_form(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx, Vec::new());
    let metrics = &backend.external_metrics;
    metrics.refuse_saves.store(true, Ordering::SeqCst);
    click(cx, h, "metric-history-toggle");
    click(cx, h, "metric-history-manage");
    press(cx, h, "metrics-providers-add");
    fill(cx, h, "metrics-provider-field:Name", "team");
    press(cx, h, "metrics-provider-option:Connection:URL");
    fill(
        cx,
        h,
        "metrics-provider-field:URL",
        "https://metrics.example.test",
    );
    press(cx, h, "metrics-provider-option:Sign-in:Token");
    fill(cx, h, "metrics-provider-field:Token", "example-token");
    let (send, gate) = oneshot::channel();
    *metrics.save_gate.lock().unwrap() = Some(gate);
    step(cx, h, |w, cx| {
        let position = w.find("metrics-provider-save").bounds().center();
        w.pointer_move(position, None, cx);
        for _ in 0..2 {
            w.pointer_down(position, MouseButton::Left, cx);
            w.pointer_up(position, MouseButton::Left, cx);
        }
    });
    send.send(()).unwrap();
    cx.run_until_parked();
    let sent = metrics.saves.lock().unwrap().clone();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].secret.as_deref(), Some("example-token"));
    expect_label(
        cx,
        h,
        "metrics-provider-form-error",
        "The secure store is locked.",
    );
    // The form is still open without the token, so saving again asks for it.
    press(cx, h, "metrics-provider-save");
    expect_label(cx, h, "metrics-provider-form-error", "Enter the token.");
    assert_eq!(metrics.saves.lock().unwrap().len(), 1);
}

#[gpui_kit::test]
fn a_workload_without_a_price_shows_no_zero(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx, vec![provider("opencost", "openCost")]);
    click(cx, h, "workload-cost-toggle");
    let request = backend.external_metrics.costs.lock().unwrap()[0].clone();
    assert_eq!(request.namespaces, ["payments"]);
    const CELLS: [(&str, &str); 4] = [
        (
            "workload-cost-cell:payments / deployment payments-api:0",
            "2 core hours",
        ),
        (
            "workload-cost-cell:payments / deployment payments-api:1",
            "Not available",
        ),
        (
            "workload-cost-cell:payments / deployment payments-api:2",
            "Not available",
        ),
        (
            "workload-cost-cell:payments / deployment payments-api:3",
            "99%",
        ),
    ];
    for (cell, text) in CELLS {
        expect_label(cx, h, cell, text);
    }
    // Every column is in view at the default pane width, without scrolling sideways.
    step(cx, h, |w, _| {
        let pane = w.find("workload-cost-scroll").bounds();
        for (cell, _) in CELLS {
            let cell = w.find(cell).bounds();
            assert!(cell.left() >= pane.left() && cell.right() <= pane.right());
        }
    });
    expect_missing(
        cx,
        h,
        "workload-cost-row:payments / deployment payments-worker",
    );
}
