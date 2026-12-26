//! Reviewed ephemeral debug containers (ADR 0048), in the Exec tab of a Pod.
use super::*;

/// The IDs of the elements that start with `prefix`, in the order they render.
fn ids(window: &gpui_kit::Window, prefix: &str) -> Vec<String> {
    let mut found: Vec<(gpui_kit::Pixels, gpui_kit::Pixels, String)> = window
        .elements()
        .iter()
        .filter_map(|element| {
            let id = element.path().last()?.to_string();
            let origin = element.bounds().origin;
            id.starts_with(prefix).then_some((origin.y, origin.x, id))
        })
        .collect();
    found.sort_by(|a, b| {
        (a.0, a.1)
            .partial_cmp(&(b.0, b.1))
            .expect("finite element positions")
    });
    found.into_iter().map(|(_, _, id)| id).collect()
}

fn label(window: &gpui_kit::Window, id: &str) -> String {
    window
        .try_find(id.to_owned())
        .unwrap_or_else(|| panic!("{id} does not show"))
        .label()
        .unwrap_or_default()
        .to_owned()
}

fn labels(window: &gpui_kit::Window, prefix: &str) -> Vec<String> {
    ids(window, prefix)
        .iter()
        .map(|id| label(window, id))
        .collect()
}

/// The label of the one chosen option.
fn chosen(window: &gpui_kit::Window, prefix: &str) -> String {
    let chosen: Vec<_> = ids(window, prefix)
        .into_iter()
        .filter(|id| window.find(id.clone()).selected() == Some(true))
        .collect();
    assert_eq!(chosen.len(), 1, "chosen {prefix} options: {chosen:?}");
    label(window, &chosen[0])
}

fn click(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, id: &str) {
    reveal(window, "detail-body", id, cx);
    window.click(id.to_owned(), cx);
    window.render_frame(cx);
}

/// Picks the option with this label.
fn choose(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, prefix: &str, expected: &str) {
    let options = ids(window, prefix);
    let id = options
        .iter()
        .find(|id| label(window, id) == expected)
        .unwrap_or_else(|| panic!("no {prefix} {expected:?} among {options:?}"));
    click(window, cx, id);
}

/// AccessKit sets the disabled flag only on disabled controls.
fn enabled(window: &gpui_kit::Window, id: &str) -> bool {
    window.find(id.to_owned()).disabled() != Some(true)
}

/// Applies a step that changes or counts what the fixture saw, before the window acts.
pub(super) fn prepare(backend: &Fixture, step: &Value) {
    let debug = &backend.areas.debug_containers;
    match string(step, "action") {
        "configureDebugContainers" => debug.configure(string(step, "state")),
        "expectDebugSubmissions" => assert_eq!(debug.submissions(), number(step, "count")),
        "expectDebugReads" => assert_eq!(debug.reads(), number(step, "count")),
        _ => {}
    }
}

