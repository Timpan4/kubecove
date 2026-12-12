use super::*;

/// Generic Details status sections: the health evidence disclosure and the
/// text checks for conditions, metadata and raw status.
pub(super) fn act(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) -> bool {
    match string(step, "action") {
        "toggleDetailDisclosure" => {
            let id = match string(step, "label") {
                "Health evidence" => "details-health-evidence",
                "Raw Pod status" => "details-raw-pod-status",
                other => panic!("unknown detail disclosure: {other}"),
            };
            reveal(window, "detail-body", id, cx);
            window.click(id, cx);
        }
        "expectRawPodStatus" => {
            let payload = window.try_find("details-raw-pod-status-value");
            assert_eq!(payload.is_some(), step["open"] == true);
            if let Some(payload) = payload {
                let text = payload.label().expect("raw Pod status");
                for fragment in strings(step, "contains") {
                    assert!(
                        text.contains(&fragment),
                        "missing Pod status diagnostic {fragment}"
                    );
                }
            }
        }
        "expectNoPageText" => assert!(
            window.try_find_by_label(string(step, "text")).is_none(),
            "{} is still visible",
            string(step, "text")
        ),
        _ => return false,
    }
    true
}
