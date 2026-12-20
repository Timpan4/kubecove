use super::*;

pub(super) fn act(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) -> bool {
    match string(step, "action") {
        "coverageClick"
            if matches!(
                string(step, "label"),
                "Events in payments"
                    | "Inspect Pod/collector-0 for Started"
                    | "Inspect Pod/payments-api-7d9c9b7f8d-k2r9p for Pulled"
                    | "Inspect Pod/payments-api-7d9c9b7f8d-k2r9p for BackOff"
                    | "Cluster Events"
                    | "Back to namespaces"
                    | "Refresh events"
                    | "Warning"
            ) =>
        {
            let label = string(step, "label");
            if label.starts_with("Inspect ") {
                locate::click_label(window, "page", label, cx);
                return true;
            }
            let id = format!("workspace-events:{label}");
            locate::click_in(window, "page", id.into(), cx);
        }
        "coverageFill" if matches!(string(step, "label"), "Search events" | "Filter by reason") => {
            let field = if string(step, "label") == "Search events" {
                "Search events"
            } else {
                "Filter by reason"
            };
            replace_text(window, cx, field, string(step, "value"));
        }
        "expectWorkspaceEvents" => {
            let elements = window.elements();
            let labels: Vec<_> = elements
                .iter()
                .filter_map(|element| element.label())
                .collect();
            let state = string(step, "state");
            assert!(
                labels.contains(&string(step, "scope")),
                "missing event scope"
            );
            assert_eq!(
                labels.contains(&"KubeCove does not have permission for this"),
                state == "denied"
            );
            assert_eq!(labels.contains(&"No matching events"), state == "filtered");
            let rows: Vec<_> = labels
                .into_iter()
                .filter(|label| label.contains(" · UID ") && label.contains(" · Count "))
                .collect();
            let expected = step["rows"].as_array().unwrap();
            assert_eq!(rows.len(), expected.len(), "rendered events: {rows:?}");
            for fields in expected {
                let found = rows.iter().any(|row| {
                    fields
                        .as_array()
                        .unwrap()
                        .iter()
                        .all(|field| row.contains(field.as_str().unwrap()))
                });
                assert!(found, "missing event {fields} in {rows:?}");
            }
        }
        _ => return false,
    }
    true
}
