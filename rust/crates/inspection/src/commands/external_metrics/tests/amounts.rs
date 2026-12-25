use super::super::amounts::{Bounds, TargetAmounts};
use super::super::history::read;
use super::super::pods::PodRow;
use super::history::{full, matrix, request, sample, series};
use super::{NOW, TestStore, cluster};
use crate::models::{ExternalProviderKind, MetricSeries, MetricTemplate};
use serde_json::{Value, json};

const MIB: f64 = 1_048_576.0;

/// A container with the same CPU and memory for its request and its limit.
fn container(cpu: &str, memory: &str) -> Value {
    let amounts = json!({ "cpu": cpu, "memory": memory });
    json!({ "name": "c", "resources": { "requests": amounts, "limits": amounts } })
}

fn amounts(pods: &[(&str, Value)]) -> TargetAmounts {
    let pods: Vec<PodRow> = pods
        .iter()
        .map(|(phase, spec)| {
            serde_json::from_value(json!({
                "metadata": { "name": "p" }, "spec": spec, "status": { "phase": phase }
            }))
            .unwrap()
        })
        .collect();
    TargetAmounts::of(&pods)
}

fn both(value: f64) -> Bounds {
    Bounds {
        request: Some(value),
        limit: Some(value),
    }
}

#[test]
fn several_pods_add_up_and_finished_ones_do_not_count() {
    let spec = json!({ "containers": [container("250m", "128Mi"), container("500m", "64Mi")] });
    let sum = amounts(&[
        ("Running", spec.clone()),
        ("Pending", spec.clone()),
        ("Failed", spec.clone()),
        ("Succeeded", json!({ "containers": [{ "name": "c" }] })),
    ]);
    assert_eq!(sum.cpu, both(1.5));
    assert_eq!(sum.memory, both(384.0 * MIB));
    assert_eq!(amounts(&[("Failed", spec)]), TargetAmounts::default());
    assert_eq!(amounts(&[]), TargetAmounts::default());
}

// Failure mode: a sum that skips a container reads as a limit that nothing enforces.
#[test]
fn one_container_without_a_limit_removes_only_that_limit() {
    let complete = json!({ "containers": [container("1", "64Mi")] });
    for missing in [
        json!({ "memory": "64Mi" }),
        json!({ "cpu": "0", "memory": "64Mi" }),
    ] {
        let mut open = container("1", "64Mi");
        open["resources"]["limits"] = missing;
        for spec in [
            json!({ "containers": [container("1", "64Mi"), open.clone()] }),
            json!({ "containers": [container("1", "64Mi")], "initContainers": [open.clone()] }),
        ] {
            let sum = amounts(&[("Running", complete.clone()), ("Running", spec)]);
            assert!(sum.cpu.request.is_some());
            assert_eq!(sum.cpu.limit, None);
            assert!(sum.memory.limit.is_some());
        }
    }
}

#[test]
fn a_pod_level_limit_covers_a_container_without_one() {
    let sum = amounts(&[(
        "Running",
        json!({ "containers": [{ "name": "c" }], "resources": { "limits": { "cpu": "2" } } }),
    )]);
    assert_eq!(
        sum.cpu,
        Bounds {
            request: None,
            limit: Some(2.0)
        }
    );
}

#[test]
fn a_sidecar_adds_up_and_an_init_container_counts_only_when_larger() {
    let mut sidecar = container("250m", "64Mi");
    sidecar["restartPolicy"] = json!("Always");
    let sum = amounts(&[(
        "Running",
        json!({
            "initContainers": [sidecar, container("100m", "1Gi")],
            "containers": [container("500m", "128Mi")]
        }),
    )]);
    assert_eq!(sum.cpu, both(0.75));
    // The init container runs beside the sidecar and needs more than the application.
    assert_eq!(sum.memory, both(1088.0 * MIB));
}

#[tokio::test]
async fn cpu_and_memory_series_carry_the_sum_of_the_target() {
    let store = TestStore::new();
    let id = store.proxied(ExternalProviderKind::Prometheus, &[]);
    let access = cluster(|_, _| {
        Some(matrix(&json!([
            series(sample("shop", "api-1-a"), full("0.1")),
            series(sample("shop", "api-1-b"), full("0.1")),
        ])))
    });
    let mut request = request(id, MetricTemplate::CpuUsage);
    request.templates = vec![
        MetricTemplate::CpuUsage,
        MetricTemplate::CpuThrottling,
        MetricTemplate::MemoryWorkingSet,
        MetricTemplate::Restarts,
    ];
    let history = read(&store.providers, &access, &request, NOW)
        .await
        .unwrap();
    let bounds = |row: &MetricSeries| (row.request, row.limit);
    for result in &history.results {
        let expected = match result.template {
            MetricTemplate::CpuUsage => (Some(0.5), Some(1.0)),
            MetricTemplate::MemoryWorkingSet => (Some(256.0 * MIB), None),
            _ => (None, None),
        };
        assert_eq!(result.series.len(), 2);
        assert!(result.series.iter().all(|row| bounds(row) == expected));
    }

    request.target.kind = "Pod".into();
    request.target.name = "api-1-a".into();
    request.templates = vec![MetricTemplate::CpuUsage];
    let history = read(&store.providers, &access, &request, NOW)
        .await
        .unwrap();
    assert_eq!(history.pods, ["api-1-a"]);
    assert_eq!(
        bounds(&history.results[0].series[0]),
        (Some(0.25), Some(0.5))
    );
}
