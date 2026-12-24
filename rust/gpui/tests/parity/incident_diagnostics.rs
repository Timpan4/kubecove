//! Incident handoffs to Resources, the header update control, and latency report copy.
use super::*;

pub(super) fn act(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) -> bool {
    match string(step, "action") {
        "openIncidentResources" => window.click("incidents-open-resources", cx),
        "expectHealthFilter" => {
            let id = format!("health-filter:{}", string(step, "label"));
            assert_eq!(
                window.find(id).description(),
                Some("pressed"),
                "wrong health filter for {step}"
            );
        }
        "updateStatusControl" => {
            if string(step, "control") == "Escape" {
                window.press("escape", cx);
                return true;
            }
            let id = match string(step, "control") {
                "Open" => "header-update",
                "Check" => "header-update-check",
                "Install" => "header-update-install",
                "Relaunch" => "header-update-relaunch",
                _ => "header-update-later",
            };
            window.click(id, cx);
        }
        "expectUpdateControl" => {
            assert_eq!(
                window.find("header-update").label(),
                Some(string(step, "label"))
            );
        }
        "copyLatencyReport" => {
            reveal(window, "settings-heading", "latency-copy", cx);
            window.click("latency-copy", cx);
        }
        "expectLatencyReportCopy" => {
            let copied = cx
                .read_from_clipboard()
                .and_then(|item| item.text())
                .unwrap_or_default();
            assert!(
                copied.contains(string(step, "contains")),
                "wrong latency report copy"
            );
        }
        "expectIncidentTime" => {
            let (id, format) = match string(step, "place") {
                "guide" => ("incident-evidence-time:", "%Y-%m-%d %H:%M:%S"),
                "rollout" => ("rollout-event:", "%Y-%m-%d %H:%M"),
                _ => ("incident-signal:", "%Y-%m-%d %H:%M:%S%.3f"),
            };
            let time = chrono::DateTime::parse_from_rfc3339(string(step, "utc")).unwrap();
            let shown = if string(step, "zone") == "utc" {
                time.to_utc().format(&format!("{format} UTC")).to_string()
            } else {
                time.with_timezone(&chrono::Local)
                    .format(format)
                    .to_string()
            };
            let labels: Vec<_> = window
                .elements()
                .iter()
                .filter(|element| {
                    matches!(element.path().last(), Some(gpui_kit::ElementId::Name(name)) if name.starts_with(id))
                })
                .filter_map(|element| element.label().map(str::to_owned))
                .collect();
            assert!(
                labels.iter().any(|label| label.ends_with(&shown)),
                "no {id} time is {shown}: {labels:?}"
            );
        }
        _ => return false,
    }
    true
}
