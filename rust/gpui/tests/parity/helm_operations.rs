//! Reviewed Helm release operations and chart sources (ADR 0050).
use super::*;
use gpui_kit::{App, Window};

const LIST: &str = "helm-list";
const SCROLL: &str = "helm-scroll";

fn label(window: &Window, id: &str) -> String {
    window
        .try_find(id.to_owned())
        .unwrap_or_else(|| panic!("{id} does not show"))
        .label()
        .unwrap_or_default()
        .to_owned()
}

/// The lines of a section, a status or an owner. Its label is what it is called.
fn lines(window: &Window, id: &str) -> Vec<String> {
    window
        .try_find(id.to_owned())
        .unwrap_or_else(|| panic!("{id} does not show"))
        .description()
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

/// The IDs of the elements that start with `prefix`, from top to bottom.
fn ids(window: &Window, prefix: &str) -> Vec<String> {
    let mut found: Vec<_> = window
        .elements()
        .iter()
        .filter_map(|element| {
            let id = element.path().last()?.to_string();
            id.starts_with(prefix).then(|| (element.bounds().top(), id))
        })
        .collect();
    found.sort_by(|(a, _), (b, _)| a.partial_cmp(b).expect("finite bounds"));
    found.into_iter().map(|(_, id)| id).collect()
}

/// The ID of the one element with this prefix and label.
fn labeled(window: &Window, prefix: &str, expected: &str) -> String {
    let all = ids(window, prefix);
    let labels: Vec<_> = all.iter().map(|id| label(window, id)).collect();
    let position = labels
        .iter()
        .position(|label| label == expected)
        .unwrap_or_else(|| panic!("no {prefix} {expected:?} among {labels:?}"));
    all[position].clone()
}

/// Brings a control of the form, review or run into view. The page scrolls an install. In the
/// dialog the title and the buttons stay in view, and the part between them scrolls.
fn show(window: &mut Window, cx: &mut App, id: &str) {
    window.render_frame(cx);
    if window.try_find("helm-dialog").is_none() {
        reveal(window, "page", id, cx);
        return;
    }
    let scroll = gpui_kit::ElementId::Name(SCROLL.into());
    if window.find(id.to_owned()).path().contains(&scroll) {
        reveal(window, SCROLL, id, cx);
    }
    assert!(window.find(id.to_owned()).visible(), "{id} is not visible");
}

fn click(window: &mut Window, cx: &mut App, id: &str) {
    show(window, cx, id);
    window.click(id.to_owned(), cx);
    window.render_frame(cx);
}

/// Clicks a button of the footer, whose label names what happens.
fn press(window: &mut Window, cx: &mut App, id: &str, expected: &str) {
    assert_eq!(label(window, id), expected);
    assert_ne!(
        window.find(id.to_owned()).disabled(),
        Some(true),
        "{expected}"
    );
    click(window, cx, id);
}

fn fill(window: &mut Window, cx: &mut App, id: &'static str, text: &str) {
    show(window, cx, id);
    replace_text(window, cx, id, text);
    window.render_frame(cx);
}

fn fill_values(window: &mut Window, cx: &mut App, text: &str) {
    show(window, cx, "helm-values");
    window.click("helm-values", cx);
    window.press("secondary-a", cx);
    window.input(text, cx);
    window.render_frame(cx);
    let editor = window.within("helm-values").find_by_label("Values");
    assert_eq!(editor.value(), Some(text), "the values did not arrive");
}

/// A release's section is a list item, which renders only near the viewport.
fn release_part(window: &mut Window, cx: &mut App, id: &str) {
    assert!(seek(window, cx, LIST, id), "{id} does not show");
}

/// Applies a step that changes or counts what the fixture saw, before the window acts.
pub(super) fn prepare(backend: &Fixture, step: &Value) {
    let operations = &backend.areas.helm_operations;
    match string(step, "action") {
        "configureHelmOperations" => operations.configure(string(step, "state")),
        "expectHelmSubmissions" => assert_eq!(operations.submissions(), number(step, "count")),
        _ => {}
    }
}

pub(super) fn act(window: &mut Window, cx: &mut App, step: &Value) -> bool {
    match string(step, "action") {
        // `prepare` handles these.
        "configureHelmOperations" | "expectHelmSubmissions" => {}
        "expectHelmOperations" => {
            release_part(window, cx, "helm-operations-status");
            let status = format!(
                "{}, revision {}",
                string(step, "status"),
                number(step, "revision")
            );
            assert_eq!(label(window, "helm-operations-status"), status);
            let shown: Vec<_> = ids(window, "helm-operation:")
                .iter()
                .map(|id| label(window, id))
                .collect();
            assert_eq!(shown, strings(step, "labels"));
        }
        "expectHelmOperation" => {
            let operation = string(step, "label");
            let button = format!("helm-operation-open:{operation}");
            release_part(window, cx, &button);
            let enabled = step["enabled"].as_bool().expect("missing enabled");
            assert_eq!(label(window, &button), operation);
            assert_eq!(
                window.find(button).disabled() != Some(true),
                enabled,
                "{operation}"
            );
            if let Some(reason) = step["reason"].as_str() {
                assert_eq!(
                    lines(window, &format!("helm-operation:{operation}")),
                    [reason]
                );
            }
        }
        "expectHelmOwner" => {
            release_part(window, cx, "helm-operations-status");
            let title = format!("Managed by {}", string(step, "object"));
            let owner = labeled(window, "helm-operations-owner:", &title);
            assert_eq!(
                lines(window, &owner),
                [string(step, "message"), string(step, "source")]
            );
        }
        "openHelmOperation" => match string(step, "label") {
            "Install chart" => {
                reveal(window, "page", "helm-install-chart", cx);
                window.click("helm-install-chart", cx);
            }
            operation => {
                let button = format!("helm-operation-open:{operation}");
                release_part(window, cx, &button);
                window.click(button, cx);
            }
        },
        "approveHelmSource" => {
            click(window, cx, "helm-add-source");
            fill(window, cx, "helm-source-name", string(step, "name"));
            fill(window, cx, "helm-source-url", string(step, "url"));
            for (key, id) in [
                ("username", "helm-source-username"),
                ("password", "helm-source-password"),
            ] {
                if let Some(text) = step[key].as_str() {
                    fill(window, cx, id, text);
                }
            }
            press(window, cx, "helm-source-approve", "Approve source");
        }
        "expectHelmSource" => {
            let source = labeled(window, "helm-source:", string(step, "name"));
            assert_eq!(window.find(source.clone()).checked(), Some(true));
            assert_eq!(lines(window, &source), [string(step, "detail")]);
            click(window, cx, "helm-add-source");
            // A masked field exposes no text. The native test shows that the password is gone.
            for id in [
                "helm-source-name",
                "helm-source-url",
                "helm-source-username",
            ] {
                let left = window.find(id).value().unwrap_or_default().to_owned();
                assert!(left.is_empty(), "{id} kept its text after the approval");
            }
            click(window, cx, "helm-source-cancel");
            assert!(window.try_find("helm-source-form").is_none());
        }
        // `finish` picks the version once the list is there.
        "chooseHelmChart" => {
            let source = labeled(window, "helm-source:", string(step, "source"));
            click(window, cx, &source);
            fill(window, cx, "helm-chart-name", string(step, "chart"));
            press(window, cx, "helm-load-versions", "Load versions");
        }
        "expectHelmChart" => {
            assert_eq!(label(window, "helm-chart-title"), string(step, "chart"));
            assert_eq!(label(window, "helm-chart-digest"), string(step, "digest"));
        }
        "fillHelmOperation" => {
            if let Some(release) = step["release"].as_str() {
                fill(window, cx, "helm-release-name", release);
            }
            if let Some(namespace) = step["namespace"].as_str() {
                fill(window, cx, "helm-namespace", namespace);
            }
            if let Some(values) = step["values"].as_str() {
                fill_values(window, cx, values);
            }
            if let Some(revision) = step["revision"].as_i64() {
                let id = format!("helm-revision:{revision}");
                click(window, cx, &id);
                assert_eq!(window.find(id).checked(), Some(true));
            }
        }
        "expectHelmValuesProblem" => {
            let problems = label(window, "helm-values-error");
            let expected = string(step, "text");
            assert!(
                problems.lines().any(|line| line == expected),
                "{expected:?} is not in {problems:?}"
            );
        }
        "reviewHelmOperation" => press(window, cx, "helm-review-button", string(step, "label")),
        "expectHelmReview" => {
            assert_eq!(label(window, "helm-title"), string(step, "title"));
            assert_eq!(label(window, "helm-review-effect"), string(step, "effect"));
            assert_eq!(
                label(window, "helm-review-context"),
                format!("Context: {}", string(step, "context"))
            );
        }
        "expectHelmReviewSection" | "expectHelmRunSection" => {
            let section = string(step, "section");
            let id = format!("helm-section:{section}");
            assert_eq!(label(window, &id), section);
            let expected = strings(step, "lines");
            assert_eq!(lines(window, &id), expected, "{section}");
            if section == "Objects" && string(step, "action") == "expectHelmReviewSection" {
                for effect in ids(window, "helm-item-effect:") {
                    let text = label(window, &effect);
                    for line in &expected {
                        if let Some((target, "Kept" | "No change")) = line.rsplit_once(": ") {
                            assert_ne!(text, format!("Delete {target}."));
                            assert_ne!(text, format!("Update {target}."));
                        }
                    }
                }
            }
        }
        "expectHelmNotice" => {
            labeled(window, "helm-notice:", string(step, "text"));
        }
        // The line also says when the hook runs.
        "expectHelmHookEffect" => {
            let expected = string(step, "text");
            let shown: Vec<_> = ids(window, "helm-hook-effect:")
                .iter()
                .map(|id| label(window, id))
                .collect();
            assert!(
                shown.iter().any(|text| text.ends_with(expected)),
                "{expected:?} is not in {shown:?}"
            );
        }
        "showHelmUnchanged" => press(window, cx, "helm-unchanged", string(step, "label")),
        "expectHelmReviewBlocked" => {
            assert_eq!(label(window, "helm-review-blocked"), string(step, "text"));
            assert!(
                window.try_find("helm-confirm").is_none(),
                "a blocked review offers a confirmation"
            );
        }
        "expectHelmReviewError" => {
            assert_eq!(label(window, "helm-review-error"), string(step, "text"));
            assert!(
                window.try_find("helm-confirm").is_none(),
                "a used review offers a confirmation"
            );
        }
        "changeHelmOperation" => press(window, cx, "helm-change", "Change"),
        "confirmHelmOperation" => press(window, cx, "helm-confirm", string(step, "label")),
        "expectHelmRun" => {
            assert_eq!(label(window, "helm-run-status"), string(step, "status"));
            assert_eq!(lines(window, "helm-run-status"), [string(step, "message")]);
            let timing = label(window, "helm-run-timing");
            assert!(timing.starts_with("Started "));
            assert_eq!(
                timing.contains(", ended "),
                string(step, "status") != "Running"
            );
        }
        "stopHelmRun" => press(window, cx, "helm-stop", "Stop"),
        _ => return false,
    }
    true
}

pub(super) fn finish(window: &mut Window, cx: &mut App, step: &Value) {
    match string(step, "action") {
        "openHelmOperation" => assert!(window.try_find("helm-view").is_some()),
        "approveHelmSource" => assert!(
            window.try_find("helm-source-form").is_none(),
            "the source form stays open"
        ),
        "chooseHelmChart" => {
            let version = labeled(window, "helm-version:", string(step, "version"));
            click(window, cx, &version);
            press(window, cx, "helm-fetch-chart", "Fetch chart");
        }
        _ => {}
    }
}
