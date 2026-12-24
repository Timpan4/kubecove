//! The "Flux operations" section on the Actions tab of a Flux object. The recovery panel's steps
//! are in the Argo recovery driver, which both providers share.
use super::*;

/// The IDs of the elements that start with `prefix`, in the order they render.
fn ids(window: &gpui_kit::Window, prefix: &str) -> Vec<String> {
    let mut found: Vec<(gpui_kit::Pixels, String)> = window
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

fn label(window: &gpui_kit::Window, id: &str) -> String {
    window
        .try_find(id.to_owned())
        .unwrap_or_else(|| panic!("{id} does not show"))
        .label()
        .unwrap_or_default()
        .to_owned()
}

/// The ID of the one element with this prefix and label.
fn labeled(window: &gpui_kit::Window, prefix: &str, expected: &str) -> String {
    let all = ids(window, prefix);
    let labels: Vec<_> = all.iter().map(|id| label(window, id)).collect();
    let position = labels
        .iter()
        .position(|label| label == expected)
        .unwrap_or_else(|| panic!("no {prefix} {expected:?} among {labels:?}"));
    all[position].clone()
}

/// The message shows without scrolling, because nothing else says how the submit ended.
fn assert_in_view(window: &gpui_kit::Window, id: &'static str) {
    let area = window.find("detail-body").bounds();
    let message = window.find(id).bounds();
    assert!(
        message.top() >= area.top() && message.bottom() <= area.bottom(),
        "{id}: {message:?} is not in {area:?}"
    );
}

fn click(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, id: &str) {
    reveal(window, "detail-body", id, cx);
    window.click(id.to_owned(), cx);
}

/// Applies a step that changes or counts what the fixture saw, before the window acts.
pub(super) fn prepare(backend: &Fixture, step: &Value) {
    match string(step, "action") {
        "configureFluxOperations" => backend.flux_operations.configure(string(step, "state")),
        "expectFluxSubmissions" => {
            assert_eq!(backend.flux_operations.submissions(), number(step, "count"));
        }
        _ => {}
    }
}

pub(super) fn act(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) -> bool {
    let action = string(step, "action");
    if !action.contains("Flux") {
        return false;
    }
    window.render_frame(cx);
    match action {
        // `prepare` handles these.
        "configureFluxOperations" | "expectFluxSubmissions" => {}
        "expectFluxOperations" => {
            assert_eq!(label(window, "flux-status"), string(step, "status"));
            let shown: Vec<_> = ids(window, "flux-operation:")
                .iter()
                .map(|id| label(window, id))
                .collect();
            assert_eq!(shown, strings(step, "labels"));
        }
        "expectFluxOperation" => {
            let expected = string(step, "label");
            let row = labeled(window, "flux-operation:", expected);
            let button = labeled(window, "flux-review:", &format!("Review {expected}"));
            let enabled = step["enabled"].as_bool().expect("enabled");
            // AccessKit sets the disabled flag only on disabled controls.
            assert_eq!(window.find(button).disabled(), (!enabled).then_some(true));
            if let Some(reason) = step["reason"].as_str() {
                assert_eq!(window.find(row).description(), Some(reason));
            }
        }
        "expectFluxUnsupported" => {
            assert_eq!(label(window, "flux-unsupported"), string(step, "text"));
            assert!(ids(window, "flux-operation:").is_empty());
        }
        "reviewFluxOperation" => {
            let name = format!("Review {}", string(step, "label"));
            let id = labeled(window, "flux-review:", &name);
            click(window, cx, &id);
        }
        "expectFluxReview" => {
            assert_eq!(label(window, "flux-review"), string(step, "title"));
            assert_eq!(label(window, "flux-review-effect"), string(step, "effect"));
            assert_eq!(
                label(window, "flux-review-context"),
                format!("Context: {}", string(step, "context"))
            );
        }
        "expectFluxReviewSection" => {
            let id = labeled(window, "flux-review-section:", string(step, "section"));
            let section = window.find(id);
            let lines: Vec<_> = section.description().unwrap_or_default().lines().collect();
            assert_eq!(lines, strings(step, "lines"));
        }
        "expectFluxReviewError" => {
            assert_eq!(label(window, "flux-review-error"), string(step, "text"));
            assert!(window.try_find("flux-review-submit").is_none());
            assert_in_view(window, "flux-review-error");
        }
        "expectFluxReviewUnobserved" => {
            assert_eq!(
                label(window, "flux-review-unobserved"),
                string(step, "text")
            );
            assert_in_view(window, "flux-review-unobserved");
        }
        "submitFluxReview" => {
            assert_eq!(label(window, "flux-review-submit"), string(step, "label"));
            click(window, cx, "flux-review-submit");
        }
        "cancelFluxReview" => {
            click(window, cx, "flux-review-cancel");
            window.render_frame(cx);
            assert!(window.try_find("flux-review").is_none());
        }
        "reviewFluxAgain" => click(window, cx, "flux-review-again"),
        "openFluxReviewSource" => {
            let name = format!("Open {}", string(step, "object"));
            let id = labeled(window, "flux-review-open:", &name);
            click(window, cx, &id);
        }
        "expectFluxSubmission" => {
            assert!(window.try_find("flux-review").is_none());
            assert_eq!(label(window, "flux-submission"), string(step, "title"));
            assert_eq!(
                window.find("flux-submission").description(),
                Some(string(step, "message"))
            );
            if let Some(waiting) = step["waiting"].as_bool() {
                let shown = window.try_find("recovery-waiting").is_some();
                assert_eq!(shown, waiting, "waiting for the lost request");
            }
            if let Some(unobserved) = step["unobserved"].as_str() {
                assert_eq!(label(window, "flux-submission-unobserved"), unobserved);
            }
        }
        _ => return false,
    }
    true
}
