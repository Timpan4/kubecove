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
            if let Some(key) = step["key"].as_str() {
                use gpui_kit::InputEvent;

                resource_table::tab_to(window, id, cx);
                let keystroke =
                    gpui_kit::Keystroke::parse(if key == "Enter" { "enter" } else { "space" })
                        .unwrap();
                for is_held in [false, true] {
                    window.dispatch_event(
                        gpui_kit::KeyDownEvent {
                            keystroke: keystroke.clone(),
                            is_held,
                            prefer_character_input: false,
                        }
                        .to_platform_input(),
                        cx,
                    );
                }
                window.dispatch_event(gpui_kit::KeyUpEvent { keystroke }.to_platform_input(), cx);
            } else {
                window.click(id, cx);
            }
        }
        // Native refreshes only the Forward picker. Details still shows the original read.
        "expectCachedPodDetails" => {
            assert_eq!(
                window.find("metadata-card:Identity").label(),
                Some("Identity")
            );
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
