use super::super::history::{limited_window, read};
use super::super::transport::MAX_RESPONSE_BYTES;
use super::{Answer, CONTEXT, NOW, Query, TestStore, cluster};
use crate::models::{
    AppErrorKind, ExternalProviderKind, MetricCoverage, MetricHistory, MetricHistoryRequest,
    MetricTarget, MetricTemplate, MetricWindow,
};
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

const START: i64 = NOW - 240;

pub(super) fn request(provider_id: String, template: MetricTemplate) -> MetricHistoryRequest {
    MetricHistoryRequest {
        provider_id,
        cluster_context: CONTEXT.into(),
        target: MetricTarget {
            kind: "Deployment".into(),
            namespace: "shop".into(),
            name: "api".into(),
        },
        templates: vec![template],
        window: MetricWindow {
            start: START,
            end: NOW,
            step_seconds: 60,
        },
        kubeconfig_env_var: None,
    }
}

pub(super) fn series(labels: Value, values: Value) -> Value {
    json!({ "metric": labels, "values": values })
}

pub(super) fn matrix(result: &Value) -> Answer {
    let body = json!({
        "status": "success", "data": { "resultType": "matrix", "result": result }
    });
    (200, body.to_string())
}

pub(super) fn sample(namespace: &str, pod: &str) -> Value {
    json!({ "namespace": namespace, "pod": pod, "container": "app" })
}

pub(super) fn full(value: &str) -> Value {
    (0..5)
        .map(|step| json!([START + step * 60, value]))
        .collect()
}

async fn ask(
    labels: &[(&str, &str)],
    template: MetricTemplate,
    provider: impl Fn(&str, &Query) -> Option<Answer> + Send + Sync + 'static,
) -> MetricHistory {
    let store = TestStore::new();
    let id = store.proxied(ExternalProviderKind::Prometheus, labels);
    let access = cluster(provider);
    read(&store.providers, &access, &request(id, template), NOW)
        .await
        .unwrap()
}

