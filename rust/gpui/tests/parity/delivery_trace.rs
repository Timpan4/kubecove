//! The Delivery section on the Details tab of a workload or GitOps controller.
use super::*;
use gpui_kit::test::ElementSnapshot;

/// Elements whose own ID is `prefix` followed by indices, such as `delivery-fact:0:2`.
fn indexed(window: &gpui_kit::Window, prefix: &str) -> Vec<(String, ElementSnapshot)> {
    window
        .elements()
        .iter()
        .filter_map(|element| {
            let id = element.path().last()?.to_string();
            id.starts_with(prefix).then(|| (id, element.clone()))
        })
        .collect()
}

/// The ID of the one element in `prefix` that `matches`.
fn only(
    window: &gpui_kit::Window,
    prefix: &str,
    wanted: &str,
    matches: impl Fn(&ElementSnapshot) -> bool,
) -> (String, ElementSnapshot) {
    let all = indexed(window, prefix);
    let labels: Vec<_> = all
        .iter()
        .map(|(_, element)| element.label().unwrap_or_default().to_owned())
        .collect();
    let mut found: Vec<_> = all.into_iter().filter(|(_, e)| matches(e)).collect();
    assert_eq!(found.len(), 1, "one {prefix} {wanted:?} among {labels:?}");
    found.remove(0)
}

fn labeled(window: &gpui_kit::Window, prefix: &str, label: &str) -> (String, ElementSnapshot) {
    only(window, prefix, label, |element| {
        element.label() == Some(label)
    })
}

fn has_line(element: &ElementSnapshot, line: &str) -> bool {
    element
        .description()
        .is_some_and(|text| text.lines().any(|shown| shown == line))
}

/// The instant behind "Next eligible 2026-06-29 20:00 UTC+02:00", in whatever zone the client shows.
fn eligible_instant(line: &str) -> chrono::DateTime<chrono::Utc> {
    let (time, zone) = line
        .strip_prefix("Next eligible ")
        .and_then(|time| time.split_once(" UTC"))
        .unwrap_or_else(|| panic!("the next eligible time does not name its zone: {line}"));
    let zone = if zone.is_empty() { "+00:00" } else { zone };
    chrono::DateTime::parse_from_str(&format!("{time} {zone}"), "%Y-%m-%d %H:%M %:z")
        .unwrap()
        .to_utc()
}

