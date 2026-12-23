//! The workspace's bottom session dock, `src/inspector/dock.rs`.
use super::{number, string};
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{
    App, ElementId, InputEvent, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ScrollDelta, ScrollEvent, Window, point, px,
};
use serde_json::Value;

fn dock_tab(id: Option<&ElementId>) -> bool {
    matches!(id, Some(ElementId::Name(id)) if id.starts_with("exec-tab:") || id.starts_with("log-tab:"))
}

fn drag(window: &mut Window, cx: &mut App, size: f32) {
    let start = window.find("session-dock-resize").bounds().center();
    let dock = window.find("session-dock").bounds();
    let end = point(
        start.x,
        dock.bottom() - window.viewport_size().height * (size / 100.),
    );
    let modifiers = Modifiers::default();
    let mut send = |event: gpui_kit::PlatformInput| {
        window.dispatch_event(event, cx);
        window.render_frame(cx);
    };
    let moved = |position, pressed_button| {
        MouseMoveEvent {
            position,
            pressed_button,
            modifiers,
        }
        .to_platform_input()
    };
    send(moved(start, None));
    send(
        MouseDownEvent {
            button: MouseButton::Left,
            position: start,
            modifiers,
            click_count: 1,
            first_mouse: false,
        }
        .to_platform_input(),
    );
    send(moved(end, Some(MouseButton::Left)));
    send(
        MouseUpEvent {
            button: MouseButton::Left,
            position: end,
            modifiers,
            click_count: 1,
        }
        .to_platform_input(),
    );
}

pub fn apply(window: &mut Window, cx: &mut App, step: &Value) -> bool {
    match string(step, "action") {
        "dockControl" => match string(step, "operation") {
            operation @ ("collapse" | "expand") => {
                let label = if operation == "collapse" {
                    "Collapse session dock"
                } else {
                    "Expand session dock"
                };
                assert_eq!(window.find("session-dock-toggle").label(), Some(label));
                window.click("session-dock-toggle", cx);
            }
            "openLogs" => {
                super::scroll::reveal(window, "detail-body", "log-dock", cx);
                window.click("log-dock", cx);
            }
            "showLogs" => window.click("logs-show-dock", cx),
            "anotherLogs" => window.click("logs-another", cx),
            "reconnectLogs" => window.click("log-reconnect", cx),
            "switchFocus" => window.press("ctrl-f6", cx),
            "key" => {
                window.click("session-dock-resize", cx);
                window.press(&string(step, "key").replace("Arrow", "").to_lowercase(), cx);
            }
            "scrollTabs" => {
                let position = window.find("session-dock-tabs").bounds().center();
                let delta = if string(step, "to") == "start" {
                    2000.
                } else {
                    -2000.
                };
                window.dispatch_event(
                    MouseMoveEvent {
                        position,
                        pressed_button: None,
                        modifiers: Modifiers::default(),
                    }
                    .to_platform_input(),
                    cx,
                );
                window.render_frame(cx);
                window.dispatch_event(
                    ScrollEvent {
                        position,
                        delta: ScrollDelta::Pixels(point(px(0.), px(delta))),
                        ..Default::default()
                    }
                    .to_platform_input(),
                    cx,
                );
                window.render_frame(cx);
            }
            "drag" => drag(window, cx, number(step, "size") as f32),
            other => panic!("unknown dock operation {other}"),
        },
        "expectDockLogs" => {
            let logs = window.within("session-dock-logs");
            let lines = number(step, "lines") as usize;
            let count = format!("· {lines} line{}", if lines == 1 { "" } else { "s" });
            assert_eq!(logs.find("log-status-count").label(), Some(count.as_str()));
            if let Some(text) = step["contains"].as_str() {
                let dock = ElementId::Name("session-dock-logs".into());
                assert!(
                    window.elements().iter().any(|node| {
                        node.path().contains(&dock)
                            && matches!(node.path().last(), Some(ElementId::NamedInteger(id, _)) if id.as_ref() == "log-row")
                            && node.label().is_some_and(|label| label.contains(text))
                    }),
                    "no docked log row contains {text}"
                );
            }
        }
        "expectDock" => {
            let tabs: Vec<_> = window
                .elements()
                .iter()
                .filter(|node| dock_tab(node.path().last()))
                .map(|node| node.label().unwrap_or_default().to_owned())
                .collect();
            assert_eq!(serde_json::json!(tabs), step["tabs"]);
            if tabs.is_empty() {
                assert!(window.try_find("session-dock").is_none());
                return true;
            }
            // The dock and its terminal stay inside the window, whatever its size.
            let dock = window.find("session-dock").bounds();
            let viewport = window.viewport_size();
            assert!(
                dock.top().as_f32() >= 0. && dock.left().as_f32() >= 0.,
                "{dock:?}"
            );
            assert!(
                dock.bottom() <= viewport.height && dock.right() <= viewport.width,
                "{dock:?}"
            );
            if let Some(collapsed) = step["collapsed"].as_bool() {
                let body = window.try_find("exec-terminal").is_some()
                    || window.try_find("session-dock-logs").is_some();
                assert_eq!(!body, collapsed);
            }
            if let Some(size) = step["size"].as_u64() {
                assert_eq!(
                    window.find("session-dock-resize").value(),
                    Some(size.to_string().as_str())
                );
                let expected = (viewport.height.as_f32() * size as f32 / 100.).max(160.);
                assert!(
                    (dock.size.height.as_f32() - expected).abs() <= 1.,
                    "{dock:?}, expected {expected}"
                );
            }
            if let Some(note) = step["note"].as_str() {
                assert_eq!(window.find("session-dock-note").label(), Some(note));
            }
            if let Some(restart) = step["restart"].as_bool() {
                let shown = window.try_find("exec-restart").is_some()
                    || window.try_find("log-reconnect").is_some();
                assert_eq!(shown, restart);
            }
            if let Some(index) = step["visibleTab"].as_u64() {
                let tab = window
                    .elements()
                    .iter()
                    .filter_map(|node| match node.path().last() {
                        id @ Some(ElementId::Name(name)) if dock_tab(id) => Some(name.to_string()),
                        _ => None,
                    })
                    .nth(index as usize)
                    .expect("the dock has the tab");
                let close = ElementId::Name(tab.replacen("-tab:", "-close:", 1).into());
                let strip = window.find("session-dock-tabs").bounds();
                let left = window.find(ElementId::Name(tab.into())).bounds().left();
                let right = window.find(close).bounds().right();
                assert!(
                    left >= strip.left() - px(1.) && right <= strip.right() + px(1.),
                    "dock tab {index} spans {left:?} to {right:?} outside {strip:?}"
                );
            }
            match step["focus"].as_str() {
                Some("terminal") => {
                    assert_eq!(window.find("exec-terminal").focused(), Some(true))
                }
                Some("tab") => assert!(
                    window.elements().iter().any(|node| {
                        dock_tab(node.path().last())
                            && node.focused() == Some(true)
                            && node.selected() == Some(true)
                    }),
                    "no dock tab holds focus"
                ),
                _ => {}
            }
        }
        _ => return false,
    }
    true
}
