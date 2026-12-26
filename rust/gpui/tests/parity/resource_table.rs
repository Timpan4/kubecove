//! Resource table steps: sortable headers, collapsible group rows, whole-row
//! opening, the columns a page admits, the text each cell shows and row activity.

use super::*;
use gpui_kit::test::TestEventExt;
use gpui_kit::{InputEvent, ScrollDelta, ScrollEvent, point, px};

fn reveal_cell(window: &mut gpui_kit::Window, id: &str, cx: &mut gpui_kit::App) {
    reveal(window, "resources", "resource-table", cx);
    assert!(
        scroll::seek(window, cx, "resource-table", id),
        "resource table did not render {id} after scrolling"
    );
    let target = window.find(id.to_owned());
    // A clipped header is visible even if its activation point is outside the viewport.
    let bounds = window.find("resource-table").bounds();
    let center = target.bounds().center().x;
    if !target.visible() || center < bounds.left() || center >= bounds.right() {
        let position = bounds.origin + point(px(4.), px(4.));
        window.pointer_move(position, None, cx);
        window.dispatch_event(
            ScrollEvent {
                position,
                delta: ScrollDelta::Pixels(point(
                    bounds.center().x - target.bounds().center().x,
                    px(0.),
                )),
                ..Default::default()
            }
            .to_platform_input(),
            cx,
        );
        window.render_frame(cx);
        let x = window.find(id.to_owned()).bounds().center().x;
        assert!(
            x >= bounds.left() && x < bounds.right(),
            "{id} remains horizontally clipped"
        );
    }
}

/// The element ID of the row a step names, scrolled into the table.
fn resolved_row(window: &mut gpui_kit::Window, step: &Value, cx: &mut gpui_kit::App) -> String {
    let target = row(step);
    detail::resolve_resource(window, &target, cx)
        .unwrap_or_else(|| panic!("resource table did not render {target}"))
}

/// The column a step names as its element ids hold it: a generic column's
/// label, or `printer:<type>:<name>` of one the listed custom kind declares.
fn column_key(window: &mut gpui_kit::Window, step: &Value, cx: &mut gpui_kit::App) -> String {
    let column = string(step, "column");
    reveal(window, "resources", "resource-table", cx);
    if window.try_find(format!("sort:{column}")).is_some() {
        return column.to_owned();
    }
    window
        .within("resource-table")
        .elements()
        .iter()
        .find_map(|element| {
            let id = locate::id(element).to_string();
            let key = id.strip_prefix("sort:")?;
            (declared_name(key) == Some(column)).then(|| key.to_owned())
        })
        .unwrap_or_else(|| column.to_owned())
}

/// The name in a declared column's `printer:<type>:<name>`.
fn declared_name(key: &str) -> Option<&str> {
    Some(key.strip_prefix("printer:")?.split_once(':')?.1)
}

/// Read the full virtualized page in display order. Row IDs are
/// resource:kind:namespace:name:context, including a context for duplicate names.
fn ordered_names(
    window: &mut gpui_kit::Window,
    cx: &mut gpui_kit::App,
    expected: &[String],
) -> Vec<String> {
    detail::table_rows(window, "resource", cx)
        .into_iter()
        .map(|id| id.split(':').nth(3).expect("resource name").to_owned())
        .filter(|name| expected.contains(name))
        .collect()
}

/// The kit's observer misses a control whose focus handle `targets.rs` adds.
/// The app reports that one itself.
fn has_focus(window: &gpui_kit::Window, id: &gpui_kit::ElementId, cx: &gpui_kit::App) -> bool {
    locate::focus_state(&window.find(id.clone())) == Some(true)
        || kubecove_gpui::focused_control(window, cx).as_ref() == Some(id)
}

/// Presses Tab until the control `id` has keyboard focus, as a keyboard user
/// reaches it, so a control outside the Tab order fails the step. GPUI's scoped
/// `press` dispatches to the current focus and does not move it.
pub(crate) fn tab_to(
    window: &mut gpui_kit::Window,
    id: impl Into<gpui_kit::ElementId>,
    cx: &mut gpui_kit::App,
) {
    let id = id.into();
    window.render_frame(cx);
    if has_focus(window, &id, cx) {
        return;
    }
    // Tab landing on a control it already visited means it cycled, or stayed in a
    // control that keeps Tab, such as the terminal.
    let mut visited: Vec<gpui_kit::FocusHandle> = Vec::new();
    loop {
        window.press("tab", cx);
        window.render_frame(cx);
        if has_focus(window, &id, cx) {
            return;
        }
        let focused = window.focused(cx).expect("Tab focused no control");
        assert!(
            !visited.contains(&focused),
            "Tab returned to a visited control without reaching {id:?}"
        );
        visited.push(focused);
    }
}

fn activation_key(step: &Value) -> Option<&'static str> {
    step["key"].as_str().map(|key| match key {
        "Enter" => "enter",
        "Space" => "space",
        other => panic!("unknown activation key: {other}"),
    })
}

/// Clicks the control `id` inside `scope`, or with a `key` reaches it with Tab
/// and presses the key.
pub(crate) fn activate(
    window: &mut gpui_kit::Window,
    scope: &'static str,
    id: gpui_kit::ElementId,
    step: &Value,
    cx: &mut gpui_kit::App,
) {
    match activation_key(step) {
        Some(key) => {
            tab_to(window, id.clone(), cx);
            window.within(id).press(key, cx);
        }
        None => locate::click_in(window, scope, id, cx),
    }
}

