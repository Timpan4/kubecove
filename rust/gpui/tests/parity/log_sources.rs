//! The Pods and containers an aggregate log stream reads, `src/log_sources.rs`.
use super::{locate, string, strings};
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{App, ElementId, Window, px};
use serde_json::Value;

const FOLLOW: &str = "setting:Follow new Pods";

fn label(window: &Window, id: &'static str) -> String {
    window
        .try_find(id)
        .and_then(|element| element.label().map(str::to_owned))
        .unwrap_or_default()
}

pub fn apply(window: &mut Window, cx: &mut App, step: &Value) -> bool {
    match string(step, "action") {
        "logSourcesControl" => {
            let operation = string(step, "operation");
            match operation {
                "open" | "close" => {
                    if window.try_find("session-dock-logs").is_none() {
                        super::reveal(window, "detail-body", "log-sources", cx);
                    }
                    window.click("log-sources", cx);
                    super::overlay_motion::settle(window, cx);
                    assert_eq!(
                        window.try_find("log-sources-menu").is_some(),
                        operation == "open"
                    );
                }
                "follow" => window.click(FOLLOW, cx),
                "container" => window.click(
                    format!("log-include-container:{}", string(step, "name")),
                    cx,
                ),
                "pod" => {
                    let row = format!("log-include-pod:{}", string(step, "name"));
                    locate::click_in(window, "log-sources-pods", ElementId::Name(row.into()), cx);
                }
                other => panic!("unknown log source control {other}"),
            }
        }
        "expectLogSources" => {
            let sources: Vec<_> = window
                .elements()
                .iter()
                .filter(|element| {
                    matches!(element.path().last(), Some(ElementId::Name(id)) if id.starts_with("log-source-state:"))
                })
                .map(|element| element.label().unwrap_or_default().to_owned())
                .collect();
            assert_eq!(sources, strings(step, "sources"));
            assert_eq!(window.find(FOLLOW).checked(), step["follow"].as_bool());
        }
        "expectLogSelection" => {
            assert_eq!(label(window, "log-sources-count"), string(step, "pods"));
            assert_eq!(label(window, "log-sources"), string(step, "name"));
            assert_eq!(label(window, "log-status-state"), string(step, "state"));
            assert_eq!(
                label(window, "log-nothing-selected"),
                string(step, "notice")
            );
            if let Some(coverage) = step["coverage"].as_str() {
                assert_eq!(label(window, "log-sources-coverage"), coverage);
            }
        }
        "expectLogNotices" => {
            assert_eq!(label(window, "log-problems"), string(step, "problems"));
            assert_eq!(label(window, "log-notes"), string(step, "notes"));
        }
        "expectLogRowSources" => {
            let sources: Vec<_> = locate::mounted_rows(window, "log-source")
                .into_iter()
                .map(|(_, label)| label)
                .collect();
            assert_eq!(sources, strings(step, "sources"));
            for (position, label) in sources.iter().enumerate() {
                let source = window.find(("log-source", position)).bounds();
                let suffix = window.find(("log-source-suffix", position)).bounds();
                // This driver's glyphs are all 0.6 em wide, in a 10.5 px font.
                let start = label.find([' ', '/']).unwrap_or(label.len());
                let full = px(0.6 * 10.5 * label[start..].chars().count() as f32);
                assert!(
                    suffix.size.width >= full - px(1.),
                    "row {position} cuts {label}"
                );
                assert!(
                    suffix.left() >= source.left() - px(1.)
                        && suffix.right() <= source.right() + px(1.),
                    "row {position} cuts off the UID or container: {suffix:?} in {source:?}"
                );
            }
        }
        "expectLogIdentity" => {
            let line = string(step, "line");
            let position = locate::mounted_rows(window, "log-row")
                .into_iter()
                .find(|(_, label)| label == line)
                .map(|(position, _)| position)
                .expect("the log row is mounted");
            assert_eq!(
                window.find(("log-identity", position)).label(),
                Some(string(step, "identity"))
            );
        }
        // The runner asks the fixture.
        "logPodsEvent" | "expectLogPodStreams" => {}
        _ => return false,
    }
    true
}
