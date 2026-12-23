use super::*;

/// The Details diagnosis: its controls, and the Logs tab one of them opens.
pub(super) fn act(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) -> bool {
    match string(step, "action") {
        "clickDiagnosis" => {
            locate::click_label(window, "detail-body", string(step, "label"), cx);
        }
        "expectDiagnosisText" => {
            let text = string(step, "text");
            assert!(
                !window
                    .within("diagnosis")
                    .find_all_by_label(text)
                    .is_empty(),
                "diagnosis lacks {text:?}"
            );
        }
        "expectLogContainer" => assert_eq!(
            window.find("log-container-name").label(),
            Some(string(step, "container"))
        ),
        _ => return false,
    }
    true
}
