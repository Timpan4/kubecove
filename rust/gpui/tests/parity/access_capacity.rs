//! Access explanation, the capacity chain and grouped topology.
use super::resource_table::tab_to;
use super::*;

const ACCESS: &str = "area-section:Access explanation";
/// One button through every state of the section. Its label tells the states apart.
const READ_ACCESS: &str = "access-read";
const READ_CAPACITY: &str = "capacity-read";
const EVIDENCE: &str = "capacity-evidence";

/// Applies a step that changes or counts what the fixture saw, before the window acts.
pub(super) fn prepare(backend: &Fixture, step: &Value) {
    if string(step, "action") == "configureAccessCapacity" {
        backend
            .areas
            .access_capacity
            .configure(string(step, "state"));
    }
}

fn label(window: &gpui_kit::Window, id: &str) -> Option<String> {
    let element = window.try_find(id.to_owned())?;
    Some(element.label().unwrap_or_default().to_owned())
}

/// The labels of `{prefix}0`, `{prefix}1` and so on.
fn labels(window: &gpui_kit::Window, prefix: &str) -> Vec<String> {
    (0..)
        .map_while(|index| label(window, &format!("{prefix}{index}")))
        .collect()
}

fn click(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, id: &str) {
    reveal(window, "detail-body", id, cx);
    window.click(id.to_owned(), cx);
}

/// The rows of the block with this title, each as `Label: value`.
fn capacity_rows(window: &gpui_kit::Window, title: &str) -> Option<Vec<String>> {
    let blocks = labels(window, "capacity-block:");
    let index = blocks.iter().position(|block| block == title)?;
    let names = labels(window, &format!("capacity-label:{index}:"));
    let values = labels(window, &format!("capacity-value:{index}:"));
    assert_eq!(names.len(), values.len());
    let rows = names.iter().zip(&values);
    Some(
        rows.map(|(name, value)| format!("{name}: {value}"))
            .collect(),
    )
}