pub(super) fn act(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) -> bool {
    match string(step, "action") {
        "pressResourceRow" => {
            let id = resolved_row(window, step, cx);
            reveal_cell(window, &id, cx);
            tab_to(window, id.clone(), cx);
            let key = if string(step, "key") == "Enter" {
                "enter"
            } else {
                "space"
            };
            window.within(id).press(key, cx);
        }
        "setResourceGrouping" => {
            window.click(format!("grouping:{}", string(step, "mode")), cx);
        }
        "expectResourceGrouping" => {
            let mode = string(step, "mode");
            assert_eq!(
                window.find(format!("grouping:{mode}")).description(),
                Some("pressed")
            );
            if mode != "Owner + kind" {
                let headers = detail::table_rows(window, "group-row", cx);
                assert!(
                    headers.iter().all(|id| !id.contains("::type:")),
                    "{headers:?}"
                );
                if mode == "Flat" {
                    assert!(headers.is_empty(), "{headers:?}");
                }
            }
        }
        "sortResourceTable" => {
            let id = format!("sort:{}", column_key(window, step, cx));
            reveal_cell(window, &id, cx);
            activate(window, "resource-table", id.into(), step, cx);
        }
        "expectResourceOrder" => {
            let expected = strings(step, "names");
            assert_eq!(ordered_names(window, cx, &expected), expected);
        }
        action @ ("toggleResourceGroup" | "expectResourceGroup") => {
            // Scanning for a missing row can leave the virtualized heading offscreen.
            detail::scan_table(window, cx, |window| {
                use gpui_kit::test::TestQueryExt;
                window
                    .elements()
                    .iter()
                    .any(|element| element.label() == Some(string(step, "label")))
            });
            let group = window
                .within("resource-table")
                .find_by_label(string(step, "label"));
            if action == "toggleResourceGroup" {
                activate(window, "resource-table", locate::id(&group), step, cx);
                return true;
            }
            let expected = if step["expanded"] == true {
                "expanded"
            } else {
                "collapsed"
            };
            assert_eq!(group.description(), Some(expected));
        }
        "openResourceRow" => {
            let cell = format!(
                "cell:{}:{}",
                column_key(window, step, cx),
                resolved_row(window, step, cx)
            );
            reveal_cell(window, &cell, cx);
            window.click(cell, cx);
        }
        "expectResourceCell" => {
            let cell = format!(
                "cell:{}:{}",
                column_key(window, step, cx),
                resolved_row(window, step, cx)
            );
            reveal_cell(window, &cell, cx);
            assert_eq!(window.find(cell).label(), Some(string(step, "text")));
        }
        "expectResourceCellFits" => {
            let column = column_key(window, step, cx);
            let row = resolved_row(window, step, cx);
            let cell = format!("cell:{column}:{row}");
            let value = format!("value:{column}:{row}");
            reveal_cell(window, &cell, cx);
            let outer = window.find(cell);
            let inner = window.find(value);
            assert_eq!(outer.label(), Some(string(step, "text")));
            assert_eq!(inner.description(), Some(string(step, "text")));
            let (cell_bounds, value_bounds) = (outer.bounds(), inner.bounds());
            assert!(
                value_bounds.left() >= cell_bounds.left()
                    && value_bounds.right() <= cell_bounds.right(),
                "{column} value escapes its cell"
            );
            assert!(
                value_bounds.size.width < cell_bounds.size.width,
                "{column} value fills its cell's padding"
            );
            // `truncated` is not checked here. This driver shapes text with GPUI's
            // `NoopTextSystem`, where every glyph is 0.6 em wide, so its widths say nothing about
            // the bundled fonts. `tests/text_fit.rs` checks truncation with the real text system.
        }
        "expectResourceColumns" => {
            reveal(window, "resources", "resource-table", cx);
            // Sortable headers are `sort:<label>` buttons; the others are `head:<label>`.
            let mut headers: Vec<_> = window
                .within("resource-table")
                .elements()
                .iter()
                .filter_map(|element| {
                    let id = locate::id(element).to_string();
                    let label = id
                        .strip_prefix("sort:")
                        .or_else(|| id.strip_prefix("head:"))?;
                    let label = declared_name(label).unwrap_or(label);
                    (!label.is_empty()).then(|| (element.bounds().left(), label.to_owned()))
                })
                .collect();
            headers.sort_by(|a, b| a.0.partial_cmp(&b.0).expect("header positions are finite"));
            let labels: Vec<String> = headers.into_iter().map(|(_, label)| label).collect();
            assert_eq!(labels, strings(step, "columns"));
        }
        "expectResourceActivity" => {
            let id = format!(
                "activity:status:{}:{}:{}",
                string(step, "kind"),
                string(step, "namespace"),
                string(step, "name")
            );
            let state = string(step, "state");
            assert!(
                detail::scan_table(window, cx, |window| window.try_find(id.clone()).is_some()),
                "missing {id}"
            );
            assert_eq!(window.find(id.clone()).description(), Some(state));
            // An active arc asks for the next frame; a paused one leaves the window idle.
            window.render_frame(cx);
            window.simulate_next_frame(cx);
            window.render_frame(cx);
            let scheduled = window.simulate_next_frame(cx);
            if state == "active" {
                assert!(scheduled > 0, "active activity scheduled no frame");
            } else {
                assert_eq!(scheduled, 0, "paused activity scheduled frames");
            }
        }
        _ => return false,
    }
    true
}