#[tokio::test]
async fn known_samples_arrive_at_their_steps_for_the_workloads_own_pods() {
    let queries = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&queries);
    let history = ask(&[], MetricTemplate::CpuUsage, move |path, query| {
        assert_eq!(path, "/api/v1/query_range");
        seen.lock().unwrap().push(query.clone());
        Some(matrix(&json!([
            series(sample("shop", "api-1-a"), full("0.25")),
            series(sample("shop", "api-1-b"), full("0.5")),
        ])))
    })
    .await;

    assert_eq!(history.pods, ["api-1-a", "api-1-b"]);
    let result = &history.results[0];
    assert_eq!(result.coverage, MetricCoverage::Complete);
    assert_eq!(result.series.len(), 2);
    let first = &result.series[0];
    assert_eq!(first.points.len(), 5);
    assert_eq!(first.points[0].time, START);
    assert_eq!(first.points[4].time, NOW);
    assert!(first.points.iter().all(|point| point.value == Some(0.25)));
    let queries = queries.lock().unwrap();
    assert_eq!(queries.len(), 1);
    assert!(queries[0]["query"].contains(r#"namespace="shop",pod=~"api-1-a|api-1-b""#));
    assert_eq!(queries[0]["step"], "60");
}

#[tokio::test]
async fn a_missing_or_undefined_sample_is_a_gap_and_a_zero_stays_zero() {
    let history = ask(&[], MetricTemplate::CpuThrottling, |_, _| {
        Some(matrix(&json!([
            series(
                sample("shop", "api-1-a"),
                json!([
                    [START, "0"],
                    [START + 60, "NaN"],
                    [START + 180, "+Inf"],
                    [NOW, "0.5"]
                ]),
            ),
            series(sample("shop", "api-1-b"), full("0")),
        ])))
    })
    .await;

    let result = &history.results[0];
    let values: Vec<_> = result.series[0]
        .points
        .iter()
        .map(|point| point.value)
        .collect();
    assert_eq!(values, [Some(0.0), None, None, None, Some(0.5)]);
    assert_eq!(result.coverage, MetricCoverage::Partial);
    assert_eq!(
        result.message.as_deref(),
        Some("Some steps have no sample.")
    );
}

#[tokio::test]
async fn no_series_is_no_data_and_a_pod_without_series_is_partial() {
    let none = ask(&[], MetricTemplate::Restarts, |_, _| {
        Some(matrix(&json!([])))
    })
    .await;
    assert_eq!(none.results[0].coverage, MetricCoverage::NoData);
    assert_eq!(none.results[0].series.len(), 0);

    let one = ask(&[], MetricTemplate::Restarts, |_, _| {
        Some(matrix(&json!([series(
            sample("shop", "api-1-a"),
            full("2")
        )])))
    })
    .await;
    assert_eq!(one.results[0].coverage, MetricCoverage::Partial);
    assert_eq!(
        one.results[0].message.as_deref(),
        Some("1 of 2 Pods have no samples.")
    );
}

// Failure mode: a provider that ignores matchers, or a namespace of the same name elsewhere.
#[tokio::test]
async fn series_of_another_namespace_pod_or_cluster_are_dropped() {
    let in_cluster = |namespace: &str, pod: &str, cluster: &str| json!({ "namespace": namespace, "pod": pod, "container": "app", "cluster": cluster });
    let history = ask(
        &[("cluster", "dev")],
        MetricTemplate::MemoryWorkingSet,
        move |_, query| {
            assert!(query["query"].contains(r#"cluster="dev""#));
            Some(matrix(&json!([
                series(in_cluster("shop", "api-1-a", "dev"), full("1")),
                series(in_cluster("shop", "api-1-b", "dev"), full("1")),
                series(in_cluster("shop", "api-1-a", "prod"), full("9")),
                series(in_cluster("bank", "api-1-a", "dev"), full("9")),
                series(in_cluster("shop", "other-1-a", "dev"), full("9")),
                series(sample("shop", "api-1-a"), full("9")),
            ])))
        },
    )
    .await;

    let result = &history.results[0];
    assert_eq!(result.series.len(), 2);
    assert!(
        result
            .series
            .iter()
            .flat_map(|row| &row.points)
            .all(|point| point.value == Some(1.0))
    );
    assert_eq!(result.coverage, MetricCoverage::Partial);
}

#[tokio::test]
async fn two_clusters_without_a_label_are_refused_instead_of_merged() {
    let history = ask(&[], MetricTemplate::CpuUsage, |_, _| {
        let labels = |cluster: &str| {
            json!({ "namespace": "shop", "pod": "api-1-a", "container": "app", "cluster": cluster })
        };
        Some(matrix(&json!([
            series(labels("dev"), full("1")),
            series(labels("prod"), full("2")),
        ])))
    })
    .await;
    assert_eq!(history.results[0].coverage, MetricCoverage::Failed);
    assert_eq!(
        history.results[0].message.as_deref(),
        Some("The provider holds several clusters. Add a cluster label to it.")
    );
}

#[tokio::test]
async fn renamed_kube_state_metrics_labels_are_found() {
    let history = ask(&[], MetricTemplate::Restarts, |_, query| {
        if !query["query"].contains("exported_namespace=\"shop\"") {
            return Some(matrix(&json!([])));
        }
        let labels = |pod: &str| {
            json!({
                "exported_namespace": "shop", "exported_pod": pod, "exported_container": "app"
            })
        };
        Some(matrix(&json!([
            series(labels("api-1-a"), full("3")),
            series(labels("api-1-b"), full("0")),
        ])))
    })
    .await;
    assert_eq!(history.results[0].coverage, MetricCoverage::Complete);
    assert_eq!(
        history.results[0].series[0].container.as_deref(),
        Some("app")
    );
}

#[tokio::test(start_paused = true)]
async fn a_silent_provider_times_out() {
    let history = ask(&[], MetricTemplate::CpuUsage, |_, _| None).await;
    assert_eq!(history.results[0].coverage, MetricCoverage::TimedOut);
    assert_eq!(history.results[0].series.len(), 0);
}

#[tokio::test]
async fn refusals_oversized_and_foreign_answers_are_told_apart() {
    let cases: [(Answer, MetricCoverage, &str); 6] = [
        (
            (403, "token=hunter2".into()),
            MetricCoverage::Denied,
            "The provider refused the request (403).",
        ),
        (
            (200, "x".repeat(MAX_RESPONSE_BYTES + 1)),
            MetricCoverage::Failed,
            "The answer was too large. Choose a shorter time range or fewer objects.",
        ),
        (
            (200, "<html>hunter2</html>".into()),
            MetricCoverage::Failed,
            "The answer is not from the Prometheus HTTP API.",
        ),
        (
            (
                200,
                json!({ "status": "error", "error": "hunter2" }).to_string(),
            ),
            MetricCoverage::Failed,
            "The answer is not from the Prometheus HTTP API.",
        ),
        (
            (302, String::new()),
            MetricCoverage::Failed,
            "The provider redirected the request. KubeCove does not follow redirects.",
        ),
        (
            (422, "hunter2".into()),
            MetricCoverage::Failed,
            "The provider could not answer (422).",
        ),
    ];
    for (answer, coverage, message) in cases {
        let history = ask(&[], MetricTemplate::CpuUsage, move |_, _| {
            Some(answer.clone())
        })
        .await;
        assert_eq!(history.results[0].coverage, coverage);
        assert_eq!(history.results[0].message.as_deref(), Some(message));
    }
}

#[tokio::test]
async fn denied_pods_end_the_request_before_the_provider_is_asked() {
    let store = TestStore::new();
    let id = store.proxied(ExternalProviderKind::Prometheus, &[]);
    let asked = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&asked);
    let access = cluster(move |_, _| {
        count.fetch_add(1, Ordering::SeqCst);
        Some(matrix(&json!([])))
    });
    let mut request = request(id, MetricTemplate::CpuUsage);
    request.target.namespace = "secret".into();
    for kind in ["Deployment", "StatefulSet", "Pod"] {
        request.target.kind = kind.into();
        let error = read(&store.providers, &access, &request, NOW)
            .await
            .unwrap_err();
        assert_eq!(error.kind, AppErrorKind::Forbidden, "{kind}");
    }
    assert_eq!(asked.load(Ordering::SeqCst), 0);
}

// Failure mode: samples of the previous `db-0` read as those of the current one.
#[tokio::test]
async fn a_pod_name_that_is_used_again_is_told() {
    let store = TestStore::new();
    let id = store.proxied(ExternalProviderKind::Prometheus, &[]);
    let access = cluster(|_, _| Some(matrix(&json!([]))));
    let mut request = request(id, MetricTemplate::CpuUsage);
    let earlier = "Samples are found by Pod name, so those of an earlier Pod with the same name are included.";
    let now = "Only Pods that exist now are included.";
    for (kind, name, message) in [
        ("StatefulSet", "db", Some(format!("{now} {earlier}"))),
        ("Pod", "db-0", Some(earlier.to_owned())),
        ("Pod", "api-1-a", None),
        (
            "Deployment",
            "api",
            Some(format!("{now} Samples of replaced Pods are not shown.")),
        ),
    ] {
        request.target.kind = kind.into();
        request.target.name = name.into();
        let history = read(&store.providers, &access, &request, NOW)
            .await
            .unwrap();
        assert_eq!(history.message, message, "{kind} {name}");
    }
}

#[test]
fn range_and_step_are_limited() {
    let window = |start, end, step_seconds| MetricWindow {
        start,
        end,
        step_seconds,
    };
    let year = limited_window(window(NOW - 365 * 86_400, NOW + 500, 1), NOW).unwrap();
    assert!(year.end <= NOW);
    assert!(year.end - year.start <= 30 * 86_400 + i64::from(year.step_seconds));
    assert!((year.end - year.start) / i64::from(year.step_seconds) <= 1_000);

    let short = limited_window(window(NOW - 60, NOW, 1), NOW).unwrap();
    assert_eq!(short.step_seconds, 15);
    assert!(limited_window(window(NOW, NOW, 60), NOW).is_err());
    assert!(limited_window(window(NOW + 10, NOW + 20, 60), NOW).is_err());
}

#[tokio::test]
async fn cpu_and_memory_must_describe_the_same_cluster() {
    for labels in [&[][..], &[("cluster", "dev")][..]] {
        let store = TestStore::new();
        let id = store.proxied(ExternalProviderKind::Prometheus, labels);
        let access = cluster(|_, query| {
            let mut pod = sample("shop", "api-1-a");
            pod["cluster"] = json!("dev");
            pod["cluster_id"] = json!(if query["query"].contains("cpu") {
                "one"
            } else {
                "two"
            });
            Some(matrix(&json!([series(pod, full("1"))])))
        });
        let mut req = request(id, MetricTemplate::CpuUsage);
        req.templates.push(MetricTemplate::MemoryWorkingSet);
        let history = read(&store.providers, &access, &req, NOW).await.unwrap();
        assert_eq!(history.results.len(), 2);
        for result in history.results {
            assert_eq!(result.coverage, MetricCoverage::Failed);
            assert_eq!(result.series.len(), 0);
        }
    }
}

#[tokio::test]
async fn disjoint_pods_must_agree_on_all_cluster_labels() {
    for labels in [&[][..], &[("cluster", "dev")][..]] {
        for second_id in [Some("two"), None] {
            let history = ask(labels, MetricTemplate::CpuUsage, move |_, _| {
                let mut first = sample("shop", "api-1-a");
                let mut second = sample("shop", "api-1-b");
                first["cluster"] = json!("dev");
                second["cluster"] = json!("dev");
                first["cluster_id"] = json!("one");
                if let Some(id) = second_id {
                    second["cluster_id"] = json!(id);
                }
                Some(matrix(&json!([
                    series(first, full("1")),
                    series(second, full("2")),
                ])))
            })
            .await;
            assert_eq!(history.results[0].coverage, MetricCoverage::Failed);
            assert_eq!(history.results[0].series.len(), 0);
            assert_eq!(
                history.results[0].message.as_deref(),
                Some("The provider holds several clusters. Add a cluster label to it.")
            );
        }
    }
}
