//! The profile section on the Details tab, which a workload shows as related objects.
use super::*;
use gpui_kit::test::ElementSnapshot;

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

/// The lines of every row with this label: its value, its state and its note.
fn rows(window: &gpui_kit::Window, label: &str) -> Vec<Vec<String>> {
    indexed(window, "profile-row:")
        .into_iter()
        .filter(|(_, row)| row.label() == Some(label))
        .map(|(_, row)| {
            let text = row.description().unwrap_or_default();
            text.lines().map(str::to_owned).collect()
        })
        .collect()
}

fn open_button(window: &gpui_kit::Window, object: &str) -> Option<String> {
    let label = format!("Open {object}");
    indexed(window, "profile-open:")
        .into_iter()
        .find(|(_, button)| button.label() == Some(label.as_str()))
        .map(|(id, _)| id)
}

/// Applies a step that changes the fixture's cluster, before the window acts.
pub(super) fn prepare(backend: &Fixture, step: &Value) {
    if step["action"] == "configureProfiles" {
        *backend.areas.resource_profiles.removed_crd.lock().unwrap() =
            step["removedCrd"].as_str().map(str::to_owned);
    }
}

/// The id of the profile with this title in Settings.
fn settings_id(window: &gpui_kit::Window, title: &str) -> String {
    let entries = indexed(window, "settings-profile:");
    let found = entries
        .iter()
        .find(|(_, entry)| entry.label() == Some(title));
    let (id, _) = found.unwrap_or_else(|| panic!("Settings does not list {title}"));
    id.trim_start_matches("settings-profile:").to_owned()
}

pub(super) fn act(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) -> bool {
    match string(step, "action") {
        "expectProfile" => {
            window.render_frame(cx);
            assert_eq!(
                window.find("profile-title").label(),
                Some(string(step, "title"))
            );
            if let Some(text) = step["text"].as_str() {
                let mut lines = indexed(window, "profile-fallback");
                lines.extend(indexed(window, "profile-note:"));
                assert!(
                    lines.iter().any(|(_, line)| line.label() == Some(text)),
                    "no line {text:?}"
                );
            }
        }
        "expectNoProfile" => {
            window.render_frame(cx);
            assert!(window.try_find("delivery-summary").is_some());
            assert!(window.try_find("profile-title").is_none());
        }
        "expectProfileRow" => {
            window.render_frame(cx);
            let expected: Vec<_> = ["value", "badge", "warning", "note"]
                .into_iter()
                .filter_map(|key| step[key].as_str().map(str::to_owned))
                .collect();
            let shown = rows(window, string(step, "label"));
            assert!(
                shown.contains(&expected),
                "expected {expected:?} among {shown:?}"
            );
        }
        "expectNoProfileRow" => {
            window.render_frame(cx);
            assert!(rows(window, string(step, "label")).is_empty());
        }
        "expectProfileTime" => {
            let shown = rows(window, string(step, "label"));
            let (time, zone) = shown[0][0]
                .split_once(" (")
                .and_then(|(time, _)| time.split_once(" UTC"))
                .unwrap_or_else(|| panic!("not a time with its zone: {shown:?}"));
            let zone = if zone.is_empty() { "+00:00" } else { zone };
            let shown =
                chrono::DateTime::parse_from_str(&format!("{time} {zone}"), "%Y-%m-%d %H:%M %:z")
                    .unwrap();
            let expected = chrono::DateTime::parse_from_rfc3339(string(step, "time")).unwrap();
            assert_eq!(shown.to_utc(), expected.to_utc());
        }
        "openProfileObject" => {
            let object = string(step, "object");
            let id = open_button(window, object).unwrap_or_else(|| panic!("cannot open {object}"));
            reveal(window, "detail-body", &id, cx);
            window.click(id, cx);
        }
        "expectProfileNotOpenable" => {
            let object = string(step, "object");
            let named = indexed(window, "profile-row:").iter().any(|(_, row)| {
                row.description()
                    .is_some_and(|text| text.lines().any(|line| line == object))
            });
            assert!(named, "no row names {object}");
            assert!(
                open_button(window, object).is_none(),
                "{object} can be opened"
            );
        }
        "expectProfileFits" => {
            window.render_frame(cx);
            let body = window.find("detail-body").bounds();
            let shown = indexed(window, "profile-");
            assert!(!shown.is_empty(), "no profile section");
            for (id, element) in shown {
                let bounds = element.bounds();
                assert!(
                    bounds.left() >= body.left() && bounds.right() <= body.right(),
                    "{id} at {bounds:?} leaves the detail body at {body:?}"
                );
            }
        }
        "configureProfiles" => {}
        "refreshProfile" => {
            reveal(window, "detail-body", "profile-refresh", cx);
            window.click("profile-refresh", cx);
        }
        "checkProfile" => {
            let id = settings_id(window, string(step, "profile"));
            let check = format!("settings-profile-check:{id}");
            locate::click_in(window, "page", check.into(), cx);
        }
        "expectProfileSupport" => {
            window.render_frame(cx);
            let id = settings_id(window, string(step, "profile"));
            let shown = window.find(format!("settings-profile-support:{id}"));
            assert_eq!(shown.label(), Some(string(step, "support")));
            assert_eq!(shown.description(), Some(string(step, "text")));
        }
        "expectProfileRead" => {
            let id = settings_id(window, string(step, "profile"));
            let reads = indexed(window, &format!("settings-profile-read:{id}:"));
            let permission = string(step, "permission");
            let (_, shown) = reads
                .iter()
                .find(|(_, read)| read.label() == Some(permission))
                .unwrap_or_else(|| panic!("the check does not list {permission}"));
            let expected: Vec<_> = ["state", "note"]
                .into_iter()
                .filter_map(|key| step[key].as_str())
                .collect();
            assert_eq!(shown.description(), Some(expected.join("\n").as_str()));
        }
        _ => return false,
    }
    true
}
