use super::*;

/// Whether two element boxes are apart, so neither draws over the other.
fn apart(a: gpui_kit::Bounds<gpui_kit::Pixels>, b: gpui_kit::Bounds<gpui_kit::Pixels>) -> bool {
    a.right() <= b.left() || b.right() <= a.left() || a.bottom() <= b.top() || b.bottom() <= a.top()
}

pub(super) fn act(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) -> bool {
    match string(step, "action") {
        "expectLogDownload" => {
            reveal(window, "detail-body", "log-download", cx);
            window.click("log-download", cx);
        }
        "setLogTimezone" => {
            let zone = serde_json::from_value(step["zone"].clone()).unwrap();
            map_gestures::inspector(window, cx).update(cx, |inspector, cx| {
                inspector.set_log_timezone_for_parity(zone, cx)
            });
        }
        "fillLocalLogTime" => {
            let field = string(step, "field");
            let id = if field == "start" {
                "log-start"
            } else {
                "log-end"
            };
            let local = chrono::DateTime::parse_from_rfc3339(string(step, "utc"))
                .unwrap()
                .with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string();
            reveal(window, "detail-body", id, cx);
            assert_eq!(
                window.find(id).label(),
                Some(format!("Log {field} local time").as_str())
            );
            replace_text(window, cx, id, &local);
        }
        "expectLogToolbarFit" => {
            let state = string(step, "state");
            let status = window.find("log-status");
            assert!(
                status.label().unwrap_or_default().starts_with(state),
                "status {:?} does not start with {state}",
                status.label()
            );
            let panel = window
                .find("detail-body")
                .bounds()
                .intersect(&gpui_kit::Bounds {
                    origin: Default::default(),
                    size: window.viewport_size(),
                });
            let clip = status.bounds().intersect(&panel);
            // The parity driver's NoopTextSystem gives each glyph 0.6 em. Allow a pixel for snapping.
            for id in ["log-status-state", "log-status-count", "log-status-zone"] {
                let part = window.find(id);
                let label = part.label().expect("visible status text");
                let width = label.chars().count() as f32 * kubecove_gpui::theme::XS_FONT_SIZE * 0.6;
                assert!(
                    part.visible()
                        && part.bounds().intersect(&clip) == part.bounds()
                        && f32::from(part.bounds().size.width) + 1. >= width,
                    "clipped {label}: {:?} inside {clip:?}",
                    part.bounds()
                );
            }
            let action = if state == "Snapshot" {
                "log-reload"
            } else {
                "log-pause"
            };
            let ids = [
                "log-status",
                "log-container",
                "log-previous",
                "log-tail",
                action,
            ];
            for (index, id) in ids.iter().copied().enumerate() {
                let control = window.find(id);
                let bounds = control.bounds();
                assert!(
                    control.visible()
                        && bounds.size.width > gpui_kit::px(0.)
                        && bounds.size.height > gpui_kit::px(0.)
                        && bounds.intersect(&panel) == bounds,
                    "{id} {bounds:?} leaves the detail panel {panel:?}"
                );
                for &other in &ids[index + 1..] {
                    assert!(
                        apart(bounds, window.find(other).bounds()),
                        "{id} overlaps {other}"
                    );
                }
            }
        }
        _ => return false,
    }
    true
}
