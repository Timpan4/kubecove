//! Multi-object reviewed Plans (ADR 0045) and Node drain (ADR 0046).
use super::detail::resolve_resource;
use super::*;
use gpui_kit::test::ElementSnapshot;
use gpui_kit::{Modifiers, ScrollDelta, point, px};

const BULK_ACTIONS: &str = "bulk-action:";

/// The IDs and labels of the elements that start with `prefix`, in the order they render.
fn listed(window: &gpui_kit::Window, prefix: &str) -> Vec<(String, String)> {
    let mut found: Vec<_> = window
        .elements()
        .iter()
        .filter_map(|element| {
            let id = locate::id(element).to_string();
            let origin = element.bounds().origin;
            let label = element.label().unwrap_or_default().to_owned();
            id.starts_with(prefix)
                .then_some(((origin.y, origin.x), id, label))
        })
        .collect();
    found.sort_by(|(a, ..), (b, ..)| a.partial_cmp(b).expect("finite bounds"));
    found
        .into_iter()
        .map(|(_, id, label)| (id, label))
        .collect()
}

fn labels(window: &gpui_kit::Window, prefix: &str) -> Vec<String> {
    let found = listed(window, prefix).into_iter();
    found.map(|(_, label)| label).collect()
}

/// The ID of the one element with this prefix and label.
fn labeled(window: &gpui_kit::Window, prefix: &str, expected: &str) -> String {
    let all = listed(window, prefix);
    let found = all.iter().find(|(_, label)| label == expected);
    let (id, _) = found.unwrap_or_else(|| panic!("no {prefix} {expected:?} among {all:?}"));
    id.clone()
}

fn assert_label(window: &gpui_kit::Window, id: &str, expected: &str) {
    let element = window
        .try_find(id.to_owned())
        .unwrap_or_else(|| panic!("{id} does not show, expected {expected:?}"));
    assert_eq!(element.label(), Some(expected), "{id}");
}

/// The part of an item's element IDs that names the item.
fn item(window: &gpui_kit::Window, object: &str) -> String {
    let id = labeled(window, "plan-item:", object);
    id.trim_start_matches("plan-item:").to_owned()
}

fn assert_objects(window: &gpui_kit::Window, step: &Value) {
    let objects: Vec<_> = listed(window, "plan-item:")
        .into_iter()
        .map(|(id, title)| {
            let id = id.replacen("plan-item:", "plan-item-state:", 1);
            let state = window.find(id).label().unwrap_or_default().to_owned();
            format!("{title}: {state}")
        })
        .collect();
    assert_eq!(objects, strings(step, "objects"));
}

/// Scrolls the row in, with its checkbox. Returns the checkbox's ID.
fn checkbox(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) -> String {
    let namespace = match string(step, "namespace") {
        // What the table shows for a cluster-scoped object.
        "—" => "",
        namespace => namespace,
    };
    let (kind, name) = (string(step, "kind"), string(step, "name"));
    let row = resolve_resource(window, &format!("resource:{kind}:{namespace}:{name}"), cx)
        .unwrap_or_else(|| panic!("{kind} {name} is not in the table"));
    let id = row.replacen("resource:", "select:", 1);
    // A Tab walk in one window update leaves the table scrolled to its last columns, and finding
    // the row brings only its name back. The checkbox is left of the name.
    let hidden =
        window.find("resource-table").bounds().left() - window.find(id.clone()).bounds().left();
    if hidden > px(0.) {
        let delta = ScrollDelta::Pixels(point(hidden, px(0.)));
        window.scroll("resource-table", delta, cx);
    }
    id
}

fn is_checked(element: &ElementSnapshot) -> bool {
    element.checked() == Some(true)
}

fn shows_policy(window: &gpui_kit::Window, policy: &str) -> bool {
    let id = labeled(window, "plan-policy:", policy);
    window.find(id).selected() == Some(true)
}

fn drain_option(window: &gpui_kit::Window, label: &str) -> String {
    let id = [
        "drain-ignore-daemon-sets",
        "drain-delete-empty-dir",
        "drain-evict-unmanaged",
    ]
    .into_iter()
    .find(|id| window.find(*id).label() == Some(label));
    id.unwrap_or_else(|| panic!("no drain option {label:?}"))
        .to_owned()
}

/// Applies a step that changes or counts what the fixture saw, before the window acts.
pub(super) fn prepare(backend: &Fixture, step: &Value) {
    let plans = &backend.areas.plans;
    match string(step, "action") {
        "configurePlans" => plans.configure(string(step, "state")),
        "expectPlanStarts" => assert_eq!(plans.starts(), number(step, "count")),
        _ => {}
    }
}

