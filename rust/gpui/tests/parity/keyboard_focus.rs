//! Keyboard focus (`src/targets.rs` and `src/inspector/keyboard_focus.rs`).
use super::*;

/// The web's accessible names and the ids of the same controls here.
fn control(step: &Value) -> &'static str {
    match string(step, "control") {
        "Edit namespace scope" => "namespace-picker",
        "Live updates and refresh options" => "live-status",
        "Open details for Application platform-cilium in argocd" => {
            "gitops-details:Application:argocd:platform-cilium"
        }
        "Restart evidence" => "health:Restart evidence",
        "Total" => "health:Total",
        other => panic!("unknown keyboard focus control: {other}"),
    }
}

fn focused(window: &gpui_kit::Window, cx: &gpui_kit::App) -> Option<String> {
    kubecove_gpui::focused_control(window, cx).map(|id| id.to_string())
}

pub(super) fn act(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) -> bool {
    match string(step, "action") {
        "tabToControl" => {
            let target = control(step);
            let stops = window.elements().len();
            for _ in 0..stops {
                if focused(window, cx).as_deref() == Some(target) {
                    break;
                }
                window.press("tab", cx);
                window.render_frame(cx);
            }
            assert_eq!(focused(window, cx).as_deref(), Some(target), "{step}");
        }
        "pressFocusedControl" => window.press(&string(step, "key").to_lowercase(), cx),
        "tabInsidePopover" => {
            window.render_frame(cx);
            for press in 1..=step["presses"].as_u64().unwrap() {
                window.press("tab", cx);
                window.render_frame(cx);
                assert!(
                    gpui_kit::base::active_focus_trap(window, cx).is_some(),
                    "Tab {press} left the popover"
                );
            }
        }
        // Focus returns after the frame that closes the popover, so `finish`
        // looks for it.
        "escapePopover" => window.press("escape", cx),
        _ => return false,
    }
    true
}

pub(super) fn finish(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) {
    if step["action"] == "escapePopover" {
        overlay_motion::settle(window, cx);
        window.render_frame(cx);
        assert_eq!(
            focused(window, cx).as_deref(),
            Some(control(step)),
            "{step}"
        );
    }
}
