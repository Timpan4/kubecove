//! Reviewed container file transfer (ADR 0049), in the Container files section of the Details tab.
use super::*;

fn label(window: &gpui_kit::Window, id: &str) -> String {
    window
        .try_find(id.to_owned())
        .unwrap_or_else(|| panic!("{id} does not show"))
        .label()
        .unwrap_or_default()
        .to_owned()
}

/// The labels of the elements whose ID starts with `prefix`, from top to bottom.
fn labels(window: &gpui_kit::Window, prefix: &str) -> Vec<String> {
    rows(window, prefix, |element| {
        element.label().unwrap_or_default().to_owned()
    })
}

fn rows(
    window: &gpui_kit::Window,
    prefix: &str,
    text: impl Fn(&gpui_kit::test::ElementSnapshot) -> String,
) -> Vec<String> {
    // `elements` lists them by position.
    window
        .elements()
        .iter()
        .filter(|element| {
            let id = element.path().last();
            id.is_some_and(|id| id.to_string().starts_with(prefix))
        })
        .map(text)
        .collect()
}

fn in_view(window: &gpui_kit::Window, id: &str) {
    let bounds = window.find(id.to_owned()).bounds();
    let viewport = window.viewport_size();
    assert!(
        bounds.size.width > gpui_kit::px(0.)
            && bounds.size.height > gpui_kit::px(0.)
            && bounds.left() >= gpui_kit::px(0.)
            && bounds.top() >= gpui_kit::px(0.)
            && bounds.right() <= viewport.width
            && bounds.bottom() <= viewport.height,
        "{id} at {bounds:?} outside {viewport:?}"
    );
}

fn click(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, id: &str) {
    reveal(window, "detail-body", id, cx);
    window.click(id.to_owned(), cx);
}

/// Applies a step that changes or counts what the fixture saw, before the window acts.
pub(super) fn prepare(backend: &Fixture, step: &Value) {
    let fixture = &backend.areas.container_files;
    match string(step, "action") {
        "configureContainerFiles" => fixture.configure(string(step, "state")),
        "expectContainerWrites" => assert_eq!(fixture.writes(), number(step, "count")),
        "reviewContainerUpload" => {
            fixture.pick(string(step, "fileName"), string(step, "content"));
        }
        _ => {}
    }
}

pub(super) fn act(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) -> bool {
    let action = string(step, "action");
    if !action.contains("Container") {
        return false;
    }
    window.render_frame(cx);
    match action {
        // `prepare` handles these.
        "configureContainerFiles" | "expectContainerWrites" => {}
        "openContainerFiles" => {
            assert!(
                window.try_find("container-files-list").is_none()
                    && window.try_find("container-files-error").is_none(),
                "the container was read before the user asked for its files"
            );
            click(window, cx, "container-files-open");
        }
        "openContainerPath" => {
            reveal(window, "detail-body", "container-files-path", cx);
            replace_text(window, cx, "container-files-path", string(step, "path"));
            window.render_frame(cx);
            assert_eq!(
                window.find("container-files-path").value(),
                Some(string(step, "path"))
            );
            window.press("enter", cx);
        }
        "openContainerDirectory" => {
            let id = format!("container-file-open:{}", string(step, "name"));
            click(window, cx, &id);
        }
        "expectContainerFiles" => {
            let container = window.find("container-files-container");
            assert_eq!(container.description(), Some(string(step, "container")));
            let title = format!("Files in {}", string(step, "path"));
            assert_eq!(label(window, "container-files-list"), title);
            // The field shows the path that was read, in its normalized form.
            let field = window.find("container-files-path");
            assert_eq!(field.value(), Some(string(step, "path")));
            let shown = rows(window, "container-file:", |row| {
                let kind = row.description().unwrap_or_default();
                format!("{}: {kind}", row.label().unwrap_or_default())
            });
            let expected = strings(step, "entries");
            assert_eq!(shown, expected);
            let empty = window.try_find("container-files-empty").is_some();
            assert_eq!(empty, expected.is_empty());
        }
        "expectContainerFilesError" => {
            let error = window.find("container-files-error");
            assert_eq!(error.label(), Some(string(step, "title")));
            assert_eq!(error.description(), Some(string(step, "text")));
            assert!(window.try_find("container-files-list").is_none());
            // Without tools, the next step is a debug container.
            let link = window.try_find("container-files-debug").is_some();
            assert_eq!(link, string(step, "title").starts_with("No file tools"));
        }
        "expectContainerFileDownload" => {
            let name = string(step, "name");
            assert_eq!(label(window, &format!("container-file:{name}")), name);
            let id = format!("container-file-download:{name}");
            let shown = step["shown"].as_bool().expect("shown");
            assert_eq!(window.try_find(id).is_some(), shown, "Download {name}");
        }
        "reviewContainerDownload" => {
            let id = format!("container-file-download:{}", string(step, "name"));
            click(window, cx, &id);
        }
        "reviewContainerUpload" => click(window, cx, "container-files-upload"),
        "expectContainerTransferReview" => {
            assert_eq!(
                label(window, "container-review-title"),
                string(step, "title")
            );
            assert_eq!(
                label(window, "container-review-effect"),
                string(step, "effect")
            );
            assert_eq!(
                label(window, "container-review-context"),
                format!("Context: {}", string(step, "context"))
            );
            assert_eq!(
                labels(window, "container-review-warning:"),
                strings(step, "warnings")
            );
            in_view(window, "container-review-title");
            in_view(window, "container-review-confirm");
            let enabled = step["enabled"].as_bool().expect("enabled");
            // AccessKit sets the disabled flag only on disabled controls.
            assert_eq!(
                window.find("container-review-confirm").disabled(),
                (!enabled).then_some(true)
            );
        }
        "expectContainerTransferFact" => {
            let fact = string(step, "fact");
            let shown = labels(window, "container-review-fact:");
            assert!(shown.iter().any(|item| item == fact), "{fact}: {shown:?}");
        }
        "allowContainerOverwrite" => {
            in_view(window, "container-review-overwrite");
            window.click("container-review-overwrite", cx);
        }
        "confirmContainerTransfer" => {
            assert_eq!(
                label(window, "container-review-confirm"),
                string(step, "label")
            );
            window.click("container-review-confirm", cx);
        }
        "closeContainerTransferReview" => {
            in_view(window, "container-review-cancel");
            window.click("container-review-cancel", cx);
            window.render_frame(cx);
            assert!(window.try_find("container-review-title").is_none());
        }
        "expectContainerTransferReviewError" => {
            in_view(window, "container-review-error");
            let error = window.find("container-review-error");
            assert_eq!(error.description(), Some(string(step, "text")));
            assert!(window.try_find("container-review-confirm").is_none());
        }
        "expectContainerTransfer" => {
            assert!(window.try_find("container-review-title").is_none());
            assert_eq!(
                label(window, "container-transfer-title"),
                string(step, "title")
            );
            assert_eq!(
                label(window, "container-transfer-status"),
                string(step, "status")
            );
            // Returning from another tab resets the Details scroll position.
            reveal(window, "detail-body", "container-transfer-status", cx);
            in_view(window, "container-transfer-status");
            if let Some(detail) = step["detail"].as_str() {
                in_view(window, "container-transfer-detail");
                assert_eq!(label(window, "container-transfer-detail"), detail);
            }
        }
        "cancelContainerTransfer" => click(window, cx, "container-transfer-cancel"),
        _ => return false,
    }
    true
}
