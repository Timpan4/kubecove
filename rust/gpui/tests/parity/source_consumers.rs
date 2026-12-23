//! The "Used by" section on the Details tab of a GitOps source.
use super::*;
use gpui_kit::test::ElementSnapshot;

/// Elements whose own ID is `prefix` followed by indices, such as `consumers-row:0:2`.
fn indexed(window: &gpui_kit::Window, prefix: &str) -> Vec<(String, ElementSnapshot)> {
    window
        .elements()
        .iter()
        .filter_map(|element| {
            let id = element.path().last()?.to_string();
            id.starts_with(prefix).then(|| (id, element.clone()))
        })
        .collect()
}

/// The ID and element of the one `prefix` element with this label.
fn labeled(window: &gpui_kit::Window, prefix: &str, label: &str) -> (String, ElementSnapshot) {
    let all = indexed(window, prefix);
    let labels: Vec<_> = all
        .iter()
        .map(|(_, element)| element.label().unwrap_or_default().to_owned())
        .collect();
    let mut found: Vec<_> = all
        .into_iter()
        .filter(|(_, element)| element.label() == Some(label))
        .collect();
    assert_eq!(found.len(), 1, "one {prefix} {label:?} among {labels:?}");
    found.remove(0)
}

/// The index of a context's list, as in `consumers-row:<index>:`.
fn context_index(window: &gpui_kit::Window, step: &Value) -> String {
    let (id, _) = labeled(window, "consumers-context:", string(step, "context"));
    id.trim_start_matches("consumers-context:").to_owned()
}

pub(super) fn act(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) -> bool {
    match string(step, "action") {
        "findConsumers" => {
            reveal(window, "detail-body", "consumers-find", cx);
            window.click("consumers-find", cx);
        }
        "expectConsumers" => {
            window.render_frame(cx);
            assert_eq!(
                window.find("consumers-summary").label(),
                Some(string(step, "summary"))
            );
            if let Some(origin) = step["origin"].as_str() {
                labeled(window, "consumers-origin:", origin);
            }
        }
        "expectConsumer" => {
            let index = context_index(window, step);
            let prefix = format!("consumers-row:{index}:");
            let (_, row) = labeled(window, &prefix, string(step, "object"));
            let lines: Vec<_> = row.description().unwrap_or_default().lines().collect();
            assert_eq!(lines[..2], [string(step, "state"), string(step, "basis")]);
            let line = string(step, "line");
            assert!(lines[2..].contains(&line), "missing {line:?} in {lines:?}");
        }
        "expectConsumersGap" => {
            labeled(window, "consumers-gap:", string(step, "text"));
            assert!(window.try_find("consumers-incomplete").is_some());
        }
        "expectConsumersNote" => assert_eq!(
            window.find("consumers-note").label(),
            Some(string(step, "text"))
        ),
        "expectConsumersNotRuledOut" => {
            window.render_frame(cx);
            for (id, element) in indexed(window, "consumers-") {
                let label = element.label().unwrap_or_default().to_lowercase();
                assert!(!label.contains("no consumers"), "{id} says {label:?}");
            }
        }
        "expectConsumersFailure" => {
            window.render_frame(cx);
            assert_eq!(
                window.find("consumers-error").label(),
                Some(string(step, "title"))
            );
            assert!(window.try_find("consumers-retry").is_some());
            assert!(window.try_find("consumers-summary").is_none());
        }
        "retryConsumers" => {
            reveal(window, "detail-body", "consumers-retry", cx);
            window.click("consumers-retry", cx);
        }
        "openConsumer" => {
            let index = context_index(window, step);
            let label = format!(
                "Open {} in {}",
                string(step, "object"),
                string(step, "context")
            );
            let (id, _) = labeled(window, &format!("consumers-open:{index}:"), &label);
            reveal(window, "detail-body", &id, cx);
            window.click(id, cx);
        }
        "expectConsumersFit" => {
            window.render_frame(cx);
            let body = window.find("detail-body").bounds();
            let shown = indexed(window, "consumers-");
            assert!(!shown.is_empty(), "no consumers section");
            for (id, element) in shown {
                let bounds = element.bounds();
                assert!(
                    bounds.left() >= body.left() && bounds.right() <= body.right(),
                    "{id} at {bounds:?} leaves the detail body at {body:?}"
                );
            }
        }
        _ => return false,
    }
    true
}
