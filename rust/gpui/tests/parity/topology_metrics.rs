use gpui_kit::test::{TestQueryExt, TestWindowExt};
use serde_json::Value;

pub(super) fn apply(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) -> bool {
    let s = |key: &str| step[key].as_str().expect("string field");
    match s("action") {
        "expectTopologyDenied" => {
            let error = window.find("map-error");
            assert!(error.visible());
            assert_eq!(
                error.label(),
                Some("KubeCove does not have permission for this")
            );
        }
        "expectUsageFooter" => assert_eq!(window.find("usage-footer").label(), Some(s("text"))),
        "openUsageTree" => window.click("usage-footer", cx),
        "expectUsageProcess" => assert!(
            window
                .find(format!("usage-process:{}", s("label")))
                .visible()
        ),
        "expectNoUsageFooter" => assert!(window.try_find("usage-footer").is_none()),
        "selectNamespace" => {
            let id = format!("namespace:{}", s("namespace"));
            super::reveal(window, "sidebar-tree", &id, cx);
            window.click(id, cx);
        }
        "setTopologyMode" => window.click(format!("map-mode:{}", s("mode")), cx),
        "expectTopology" => assert_eq!(
            window.find("map-counts").label(),
            Some(format!("{} nodes / {} edges", step["nodes"], step["edges"]).as_str())
        ),
        // Edges are painted, not elements; the Inspector answers for its map.
        "expectTopologyEdge" => {
            let inspector = gpui_kit::base::Root::read(window, cx)
                .view()
                .clone()
                .downcast::<kubecove_gpui::Inspector>()
                .expect("the Inspector is the window's content");
            assert!(inspector.read(cx).map_draws_edge(s("source"), s("target")));
        }
        "expectTopologyEdgeMotion" => {
            window.render_frame(cx);
            let inspector = gpui_kit::base::Root::read(window, cx)
                .view()
                .clone()
                .downcast::<kubecove_gpui::Inspector>()
                .expect("the Inspector is the window's content");
            let want = (
                step["flow"].as_bool().expect("flow"),
                step["pulse"].as_bool().expect("pulse"),
            );
            assert_eq!(
                inspector.read(cx).map_edge_motion(s("source"), s("target")),
                Some(want),
                "edge motion as (flow, pulse)"
            );
            // A pulse asks for every frame. Dashes alone wake on a timer, one step
            // at a time, which `map_edge_motion` reports.
            if want.1 {
                assert!(window.simulate_next_frame(cx) > 0);
            }
        }
        // The runner switches the window, outside this window update.
        "setWindowActive" => {}
        "selectTopologyNode" => {
            let node = format!("map-node:{}", s("id"));
            // Playwright clicks a node once it stops moving, after any transition ends.
            super::map_gestures::settle(window, cx);
            // Beside an open detail the page scrolls, and the map can sit below the window.
            super::scroll::reveal(window, "resources", &node, cx);
            window.click(node, cx)
        }
        "setTopologyGrouped" => {
            if is_grouped(window) != step["grouped"].as_bool().expect("grouped") {
                window.click("map-group-toggle", cx);
            }
        }
        "expectTopologyGrouped" => assert_eq!(
            is_grouped(window),
            step["grouped"].as_bool().expect("grouped")
        ),
        "expectTopologyGroupSummary" => assert_eq!(
            window.find("topology-groups-summary").label(),
            Some(s("text"))
        ),
        "selectTopologyGroup" => {
            let id = reveal_group(window, cx, "topology-group", step);
            window.click(gpui_kit::ElementId::Name(id.into()), cx);
        }
        "expectTopologyGroup" => {
            reveal_group(window, cx, "topology-group", step);
            let objects = window.find(group_id("topology-group-objects", step));
            assert_eq!(objects.label(), Some(step["objects"].to_string().as_str()));
            let notes = window.try_find(group_id("topology-group-notes", step));
            assert_eq!(
                notes.as_ref().and_then(|notes| notes.label()),
                step["notes"].as_str()
            );
        }
        "expectNoTopologyGroup" => {
            let id = group_id("topology-group", step);
            assert!(!super::scroll::seek(window, cx, "topology-groups", &id));
        }
        "openTopologyGroupInTable" => {
            let id = reveal_group(window, cx, "topology-group-open", step);
            window.click(gpui_kit::ElementId::Name(id.into()), cx);
        }
        "expectTableGroup" => assert_eq!(
            window
                .try_find("table-group")
                .as_ref()
                .and_then(|chip| chip.description()),
            Some(s("label")).filter(|label| !label.is_empty())
        ),
        "clearTableGroup" => window.click("table-group", cx),
        "expectTopologyEmpty" => assert_eq!(window.find("map-empty").label(), Some(s("title"))),
        "expectNoTopologyNode" => {
            assert!(window.try_find(format!("map-node:{}", s("id"))).is_none())
        }
        "expectResourceMetrics" => {
            assert!(super::reveal_resource(window, &super::row(step), cx));
            for (column, field) in [("CPU", "cpu"), ("Memory", "memory")] {
                let id = format!(
                    "metric:{}:{}:{}:{column}",
                    s("kind"),
                    s("namespace"),
                    s("name")
                );
                assert_eq!(
                    window.find(id).label(),
                    Some(format!("{column} usage {}", s(field)).as_str())
                );
            }
        }
        "expectMetricsCard" => {
            if window.try_find("metrics-message").is_none() {
                window.click("panel-control:Filters", cx);
                window.render_frame(cx);
            }
            assert_eq!(window.find("metrics-message").label(), Some(s("message")));
            let contexts: Vec<String> = window
                .elements()
                .iter()
                .filter(|element| {
                    super::locate::id(element)
                        .to_string()
                        .starts_with("metrics-context:")
                })
                .filter_map(|element| element.label().map(str::to_owned))
                .collect();
            assert_eq!(contexts, super::strings(step, "contexts"));
        }
        _ => return false,
    }
    true
}

fn is_grouped(window: &gpui_kit::Window) -> bool {
    window.find("map-group-toggle").description() == Some("pressed")
}

/// `part` of the group a step names, as `data-topology-group` names its row on the web.
fn group_id(part: &str, step: &Value) -> String {
    let namespace = step["namespace"].as_str().expect("namespace");
    match (step["kind"].as_str(), step["name"].as_str()) {
        (Some(kind), Some(name)) => format!("{part}:{namespace}/{kind}/{name}"),
        _ => format!("{part}:{namespace}"),
    }
}

/// Scrolls the group list to `part` of the step's group and returns its id.
fn reveal_group(
    window: &mut gpui_kit::Window,
    cx: &mut gpui_kit::App,
    part: &str,
    step: &Value,
) -> String {
    let id = group_id(part, step);
    assert!(
        super::scroll::seek(window, cx, "topology-groups", &id),
        "no topology group {id}"
    );
    id
}
