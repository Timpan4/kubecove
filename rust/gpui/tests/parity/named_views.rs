//! Named view steps: the dialog that saves, opens, renames and deletes views,
//! the opened view's notice, typed search filters and going back to a row.

use super::resource_table::tab_to;
use super::*;
use gpui_kit::test::TestEventExt;
use gpui_kit::{App, ElementId, InputEvent, ScrollDelta, ScrollEvent, Window, point, px};

const DIALOG: &str = "named-views-dialog";

/// Clicks a control, or reaches it with Tab and presses Enter.
fn use_control(window: &mut Window, id: ElementId, step: &Value, cx: &mut App) {
    if string(step, "via") == "keyboard" {
        tab_to(window, id.clone(), cx);
        window.press("enter", cx);
    } else {
        window.click(id, cx);
    }
    window.render_frame(cx);
}

/// The control labeled `label` in the dialog.
fn in_dialog(window: &mut Window, label: &str) -> ElementId {
    locate::id(&window.within(DIALOG).find_by_label(label))
}

/// The labels of every element whose ID starts with `prefix`, in order.
fn labels(window: &Window, prefix: &str) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    window
        .elements()
        .iter()
        .filter(|element| {
            let id = locate::id(element);
            let name = match &id {
                ElementId::NamedInteger(name, _) => name.to_string(),
                other => other.to_string(),
            };
            name.starts_with(prefix) && seen.insert(id)
        })
        .map(|element| element.label().unwrap_or_default().to_owned())
        .collect()
}

fn has_text(window: &Window, text: &str) -> bool {
    window
        .elements()
        .iter()
        .any(|element| element.label() == Some(text))
}

/// How far the table is scrolled down.
fn table_scroll(window: &Window) -> f32 {
    let viewport = window.find("resource-table").bounds().top();
    f32::from(viewport - window.find("table-content").bounds().top())
}