pub(super) fn act(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) -> bool {
    let action = string(step, "action");
    if !action.contains("Debug") {
        return false;
    }
    window.render_frame(cx);
    match action {
        // `prepare` handles these.
        "configureDebugContainers" | "expectDebugSubmissions" | "expectDebugReads" => {}
        "openDebugContainer" => click(window, cx, "debug-open"),
        "expectDebugSetup" => expect_setup(window, step),
        "setDebugOptions" => set_options(window, cx, step),
        "reviewDebugContainer" => click(window, cx, "debug-review-start"),
        "expectDebugReview" => {
            assert_eq!(label(window, "debug-review"), string(step, "title"));
            assert_eq!(
                label(window, "debug-review-context"),
                format!("Context: {}", string(step, "context"))
            );
            assert_eq!(label(window, "debug-review-effect"), string(step, "effect"));
            assert_eq!(
                label(window, "debug-review-persistence"),
                string(step, "persistence")
            );
        }
        "expectDebugReviewSection" => {
            let id = format!("debug-review-section:{}", string(step, "section"));
            let section = window
                .try_find(id.clone())
                .unwrap_or_else(|| panic!("{id} does not show"));
            let lines: Vec<_> = section.description().unwrap_or_default().lines().collect();
            assert_eq!(lines, strings(step, "lines"));
        }
        "expectDebugError" => {
            let id = ["debug-refusal", "debug-error"]
                .into_iter()
                .find(|id| window.try_find(*id).is_some())
                .expect("no debug container error shows");
            assert_eq!(label(window, id), string(step, "text"));
            if string(step, "text").contains("The Pod was replaced.") {
                assert!(window.try_find("debug-retry").is_none());
                assert!(window.try_find("debug-review-again").is_none());
            }
            if string(step, "text").contains("Admission refused") {
                assert!(window.try_find("debug-review-again").is_none());
                assert_eq!(
                    label(window, "debug-admission-help"),
                    "Check the admission policy with your cluster administrator before trying again."
                );
            }
            assert!(window.try_find("debug-review-submit").is_none());
        }
        "submitDebugReview" => click(window, cx, "debug-review-submit"),
        "cancelDebugReview" => {
            click(window, cx, "debug-review-cancel");
            assert!(window.try_find("debug-review").is_none());
        }
        "reviewDebugAgain" => click(window, cx, "debug-review-again"),
        "expectDebugSubmission" => {
            assert!(window.try_find("debug-review").is_none());
            assert_eq!(label(window, "debug-submission"), string(step, "title"));
            assert_eq!(
                window.find("debug-submission").description(),
                Some(string(step, "message"))
            );
        }
        "checkDebugContainer" => click(window, cx, "debug-check"),
        "expectDebugContainer" => {
            let name = string(step, "name");
            assert_eq!(label(window, &format!("debug-container:{name}")), name);
            assert_eq!(
                label(window, &format!("debug-status:{name}")),
                string(step, "status")
            );
            assert_eq!(
                Some(enabled(window, &format!("debug-attach:{name}"))),
                step["attach"].as_bool(),
                "whether Attach is enabled"
            );
            if let Some(facts) = step["facts"].as_str() {
                assert_eq!(label(window, &format!("debug-facts:{name}")), facts);
            }
            if string(step, "status") == "ImagePullBackOff" {
                assert_eq!(
                    label(window, "debug-pull-help"),
                    "Check the image name and registry access. To use another image, add a new debug container."
                );
            }
            if let Some(message) = step["message"].as_str() {
                assert_eq!(label(window, &format!("debug-message:{name}")), message);
            }
        }
        "expectDebugContainerMissing" => {
            let row = format!("debug-container:{}", string(step, "name"));
            assert!(window.try_find(row).is_none());
            assert_eq!(label(window, "debug-missing"), string(step, "text"));
        }
        "attachDebugContainer" => {
            let id = format!("debug-attach:{}", string(step, "name"));
            click(window, cx, &id);
        }
        _ => return false,
    }
    true
}

fn expect_setup(window: &gpui_kit::Window, step: &Value) {
    assert_eq!(
        Some(enabled(window, "debug-review-start")),
        step["enabled"].as_bool(),
        "whether Review is enabled"
    );
    if step["images"].is_array() {
        let mut images = labels(window, "debug-image:");
        assert_eq!(images.pop().as_deref(), Some("Other image…"));
        assert_eq!(images, strings(step, "images"));
    }
    for (key, prefix) in [
        ("image", "debug-image:"),
        ("target", "debug-target"),
        ("shell", "debug-shell:"),
        ("profile", "debug-profile:"),
    ] {
        if let Some(expected) = step[key].as_str() {
            assert_eq!(chosen(window, prefix), expected, "chosen {key}");
        }
    }
    if let Some(hint) = step["targetHint"].as_str() {
        assert_eq!(label(window, "debug-processes-hint"), hint);
    }
    if let Some(reason) = step["reason"].as_str() {
        assert_eq!(label(window, "debug-blocked"), reason);
    }
}

fn set_options(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) {
    if let Some(image) = step["image"].as_str() {
        choose(window, cx, "debug-image:", image);
    }
    if let Some(image) = step["customImage"].as_str() {
        click(window, cx, "debug-image:other");
        reveal(window, "detail-body", "debug-image-reference", cx);
        replace_text(window, cx, "debug-image-reference", image);
        window.render_frame(cx);
    }
    // The image comes first, because it decides which shells there are.
    for (key, prefix) in [
        ("target", "debug-target"),
        ("shell", "debug-shell:"),
        ("profile", "debug-profile:"),
    ] {
        if let Some(value) = step[key].as_str() {
            choose(window, cx, prefix, value);
        }
    }
}
