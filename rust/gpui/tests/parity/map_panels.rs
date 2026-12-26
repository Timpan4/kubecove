use gpui_kit::test::{TestQueryExt, TestWindowExt};
use serde_json::Value;

/// Map and table collapse, graph focus and the detail splitter. Mirrors `e2e/parity/web-panels.ts`.
pub(super) fn apply(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) -> bool {
    let s = |key: &str| step[key].as_str().expect("string field");
    match s("action") {
        "panelControl" => window.click(format!("panel-control:{}", s("control")), cx),
        "expectPanelControl" => {
            let present = window
                .try_find(format!("panel-control:{}", s("control")))
                .is_some();
            assert_eq!(present, step["present"].as_bool().expect("boolean field"));
        }
        "expectMapBesideTable" => {
            let map = window.find("map-viewport").bounds();
            let table = window.find("resource-table").bounds();
            assert!(
                map.right() < table.left()
                    && map.top() < table.bottom()
                    && map.bottom() > table.top()
            );
            let share = f32::from(map.size.width) / f32::from(map.size.width + table.size.width);
            assert!((share - 0.42).abs() < 0.01, "map share {share}");
        }
        "expectStickyResourceGroups" => {
            use gpui_kit::{ScrollDelta, point, px};
            let positions = |window: &mut gpui_kit::Window| {
                let mut groups: Vec<_> = window
                    .within("resource-table")
                    .elements()
                    .iter()
                    .filter(|item| matches!(item.description(), Some("expanded" | "collapsed")))
                    .map(|item| item.bounds().top())
                    .collect();
                groups.sort_by(|a, b| a.partial_cmp(b).unwrap());
                (
                    window.find("sort:Name").bounds().top(),
                    groups[0],
                    groups[1],
                )
            };
            let before = positions(window);
            window.scroll(
                "resource-table",
                ScrollDelta::Pixels(point(px(0.), px(-16.))),
                cx,
            );
            window.render_frame(cx);
            assert!(
                window.find("table-content").bounds().top()
                    < window.find("resource-table").bounds().top()
            );
            assert_eq!(positions(window), before);
            window.scroll(
                "resource-table",
                ScrollDelta::Pixels(point(px(0.), px(16.))),
                cx,
            );
        }
        "expectMapAboveTable" => {
            let map = window.find("map-viewport").bounds();
            let table = window.find("resource-table").bounds();
            assert!(map.top() >= gpui_kit::px(0.) && map.size.height >= gpui_kit::px(80.));
            assert!(map.bottom() <= table.top());
            let rows = window
                .within("resource-table")
                .elements()
                .iter()
                .filter(|element| {
                    let bounds = element.bounds();
                    element
                        .label()
                        .is_some_and(|label| label.starts_with("Open resource "))
                        && bounds.size.height > gpui_kit::px(0.)
                        && bounds.top() >= table.top()
                        && bounds.bottom() <= table.bottom().min(window.viewport_size().height)
                })
                .count();
            assert!(rows >= 3, "only {rows} resource names visible");
        }
        "expectSelectedRowVisible" => {
            let table = window.find("resource-table").bounds();
            let name = format!(":{}:", s("name"));
            let visible = window
                .within("resource-table")
                .elements()
                .iter()
                .any(|element| {
                    let bounds = element.bounds();
                    element.selected() == Some(true)
                        && matches!(element.path().last(), Some(gpui_kit::ElementId::Name(id)) if id.starts_with("row:resource:") && id.contains(&name))
                        && bounds.size.height > gpui_kit::px(0.)
                        && bounds.top() >= table.top()
                        && bounds.bottom() <= table.bottom().min(window.viewport_size().height)
                });
            assert!(visible, "selected row outside table viewport: {name}");
        }
        "skipGraph" => {
            super::resource_table::tab_to(window, "map-skip-graph", cx);
            window.press("enter", cx);
        }
        "mapKey" => window.press(&s("key").replace('+', "-").to_lowercase(), cx),
        "expectMapFocus" => {
            let focused: Vec<String> = window
                .elements()
                .iter()
                .filter(|element| super::locate::focus_state(element) == Some(true))
                .map(|element| format!("{:?}", element.path().last()))
                .collect();
            assert_eq!(
                window.find(format!("map-node:{}", s("id"))).focused(),
                Some(true),
                "focused elements in the window: {focused:?}"
            );
        }
        "expectNoMapFocus" => assert_ne!(
            window.find(format!("map-node:{}", s("id"))).focused(),
            Some(true)
        ),
        "panMap" => {
            // Drag from the viewport center by the same offset the web driver uses.
            let viewport = window.find("map-viewport").bounds();
            let from = gpui_kit::point(
                viewport.origin.x + viewport.size.width / 2.,
                viewport.origin.y + viewport.size.height / 2.,
            );
            let to = gpui_kit::point(
                from.x + gpui_kit::px(step["dx"].as_f64().expect("number field") as f32),
                from.y + gpui_kit::px(step["dy"].as_f64().expect("number field") as f32),
            );
            window.drag(from, to, cx);
        }
        "expectMapNodeStatus" => {
            let status = window
                .within(format!("map-node:{}", s("id")))
                .find("map-node-status");
            assert!(status.visible());
            assert_eq!(status.label(), Some(s("status")));
            // The parity font has no real glyphs. Check the line box at the current zoom.
            let node = window.find(format!("map-node:{}", s("id"))).bounds();
            let zoom = f32::from(node.size.height) / 98.;
            assert!(f32::from(status.bounds().size.height) >= 16. * zoom - 1.);
        }
        "expectMapNodeInView" => {
            let node = window.find(format!("map-node:{}", s("id"))).bounds();
            let viewport = window.find("map-viewport").bounds();
            let overlaps = f32::from(node.origin.x)
                < f32::from(viewport.origin.x + viewport.size.width)
                && f32::from(node.origin.x + node.size.width) > f32::from(viewport.origin.x)
                && f32::from(node.origin.y) < f32::from(viewport.origin.y + viewport.size.height)
                && f32::from(node.origin.y + node.size.height) > f32::from(viewport.origin.y);
            assert_eq!(overlaps, step["inView"].as_bool().expect("boolean field"));
        }
        "clickMapControl" => window.click(map_control_id(s("control")), cx),
        "expectMapControlFocus" => {
            assert_eq!(
                window.find(map_control_id(s("control"))).focused(),
                Some(true)
            );
        }
        "expectMapZoom" => {
            let expected = format!("{:.2}", step["zoom"].as_f64().expect("number field"));
            assert_eq!(window.find("map-viewport").value(), Some(expected.as_str()));
        }
        "resizeDetail" => {
            window.click("detail-resize", cx);
            window.press(&s("key").replace("Arrow", "").to_lowercase(), cx);
        }
        "expectDetailResize" => {
            let expected = step["value"].to_string();
            assert_eq!(
                window.find("detail-resize").value(),
                Some(expected.as_str())
            );
        }
        _ => return false,
    }
    true
}

/// The test id of a zoom control, named by its xyflow label.
fn map_control_id(label: &str) -> &'static str {
    match label {
        "Zoom In" => "map-zoom-in",
        "Zoom Out" => "map-zoom-out",
        "Fit View" => "map-fit",
        other => panic!("unknown map control: {other}"),
    }
}