pub(super) fn act(window: &mut Window, cx: &mut App, step: &Value) -> bool {
    let name = || string(step, "name");
    match string(step, "action") {
        "openNamedViews" => {
            use_control(window, "panel-control:Named views".into(), step, cx);
            assert!(window.find(DIALOG).visible());
        }
        "closeNamedViews" => {
            window.click("named-views-close", cx);
            window.render_frame(cx);
            assert!(window.try_find(DIALOG).is_none(), "the dialog stays open");
        }
        "escapeNamedViews" => {
            window.press("escape", cx);
            window.render_frame(cx);
            assert_eq!(window.try_find(DIALOG).is_some(), step["open"] == true);
            assert!(window.try_find("named-view-rename").is_none());
        }
        "saveNamedView" => {
            replace_text(window, cx, "named-view-name", name());
            if string(step, "via") == "keyboard" {
                window.press("enter", cx);
            } else {
                window.click("named-view-save", cx);
            }
        }
        "openNamedView" => {
            let id = in_dialog(window, &format!("Open view {}", name()));
            use_control(window, id, step, cx);
        }
        "renameNamedView" => {
            let id = in_dialog(window, &format!("Rename view {}", name()));
            use_control(window, id, step, cx);
            // Renaming starts in the field, so the keyboard path types without moving focus.
            assert_eq!(
                locate::focus_state(&window.find("named-view-rename")),
                Some(true)
            );
            window.press("secondary-a", cx);
            window.input(string(step, "to"), cx);
            if step["save"] == true {
                if string(step, "via") == "keyboard" {
                    window.press("enter", cx);
                } else {
                    window.click("named-view-rename-save", cx);
                }
            }
        }
        "deleteNamedView" => {
            let id = in_dialog(window, &format!("Delete view {}", name()));
            use_control(window, id, step, cx);
            if string(step, "via") == "keyboard" {
                // The confirmation takes focus.
                window.press("enter", cx);
            } else {
                window.click("named-view-delete-confirm", cx);
            }
        }
        "expectNamedViews" => {
            let found: Vec<_> = labels(window, "named-view-open:")
                .into_iter()
                .map(|label| label.replacen("Open view ", "", 1))
                .collect();
            assert_eq!(found, strings(step, "names"));
        }
        "expectNamedViewsText" => assert!(
            window
                .within(DIALOG)
                .try_find_by_label(string(step, "text"))
                .is_some(),
            "{} is not in the dialog",
            string(step, "text")
        ),
        "expectNoNamedViewsText" => assert!(
            window
                .within(DIALOG)
                .find_all_by_label(string(step, "text"))
                .is_empty(),
            "{} is still in the dialog",
            string(step, "text")
        ),
        "expectNamedViewNotice" => {
            let changed = step["changed"] == true;
            let suffix = if changed { " · modified" } else { "" };
            assert_eq!(
                window.find("named-view-notice").label(),
                Some(format!("Opened from view \"{}\"{suffix}", name()).as_str())
            );
            assert_eq!(window.try_find("named-view-restore").is_some(), changed);
            assert_eq!(
                labels(window, "named-view-notice-item"),
                strings(step, "notices")
            );
        }
        "restoreNamedView" => use_control(window, "named-view-restore".into(), step, cx),
        "expectNoNamedViewNotice" => assert!(window.try_find("named-view-notice").is_none()),
        "chooseQueryPreset" => {
            let id = format!("resource-query-preset:{}", name());
            use_control(window, id.clone().into(), step, cx);
            assert_eq!(window.find(id).description(), Some("pressed"));
        }
        "expectQueryFilters" => {
            let found: Vec<_> = labels(window, "resource-query-term:")
                .into_iter()
                .map(|label| label.replacen("Remove filter ", "", 1))
                .collect();
            assert_eq!(found, strings(step, "terms"));
        }
        "removeQueryFilter" => {
            let label = format!("Remove filter {}", string(step, "term"));
            let before = labels(window, "resource-query-term:");
            let id = locate::id(
                &window
                    .within("resource-query-filters")
                    .find_by_label(&label),
            );
            use_control(window, id, step, cx);
            if string(step, "via") == "keyboard" {
                // Focus goes to the next filter, or the one before the last, and to
                // the search box after the only one.
                let position = before.iter().position(|own| *own == label).unwrap();
                let next = if before.len() == 1 {
                    "search".into()
                } else {
                    let next = position.min(before.len() - 2);
                    format!("resource-query-term:{next}")
                };
                assert_eq!(locate::focus_state(&window.find(next)), Some(true));
            }
        }
        "expectQueryText" => assert!(
            has_text(window, string(step, "text")),
            "{} is not shown",
            string(step, "text")
        ),
        "scrollResourceTable" => {
            let position = window.find("resource-table").bounds().center();
            let delta = table_scroll(window) - number(step, "top") as f32;
            window.pointer_move(position, None, cx);
            window.dispatch_event(
                ScrollEvent {
                    position,
                    delta: ScrollDelta::Pixels(point(px(0.), px(delta))),
                    ..Default::default()
                }
                .to_platform_input(),
                cx,
            );
        }
        "expectResourceTableScroll" => {
            let scrolled = table_scroll(window);
            assert!(
                (scrolled - number(step, "top") as f32).abs() <= 2.,
                "the resource table is scrolled to {scrolled}"
            );
        }
        "expectRowReturned" => {
            let id = window
                .elements()
                .iter()
                .find(|element| element.description() == Some("Last opened"))
                .map(|element| locate::id(element).to_string())
                .expect("no row is marked as last opened");
            assert!(id.starts_with(&format!("row:{}", row(step))), "{id}");
            let control = id.replacen("row:", "", 1);
            assert_eq!(
                locate::focus_state(&window.find(control)),
                Some(true),
                "the row has no focus"
            );
            let (table, own) = (
                window.find("resource-table").bounds(),
                window.find(id).bounds(),
            );
            assert!(
                own.top() >= table.top() && own.bottom() <= table.bottom(),
                "the returned row is outside the table"
            );
        }
        _ => return false,
    }
    true
}
