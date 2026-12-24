//! Recorded-sync retry, termination, server-reported resource actions and recovery evidence.
use super::*;

fn shown(window: &gpui_kit::Window, id: &str) -> Option<gpui_kit::test::ElementSnapshot> {
    window.try_find(id.to_owned())
}

fn label(window: &gpui_kit::Window, id: &str) -> String {
    shown(window, id)
        .unwrap_or_else(|| panic!("no element {id}"))
        .label()
        .unwrap_or_default()
        .to_owned()
}

fn click(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, id: &str) {
    reveal(window, "detail-body", id, cx);
    window.click(id.to_owned(), cx);
}

/// The one button that reads the state again, wherever the unconfirmed result shows.
pub(super) fn state_refresh(window: &gpui_kit::Window) -> &'static str {
    let recovery = shown(window, "recovery-refresh")
        .is_some_and(|button| button.label() == Some("Retry state refresh"));
    if recovery {
        "recovery-refresh"
    } else {
        "argo-state-retry"
    }
}

fn control(window: &gpui_kit::Window, step: &Value) -> String {
    match string(step, "control") {
        "Retry operation" => "argo-operation-retry".into(),
        "Retry state refresh" => state_refresh(window).into(),
        operation => format!("argo-operation:{operation}"),
    }
}

pub(super) fn act(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) -> bool {
    match string(step, "action") {
        // The runner applies the first to the fixture and reads the second from it.
        "configureArgoRecovery" | "expectArgoSubmissions" => {}
        "reviewArgoRecovery" => {
            click(
                window,
                cx,
                &format!("argo-operation:{}", string(step, "control")),
            );
        }
        "expectArgoRecoveryControl" => {
            window.render_frame(cx);
            let id = control(window, step);
            let found = shown(window, &id);
            let expected = step["shown"].as_bool() == Some(true);
            assert_eq!(found.is_some(), expected, "{id} is shown");
            let Some(found) = found else {
                return true;
            };
            // Only the operation buttons can be disabled, and those describe their state.
            if id.starts_with("argo-operation:") {
                let state = if step["enabled"].as_bool() == Some(false) {
                    "disabled"
                } else {
                    "enabled"
                };
                assert_eq!(found.description(), Some(state), "{id}");
            }
        }
        "expectArgoRevisionOverride" => {
            click(window, cx, "argo-sync-options");
            window.render_frame(cx);
            reveal(window, "detail-body", "argo-sync-revision", cx);
            // The input does not report that it is disabled, so typing in it shows that.
            let value = |window: &gpui_kit::Window| {
                window
                    .find("argo-sync-revision")
                    .value()
                    .unwrap_or_default()
                    .to_owned()
            };
            let before = value(window);
            window.click("argo-sync-revision", cx);
            window.input("x", cx);
            window.render_frame(cx);
            assert_eq!(Some(value(window) != before), step["enabled"].as_bool());
            assert_eq!(
                label(window, "argo-sync-revision-reason"),
                string(step, "note")
            );
            window.press("escape", cx);
            window.render_frame(cx);
        }
        "expectArgoReviewFacts" => {
            reveal(window, "detail-body", "argo-review-facts", cx);
            assert_eq!(label(window, "argo-review-facts"), string(step, "section"));
            let facts: Vec<String> = (0..)
                .map_while(|index| shown(window, &format!("argo-review-fact:{index}")))
                .map(|fact| fact.label().unwrap_or_default().to_owned())
                .collect();
            assert_eq!(facts, strings(step, "facts"));
            assert_eq!(label(window, "argo-review-note"), string(step, "note"));
        }
        "expectArgoResourceAction" => {
            let id = format!("argo-resource-action:{}", string(step, "name"));
            reveal(window, "detail-body", &id, cx);
            let state = if step["enabled"].as_bool() == Some(true) {
                "enabled"
            } else {
                "disabled"
            };
            assert_eq!(window.find(id.clone()).description(), Some(state), "{id}");
        }
        "reviewArgoResourceAction" => {
            let name = string(step, "name");
            let parameter = string(step, "parameter");
            click(
                window,
                cx,
                &format!("argo-resource-parameter:{name}:{parameter}"),
            );
            window.press("secondary-a", cx);
            window.input(string(step, "value"), cx);
            window.render_frame(cx);
            click(window, cx, &format!("argo-resource-action:{name}"));
        }
        "expectArgoResourceActionsText" => {
            window.render_frame(cx);
            let expected = string(step, "text");
            let texts: Vec<String> = window
                .elements()
                .iter()
                .filter(|element| {
                    element.path().last().is_some_and(|id| {
                        let id = id.to_string();
                        id == "argo-resource-actions-text"
                            || id.starts_with("argo-resource-action-reason:")
                    })
                })
                .filter_map(|element| element.label().map(str::to_owned))
                .collect();
            assert!(
                texts.iter().any(|text| text == expected),
                "missing {expected:?} in {texts:?}"
            );
        }
        "expectRecovery" => {
            reveal(window, "detail-body", "recovery-panel", cx);
            assert_eq!(label(window, "recovery-panel"), string(step, "verdict"));
            assert_eq!(label(window, "recovery-summary"), string(step, "summary"));
            let mut stages: Vec<_> = window
                .elements()
                .iter()
                .filter(|element| {
                    element
                        .path()
                        .last()
                        .is_some_and(|id| id.to_string().starts_with("recovery-stage:"))
                })
                .map(|element| {
                    (
                        element.bounds().top(),
                        element.label().unwrap_or_default().to_owned(),
                    )
                })
                .collect();
            stages.sort_by_key(|(top, _)| *top);
            let stages: Vec<String> = stages.into_iter().map(|(_, label)| label).collect();
            assert_eq!(stages, strings(step, "stages"));
            if let Some(note) = step["note"].as_str() {
                assert_eq!(label(window, "recovery-checking"), note);
            }
        }
        "expectRecoveryOperation" => {
            window.render_frame(cx);
            let shown = label(window, "recovery-operation");
            let time = shown
                .strip_prefix(&format!("After {}, ", string(step, "operation")))
                .unwrap_or_else(|| panic!("the result is of {shown:?}"));
            let time = time.strip_suffix(" UTC").unwrap_or(time);
            chrono::NaiveDateTime::parse_from_str(time, "%Y-%m-%d %H:%M:%S")
                .unwrap_or_else(|error| panic!("{shown:?} has no time: {error}"));
        }
        // After a lost answer the same button also reads the Application, and says so.
        "checkRecoveryAgain" => click(window, cx, "recovery-refresh"),
        _ => return false,
    }
    true
}
