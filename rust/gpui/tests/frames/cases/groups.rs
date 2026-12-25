//! First usable render, selection latency and peak memory of the grouped map at 5,000
//! workloads. `scripts/topology-groups-measure.ts` runs it, one process per phase, so
//! the peak memory belongs to that phase.

use super::*;
use crate::common::topology_scale::{self, fixture};
use crate::{FrameContext, window_options};
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{AnyWindowHandle, AppContext};
use kubecove_gpui::Inspector;
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

const LIMIT: Duration = Duration::from_secs(30);
/// Workloads selected in turn. The first rows of the open namespace, which the list shows.
const SELECTED: usize = 3;
const ROUNDS: usize = 5;

struct Session {
    cx: FrameContext,
    handle: AnyWindowHandle,
}

impl Session {
    fn read<R>(&mut self, read: impl FnOnce(&mut Window) -> R) -> R {
        self.cx
            .update_window(self.handle, |_, window, _| read(window))
            .unwrap()
    }

    /// Runs frames until `target` is drawn.
    fn wait(&mut self, target: &str) {
        let started = Instant::now();
        loop {
            self.cx
                .update_window(self.handle, |_, window, cx| window.render_frame(cx))
                .unwrap();
            if self.read(|window| window.try_find(id(target)).is_some()) {
                return;
            }
            assert!(started.elapsed() < LIMIT, "{target} did not appear");
            self.cx.tick();
        }
    }

    /// Clicks `target` and returns how long `result` takes to be drawn.
    fn click(&mut self, target: &str, result: &str) -> Duration {
        self.wait(target);
        let at = self.read(|window| center(window, target));
        let started = Instant::now();
        self.cx
            .update_window(self.handle, |_, window, cx| click(window, cx, 0, at))
            .unwrap();
        self.wait(result);
        started.elapsed()
    }

    fn label(&mut self, target: &str) -> String {
        self.wait(target);
        self.read(|window| {
            window
                .find(id(target))
                .label()
                .unwrap_or_default()
                .to_owned()
        })
    }

    fn map_nodes(&mut self) -> usize {
        self.read(|window| {
            window
                .elements()
                .iter()
                .filter(|element| {
                    let last = element.path().last();
                    last.is_some_and(|id| id.to_string().starts_with("map-node:"))
                })
                .count()
        })
    }
}

fn milliseconds(durations: &[Duration]) -> Value {
    let mut sorted: Vec<f64> = durations
        .iter()
        .map(|duration| duration.as_secs_f64() * 1000.)
        .collect();
    sorted.sort_unstable_by(f64::total_cmp);
    json!({"median": sorted[sorted.len() / 2], "max": sorted.last(), "samples": sorted.len()})
}

/// A field of this process's status in MiB, or null where there is no `/proc`.
fn memory(field: &str) -> Option<f64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|line| line.starts_with(field))?;
    let kib: f64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kib / 1024.)
}

/// The leading number of a label such as `15620 resources · page 1 of 157`.
fn count(label: &str) -> usize {
    let number = label
        .split(' ')
        .next()
        .and_then(|number| number.parse().ok());
    number.unwrap_or_else(|| panic!("no count in {label:?}"))
}

pub fn run(exported: &Path, report: &Path, phase: &str) {
    let backend = Arc::new(crate::common::Fixture::load(exported));
    phase.clone_into(&mut backend.shell_read_phase.lock().unwrap());
    // The graph stands for the server's answer, so building it is not measured.
    let graph = topology_scale::graph();
    assert_eq!(graph.nodes.len(), fixture::NODES);
    let mut cx = FrameContext::new(false);
    let executor = cx.update(|cx| cx.background_executor().clone());
    assert!(
        backend
            .off_thread_reads
            .set((Arc::downgrade(&backend), executor))
            .is_ok()
    );
    let fixture_memory = memory("VmRSS:");

    let launched = Instant::now();
    let opening = cx.update(|cx| {
        gpui_kit::open_window(window_options(), cx, move |window, cx| {
            cx.new(|cx| {
                Inspector::new(backend, window, cx).with_saved_workspace(
                    "Parity mock workspace",
                    "mock-dev",
                    cx,
                )
            })
        })
    });
    cx.tick();
    let (handle, _) = futures::FutureExt::now_or_never(opening)
        .expect("window opened")
        .unwrap();
    cx.update_window(handle, |_, window, _| window.activate_window())
        .unwrap();
    let mut session = Session { cx, handle };

    let from_open = session.click("open-resources", "topology-group:tenant-000");
    let from_launch = launched.elapsed();
    let grouped_nodes = session.map_nodes();

    let summary = session.label("topology-groups-summary");
    let table = session.label("resource-table-summary");
    assert_eq!(count(&summary), count(&table), "{summary} / {table}");
    let denied = phase == "topology-scale-denied";
    let denied_rows = graph
        .nodes
        .iter()
        .filter(|node| node.namespace.as_deref() == Some(fixture::DENIED_NAMESPACE))
        .count();
    let expected = fixture::NODES - if denied { denied_rows } else { 0 };
    assert_eq!(count(&summary), expected);

    let workload = |index: usize| format!("app-{:04}", index * fixture::NAMESPACES);
    let row = |index: usize| format!("topology-group:tenant-000/Deployment/{}", workload(index));
    let expand = session.click("topology-group:tenant-000", &row(0));
    let mut selections = Vec::with_capacity(SELECTED * ROUNDS);
    let mut branch_nodes = 0;
    for _ in 0..ROUNDS {
        for index in 0..SELECTED {
            let node = format!(
                "map-node:mock-dev:apps/v1:Deployment:tenant-000:{}",
                workload(index)
            );
            selections.push(session.click(&row(index), &node));
            branch_nodes = branch_nodes.max(session.map_nodes());
        }
    }

    let objects = session.label("topology-group-objects:tenant-000");
    let open_table = session.click("topology-group-open:tenant-000", "table-group");
    let table = session.label("resource-table-summary");
    assert_eq!(
        count(&objects),
        count(&table),
        "tenant-000 {objects} / {table}"
    );

    let result = json!({
        "client": "gpui",
        "phase": phase,
        "workloads": fixture::WORKLOADS,
        "objects": count(&summary),
        "summary": summary,
        "firstUsableMs": {
            "fromLaunch": from_launch.as_secs_f64() * 1000.,
            "fromOpen": from_open.as_secs_f64() * 1000.,
        },
        "expandMs": expand.as_secs_f64() * 1000.,
        "selectionMs": milliseconds(&selections),
        "openTableMs": open_table.as_secs_f64() * 1000.,
        "renderedNodes": {"grouped": grouped_nodes, "branch": branch_nodes},
        "memoryMiB": {"fixture": fixture_memory, "peak": memory("VmHWM:")},
        "debugAssertions": cfg!(debug_assertions),
        "renderer": "none, CPU frames only",
    });
    std::fs::write(report, serde_json::to_vec_pretty(&result).unwrap()).unwrap();
    println!("topology groups {phase}: report -> {}", report.display());
}