pub(super) fn act(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) -> bool {
    let action = string(step, "action");
    let known = matches!(
        action,
        "configureAccessCapacity"
            | "explainAccess"
            | "recheckAccess"
            | "expectAccessDecision"
            | "expectOlderAccessDecision"
            | "expectAccessEvidence"
            | "expectAccessGaps"
            | "explainCapacity"
            | "refreshCapacity"
            | "expectCapacityBlock"
            | "expectCapacityText"
            | "expectNoCapacityBlock"
            | "openCapacityObject"
            | "openCapacityEvidence"
            | "followCapacityDiagnosis"
            | "explainRbacAction"
            | "expectNoAccessDecision"
    );
    if !known {
        return false;
    }
    window.render_frame(cx);
    match action {
        "explainAccess" => click(window, cx, "detail-error:explain"),
        "recheckAccess" => {
            assert_eq!(label(window, READ_ACCESS).as_deref(), Some("Check again"));
            click(window, cx, READ_ACCESS);
        }
        "explainRbacAction" => {
            assert_eq!(
                label(window, READ_ACCESS).as_deref(),
                Some("Explain access")
            );
            reveal(window, RBAC_TOP, READ_ACCESS, cx);
            window.click(READ_ACCESS, cx);
        }
        "expectNoAccessDecision" => {
            assert_eq!(
                label(window, READ_ACCESS).as_deref(),
                Some("Explain access")
            );
            for part in [
                "access-decision",
                "access-item:binding:0",
                "access-item:role:0",
                "access-gaps",
            ] {
                assert_eq!(label(window, part), None, "{part} of another action");
            }
        }
        "expectAccessDecision" => {
            for key in ["decision", "operation", "summary"] {
                let shown = label(window, &format!("access-{key}"));
                assert_eq!(shown.as_deref(), Some(string(step, key)));
            }
            assert!(
                !window
                    .within(ACCESS)
                    .find_all_by_label("Check again")
                    .is_empty()
            );
        }
        "expectOlderAccessDecision" => {
            assert_eq!(
                label(window, "access-failure"),
                Some(format!("Access check failed: {}", string(step, "error")))
            );
            let read = label(window, "access-read-at").unwrap_or_default();
            assert!(
                read.starts_with("The decision above is older. It was read "),
                "{read}"
            );
        }
        "expectAccessEvidence" => {
            let title = string(step, "title");
            let (list, index) = ["binding", "role"]
                .into_iter()
                .find_map(|list| {
                    let titles = labels(window, &format!("access-item:{list}:"));
                    let index = titles.iter().position(|shown| shown == title)?;
                    Some((list, index))
                })
                .unwrap_or_else(|| panic!("no binding or role {title:?}"));
            assert_eq!(
                label(window, &format!("access-item-label:{list}:{index}")).as_deref(),
                Some(string(step, "label"))
            );
            assert_eq!(
                labels(window, &format!("access-line:{list}:{index}:")),
                strings(step, "lines")
            );
        }
        "expectAccessGaps" => assert_eq!(labels(window, "access-gap:"), strings(step, "texts")),
        "explainCapacity" => {
            assert_eq!(
                label(window, READ_CAPACITY).as_deref(),
                Some("Explain capacity")
            );
            click(window, cx, READ_CAPACITY);
        }
        "refreshCapacity" => {
            assert_eq!(
                label(window, READ_CAPACITY).as_deref(),
                Some("Refresh capacity")
            );
            click(window, cx, READ_CAPACITY);
        }
        "openCapacityEvidence" => {
            assert_eq!(window.find(EVIDENCE).expanded(), Some(false));
            tab_to(window, EVIDENCE, cx);
            window.press("enter", cx);
            window.render_frame(cx);
            assert_eq!(window.find(EVIDENCE).expanded(), Some(true));
        }
        "followCapacityDiagnosis" => {
            let line = label(window, "capacity-diagnosis").expect("a line about Diagnosis");
            assert_eq!(line, format!("{} Diagnosis.", string(step, "text")));
            let link = "capacity-diagnosis:show";
            assert_eq!(label(window, link).as_deref(), Some("Show Diagnosis"));
            click(window, cx, link);
            // The scroll starts with the next frame.
            window.simulate_next_frame(cx);
            window.render_frame(cx);
            let focused = window.find("details-section:Diagnosis").focused();
            assert_eq!(focused, Some(true), "the link leaves the focus elsewhere");
        }
        "expectCapacityBlock" => {
            let title = string(step, "title");
            let rows = capacity_rows(window, title);
            assert_eq!(rows, Some(strings(step, "rows")), "{title}");
        }
        "expectCapacityText" => {
            let text = string(step, "text");
            let shown = window
                .within("area-section:Capacity")
                .find_all_by_label(text);
            assert!(!shown.is_empty(), "capacity lacks {text:?}");
        }
        "expectNoCapacityBlock" => {
            // The read settled, so the block is missing and not late.
            assert_eq!(
                label(window, READ_CAPACITY).as_deref(),
                Some("Refresh capacity")
            );
            assert!(window.try_find("capacity-loading").is_none());
            // Closed evidence draws no blocks, so open it for this check.
            let closed = window
                .try_find(EVIDENCE)
                .is_some_and(|evidence| evidence.expanded() == Some(false));
            if closed {
                click(window, cx, EVIDENCE);
                window.render_frame(cx);
            }
            assert_eq!(capacity_rows(window, string(step, "title")), None);
            if closed {
                click(window, cx, EVIDENCE);
                window.render_frame(cx);
            }
        }
        "openCapacityObject" => {
            let name = string(step, "label");
            let blocks = labels(window, "capacity-block:").len();
            let id = (0..blocks)
                .flat_map(|block| {
                    let rows = labels(window, &format!("capacity-label:{block}:")).len();
                    (0..rows).map(move |row| format!("capacity-open:{block}:{row}"))
                })
                .find(|id| label(window, id).as_deref() == Some(name))
                .unwrap_or_else(|| panic!("no capacity row has {name:?}"));
            click(window, cx, &id);
        }
        // `prepare` handles it.
        _ => {}
    }
    true
}