/// Whether the step reads a run, which the client polls once a second.
pub(super) fn follows_run(step: &Value) -> bool {
    matches!(
        string(step, "action"),
        "expectPlanRun"
            | "expectPlanResults"
            | "expectPlanMessage"
            | "expectPlanAdvice"
            | "expectPlanNotice"
            | "expectPlanError"
    )
}

pub(super) fn act(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) -> bool {
    let action = string(step, "action");
    let owned = ["Plan", "RowSelection", "BulkAction", "Drain"];
    if !(owned.iter().any(|part| action.contains(part))
        || matches!(
            action,
            "toggleShownRows"
                | "selectMatchingRows"
                | "expectRowSelected"
                | "expectRowNotSelectable"
                | "openNode"
        ))
    {
        return false;
    }
    window.render_frame(cx);
    act_on_rows(window, cx, step) || act_on_node(window, cx, step) || act_on_plan(window, cx, step)
}

fn act_on_rows(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) -> bool {
    match string(step, "action") {
        "toggleRowSelection" => {
            let id = checkbox(window, cx, step);
            let range = step["range"] == true;
            if step["key"].is_string() {
                resource_table::tab_to(window, id, cx);
                window.press(if range { "shift-space" } else { "space" }, cx);
            } else {
                let modifiers = Modifiers {
                    shift: range,
                    ..Default::default()
                };
                window.click_with_modifiers(id, modifiers, cx);
            }
        }
        "extendRowSelection" => {
            let key = match string(step, "key") {
                "ArrowDown" => "shift-down",
                "ArrowUp" => "shift-up",
                other => panic!("unknown key {other}"),
            };
            window.press(key, cx);
        }
        "toggleShownRows" => window.click("bulk-select-page", cx),
        "selectMatchingRows" => {
            let label = format!("Select all {} matching", number(step, "count"));
            assert_label(window, "bulk-select-matching", &label);
            window.click("bulk-select-matching", cx);
        }
        "clearRowSelection" => window.click("bulk-clear", cx),
        "expectRowSelection" => match string(step, "text") {
            "" => assert!(window.try_find("bulk-bar").is_none(), "rows are selected"),
            text => assert_label(window, "bulk-count", text),
        },
        "expectRowSelected" => {
            let id = checkbox(window, cx, step);
            let selected = is_checked(&window.find(id));
            assert_eq!(selected, step["selected"] == true, "{step}");
        }
        "expectRowNotSelectable" => {
            let id = checkbox(window, cx, step);
            assert_eq!(window.find(id.clone()).disabled(), Some(true), "{step}");
            window.click(id.clone(), cx);
            window.render_frame(cx);
            assert!(!is_checked(&window.find(id)), "{step}");
        }
        "expectBulkActions" => {
            assert_eq!(labels(window, BULK_ACTIONS), strings(step, "labels"));
            if let Some(reason) = step["reason"].as_str() {
                assert_label(window, "bulk-reason", reason);
            }
        }
        "reviewBulkAction" => {
            let id = labeled(window, BULK_ACTIONS, string(step, "label"));
            window.click(id, cx);
        }
        _ => return false,
    }
    true
}

fn act_on_node(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) -> bool {
    match string(step, "action") {
        "openNode" => {
            let target = format!("resource:Node::{}", string(step, "name"));
            let row = resolve_resource(window, &target, cx).expect("the Node is in the table");
            window.within("resource-table").click(row, cx);
        }
        "setDrainOption" => {
            let id = drain_option(window, string(step, "label"));
            if is_checked(&window.find(id.clone())) != (step["checked"] == true) {
                reveal(window, "detail-body", &id, cx);
                window.click(id, cx);
            }
        }
        "setDrainSeconds" => {
            let id = match string(step, "label") {
                "Grace period in seconds" => "drain-grace-period",
                "Wait per Pod in seconds" => "drain-pod-timeout",
                other => panic!("no drain field {other:?}"),
            };
            reveal(window, "detail-body", id, cx);
            replace_text(window, cx, id, string(step, "value"));
        }
        "expectDrainError" => assert_label(window, "drain-error", string(step, "text")),
        "reviewNodeDrain" => {
            reveal(window, "detail-body", "drain-review", cx);
            window.click("drain-review", cx);
        }
        _ => return false,
    }
    true
}