pub(super) fn act(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) -> bool {
    match string(step, "action") {
        "expectDelivery" => {
            window.render_frame(cx);
            assert_eq!(
                window.find("delivery-summary").label(),
                Some(string(step, "summary"))
            );
            assert_eq!(
                window.find("delivery-state").label(),
                Some(string(step, "state"))
            );
        }
        "expectDeliveryBlocker" => {
            let (id, blocker) = labeled(window, "delivery-blocker:", string(step, "title"));
            for key in ["message", "evidence"] {
                let line = string(step, key);
                assert!(
                    has_line(&blocker, line),
                    "missing {line:?} in {:?}",
                    blocker.description()
                );
            }
            let inspect = id.replace("delivery-blocker:", "delivery-inspect:");
            assert_eq!(
                window.find(inspect).label(),
                Some(format!("Inspect {}", string(step, "inspect")).as_str())
            );
            let eligible = blocker
                .description()
                .and_then(|text| text.lines().find(|line| line.starts_with("Next eligible ")))
                .map(eligible_instant);
            let expected = step["eligibleAt"].as_str().map(|value| {
                chrono::DateTime::parse_from_rfc3339(value)
                    .unwrap()
                    .to_utc()
            });
            assert_eq!(eligible, expected);
        }
        "expectDeliveryIdleBlocker" => {
            let (_, blocker) = labeled(window, "delivery-blocker:", string(step, "title"));
            for line in [
                string(step, "message"),
                "No change is known to wait for this.",
            ] {
                assert!(has_line(&blocker, line), "missing {line:?}");
            }
        }
        "inspectDeliveryBlocker" => {
            let label = format!("Inspect {}", string(step, "inspect"));
            let (id, _) = labeled(window, "delivery-inspect:", &label);
            reveal(window, "detail-body", &id, cx);
            window.click(id, cx);
        }
        "expectDeliveryFact" => {
            let (id, _) = labeled(window, "delivery-section:", string(step, "section"));
            let index = id.trim_start_matches("delivery-section:");
            let label = format!("{}: {}", string(step, "label"), string(step, "value"));
            let (_, fact) = labeled(window, &format!("delivery-fact:{index}:"), &label);
            let line = string(step, "evidence");
            assert!(
                has_line(&fact, line),
                "missing {line:?} in {:?}",
                fact.description()
            );
        }
        "openDeliveryObject" => {
            let label = format!("Open {}", string(step, "object"));
            let (id, _) = indexed(window, "delivery-open:")
                .into_iter()
                .find(|(_, element)| element.label() == Some(label.as_str()))
                .unwrap_or_else(|| panic!("no button {label:?}"));
            reveal(window, "detail-body", &id, cx);
            window.click(id, cx);
        }
        "expectDeliveryNotOpenable" => {
            let object = string(step, "object");
            assert!(
                indexed(window, "delivery-fact:").iter().any(|(_, fact)| {
                    fact.label()
                        .is_some_and(|label| label.ends_with(&format!(": {object}")))
                }),
                "no fact names {object}"
            );
            for (prefix, verb) in [("delivery-open:", "Open"), ("delivery-inspect:", "Inspect")] {
                let label = format!("{verb} {object}");
                assert!(
                    !indexed(window, prefix)
                        .iter()
                        .any(|(_, element)| element.label() == Some(label.as_str())),
                    "{object} can be opened"
                );
            }
        }
        "expectDeliveryGap" => {
            labeled(window, "delivery-gap:", string(step, "text"));
        }
        "expectDeliveryFailure" => {
            window.render_frame(cx);
            assert_eq!(
                window.find("delivery-error").label(),
                Some(string(step, "title"))
            );
            assert!(window.try_find("delivery-retry").is_some());
            // A failed read must not read as an answer about ownership.
            assert!(window.try_find("delivery-summary").is_none());
        }
        "retryDelivery" => {
            reveal(window, "detail-body", "delivery-retry", cx);
            window.click("delivery-retry", cx);
        }
        "expectDeliveryFits" => {
            window.render_frame(cx);
            let body = window.find("detail-body").bounds();
            let shown = indexed(window, "delivery-");
            assert!(!shown.is_empty(), "no Delivery section");
            for (id, element) in shown {
                let bounds = element.bounds();
                assert!(
                    bounds.left() >= body.left() && bounds.right() <= body.right(),
                    "{id} at {bounds:?} leaves the detail body at {body:?}"
                );
            }
        }
        "expectDeliveryCopy" => {
            let label = format!("Copy {}: {}", string(step, "label"), string(step, "value"));
            let (id, _) = indexed(window, "delivery-copy")
                .into_iter()
                .find(|(_, element)| element.label() == Some(label.as_str()))
                .unwrap_or_else(|| panic!("no button {label:?}"));
            cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(String::new()));
            reveal(window, "detail-body", &id, cx);
            window.click(id, cx);
            assert_eq!(
                cx.read_from_clipboard()
                    .and_then(|item| item.text())
                    .as_deref(),
                Some(string(step, "value"))
            );
        }
        "expectDeliveryDescribes" => assert_eq!(
            window
                .try_find("delivery-described")
                .unwrap_or_else(|| window.find("delivery-pointer-described"))
                .label(),
            Some(
                format!(
                    "This describes the object you opened, UID {}, not the one that now has its name.",
                    string(step, "uid")
                )
                .as_str()
            )
        ),
        "expectDeliveryPointer" => {
            window.render_frame(cx);
            assert_eq!(
                window.find("delivery-pointer-state").label(),
                Some(string(step, "state"))
            );
            let title = window.find("delivery-pointer-title");
            assert_eq!(
                title
                    .label()
                    .and_then(|title| title.split(" · Next eligible ").next()),
                Some(string(step, "title"))
            );
            assert_eq!(
                window.find("delivery-pointer-message").label(),
                Some(string(step, "message"))
            );
            let inspect = window.try_find("delivery-pointer-inspect");
            assert_eq!(
                inspect
                    .as_ref()
                    .and_then(|button| button.label())
                    .and_then(|label| label.strip_prefix("Inspect ")),
                step["inspect"].as_str()
            );
            // The pointer never repeats the section.
            assert!(window.try_find("delivery-summary").is_none());
        }
        "inspectDeliveryPointer" => {
            reveal(window, "detail-body", "delivery-pointer-inspect", cx);
            window.click("delivery-pointer-inspect", cx);
        }
        "showDelivery" => {
            reveal(window, "detail-body", "delivery-pointer-show", cx);
            window.click("delivery-pointer-show", cx);
        }
        "expectReplacedNotice" => assert_eq!(
            window.find("detail-replaced").label(),
            Some(
                format!(
                    "A different object now has this name. Opened UID {}, live UID {}.",
                    string(step, "opened"),
                    string(step, "live")
                )
                .as_str()
            )
        ),
        _ => return false,
    }
    true
}