fn act_on_plan(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) -> bool {
    match string(step, "action") {
        "expectPlanReview" => {
            assert_label(window, "plan-dialog", string(step, "title"));
            assert_label(window, "plan-context", string(step, "context"));
            assert_label(window, "plan-objects", string(step, "summary"));
            match step["confirm"].as_str() {
                Some(confirm) => assert_label(window, "plan-confirm", confirm),
                None => assert!(window.try_find("plan-confirm").is_none()),
            }
            if let Some(blocked) = step["blocked"].as_str() {
                assert_label(window, "plan-blocked", blocked);
                assert_label(window, "plan-cancel", "Cancel");
                assert_label(window, "plan-review-again", "Review again");
            }
        }
        "expectPlanObjects" | "expectPlanResults" => assert_objects(window, step),
        "expectPlanNotes" => {
            let prefix = format!("plan-item-note:{}:", item(window, string(step, "object")));
            assert_eq!(labels(window, &prefix), strings(step, "notes"));
        }
        "expectPlanDiff" => {
            let object = string(step, "object");
            let id = item(window, object);
            let toggle = format!("plan-item-diff-toggle:{id}");
            assert_label(window, &toggle, &format!("Changes of {object}"));
            if window.find(toggle.clone()).expanded() != Some(true) {
                reveal(window, "plan-scroll", &toggle, cx);
                window.click(toggle, cx);
                window.render_frame(cx);
            }
            let diff = window.find(format!("plan-item-diff-frame:{id}"));
            assert_eq!(diff.label(), Some(&*format!("Diff of {object}")));
            let changed: Vec<_> = (diff.description().unwrap_or_default().lines())
                .filter(|line| !line.starts_with("+++") && !line.starts_with("---"))
                .filter_map(|line| {
                    let sign = line.chars().next().filter(|sign| "+-".contains(*sign))?;
                    Some(format!("{sign} {}", line[1..].trim()))
                })
                .collect();
            assert_eq!(changed, strings(step, "lines"));
        }
        "setPlanFailurePolicy" => {
            let id = labeled(window, "plan-policy:", string(step, "policy"));
            window.click(id, cx);
        }
        "expectPlanFailurePolicy" => {
            assert!(shows_policy(window, string(step, "policy")), "{step}");
        }
        "confirmPlan" => {
            assert_label(window, "plan-confirm", string(step, "label"));
            // Only one start may arrive.
            window.click("plan-confirm", cx);
            window.click("plan-confirm", cx);
        }
        "expectPlanError" => assert_label(window, "plan-error", string(step, "text")),
        "closePlan" => {
            let id = ["plan-cancel", "plan-close"]
                .into_iter()
                .find(|id| window.try_find(*id).is_some())
                .expect("the dialog has a button that closes it");
            window.click(id, cx);
        }
        "expectPlanRun" => {
            assert_label(window, "plan-dialog", string(step, "title"));
            assert_label(window, "plan-status", string(step, "state"));
            assert_label(window, "plan-counts", string(step, "summary"));
        }
        "expectPlanMessage" => {
            let id = item(window, string(step, "object"));
            let id = format!("plan-item-message:{id}");
            assert_label(window, &id, string(step, "text"));
        }
        "expectPlanAdvice" => {
            let expected = string(step, "text");
            let found = [
                "plan-applied",
                "plan-unconfirmed",
                "plan-data-loss",
                "plan-controls",
            ]
            .into_iter()
            .filter_map(|id| window.try_find(id))
            .any(|element| element.label() == Some(expected));
            assert!(found, "the Plan does not say {expected:?}");
        }
        "stopPlan" => {
            assert_label(window, "plan-stop", "Stop after this object");
            window.click("plan-stop", cx);
        }
        "expectPlanNotice" => {
            assert_label(window, "plan-notice", "Plan run");
            assert_label(window, "plan-notice-name", string(step, "name"));
            assert_label(window, "plan-notice-state", string(step, "state"));
        }
        "openPlanRun" => window.click("plan-notice-show", cx),
        // The fixture already answered these.
        "configurePlans" | "expectPlanStarts" => {}
        _ => return false,
    }
    true
}

/// The dialog closes on an event of its view, which GPUI delivers after the window update that
/// clicked the button.
pub(super) fn finish(window: &gpui_kit::Window, step: &Value) {
    if step["action"] == "closePlan" {
        assert!(
            window.try_find("plan-dialog").is_none(),
            "the dialog stays open"
        );
    }
}
