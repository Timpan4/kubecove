use super::{locate, number, replace_text, reveal, runner::check_in_window, string};
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{AnyWindowHandle, App, ElementId, TestAppContext, Window, point};
use serde_json::Value;

const PRESET_FIELDS: [(&str, &str); 6] = [
    ("preset-label", "label"),
    ("preset-context", "context"),
    ("preset-namespace", "namespace"),
    ("preset-service", "service"),
    ("preset-remote", "remote"),
    ("preset-local", "local"),
];

pub(super) fn fill_preset(cx: &mut TestAppContext, handle: AnyWindowHandle, step: &Value) {
    // GPUI dispatches Change at the end of the window update. Let each parent
    // clear its dependent fields before typing into them, as separate edits do.
    for (id, key) in PRESET_FIELDS {
        check_in_window(cx, handle, |window, cx| {
            reveal(window, "page", id, cx);
            replace_text(window, cx, id, string(step, key));
        });
    }
}

fn forward_port_and_status(description: &str) -> Option<(&str, &str)> {
    let mut parts = description.split_whitespace();
    let address = parts.next()?;
    let port = address.rsplit_once(':').map_or(address, |(_, port)| port);
    Some((port, parts.next()?))
}

fn click_forward_control(window: &mut Window, cx: &mut App, step: &Value, op: &str) {
    let target = string(step, "target");
    let local = step["local"].as_str();
    let rows = window.find_all_by_label(target);
    let mut sessions = rows.iter().filter_map(|row| {
        let ElementId::Name(id) = row.path().last()? else {
            return None;
        };
        if let Some(local) = local {
            let (port, _) = forward_port_and_status(row.description()?)?;
            if port != local {
                return None;
            }
        }
        if let Some(session) = id.strip_prefix("forward-card:") {
            return Some((session, "detail-body"));
        }
        id.strip_prefix("forward:").map(|session| (session, "page"))
    });
    let (session, area) = sessions
        .next()
        .unwrap_or_else(|| panic!("no forward matches {target} with local port {local:?}"));
    assert!(
        sessions.next().is_none(),
        "multiple forwards match {target} with local port {local:?}"
    );
    let control = format!("{op}-forward:{session}");
    reveal(window, area, &control, cx);
    let target = window.find(control.clone()).bounds();
    let body = window.find(area).bounds();
    let top = target.top().max(body.top());
    let bottom = target.bottom().min(body.bottom());
    assert!(top < bottom, "{control} is outside {area}");
    window.click_at(
        control,
        point(target.size.width / 2., (top + bottom) / 2. - target.top()),
        cx,
    );
}

pub fn apply(window: &mut Window, cx: &mut App, step: &Value) -> bool {
    match string(step, "action") {
        "pickFormOption" => {
            let label = format!("Choose {}", string(step, "label"));
            locate::click_label(window, "page", &label, cx);
            window.render_frame(cx);
            let mut menu = window.within("popup-menu");
            let item = locate::id(&menu.find_by_label(string(step, "option")));
            menu.click(item, cx);
        }
        "expectFormValue" => assert_eq!(
            window.find_by_label(string(step, "label")).value(),
            Some(string(step, "value"))
        ),
        "expectSavedStart" => {
            let enabled = step["enabled"].as_bool().unwrap();
            let button = window.find("restore-forwards");
            // AccessKit sets the disabled flag only on disabled controls.
            assert_eq!(button.disabled(), (!enabled).then_some(true));
            assert_eq!(button.description(), step["hint"].as_str());
            assert_eq!(
                window
                    .try_find("saved-start-hint")
                    .and_then(|hint| hint.label().map(str::to_owned)),
                step["hint"].as_str().map(str::to_owned)
            );
        }
        "configurePreset" => {
            for (id, key) in PRESET_FIELDS {
                assert_eq!(window.find(id).value(), Some(string(step, key)), "{id}");
            }
        }
        "presetControl" => match string(step, "operation") {
            "add" => window.click("save-forward", cx),
            "save" => {
                reveal(window, "page", "preset-save", cx);
                window.click("preset-save", cx);
            }
            "absent" => assert!(window.find_all_by_label(string(step, "label")).is_empty()),
            operation => {
                assert_eq!(window.find("preset:0").label(), Some(string(step, "label")));
                let prefix = match operation {
                    "edit" => "edit",
                    "start" => "start",
                    "remove" => "remove",
                    _ => panic!("unknown preset operation"),
                };
                window.click(format!("{prefix}-preset:0"), cx);
            }
        },
        "replaySessions" => {}
        "requestLauncher" => window.click("header-workspaces", cx),
        "confirmSessionLeave" => {
            assert_eq!(
                window.find("exec-leave-dialog").label(),
                Some(string(step, "title"))
            );
            window.click(
                if string(step, "choice") == "stay" {
                    "exec-leave-cancel"
                } else {
                    "exec-leave-confirm"
                },
                cx,
            );
        }
        "confirmExecLeave" => window.click(
            if string(step, "choice") == "stay" {
                "exec-leave-cancel"
            } else {
                "exec-leave-confirm"
            },
            cx,
        ),
        "pickPodPort" => {
            let elements = window.elements();
            let options: Vec<_> = elements
                .iter()
                .filter(|node| matches!(node.path().last(), Some(ElementId::Name(id)) if id.starts_with("forward-pod-port:")))
                .map(|node| node.label().unwrap())
                .collect();
            assert_eq!(step["options"], serde_json::json!(options));
            super::locate::click_label(window, "detail-body", string(step, "label"), cx);
            window.render_frame(cx);
            for (index, label) in options.iter().enumerate() {
                let choice = window.find(format!("forward-pod-port:{index}"));
                assert_eq!(choice.selected(), Some(*label == string(step, "label")));
            }
            replace_text(window, cx, "forward-local", string(step, "local"));
        }
        "expectForwardError" => {
            assert_eq!(
                window.find("forward-error").label(),
                Some(string(step, "message"))
            );
        }
        "expectForwardBrowser" => {
            let url = step["url"].as_str().unwrap();
            let buttons = window.find_all_by_label("Open in Browser");
            if url.is_empty() {
                assert!(buttons.is_empty());
            } else {
                assert_eq!(buttons.len(), 1);
                assert_eq!(buttons[0].description(), Some(url));
            }
        }
        "configureForward" => {
            replace_text(window, cx, "forward-local", string(step, "local"));
            if window.try_find("forward-service-port").is_some() {
                window.within("forward-service-port").click("input", cx);
                window.input(string(step, "remote"), cx);
                window.press("enter", cx);
            } else {
                replace_text(window, cx, "forward-remote", string(step, "remote"));
            }
        }
        "forwardControl" => {
            let op = string(step, "operation");
            match op {
                "start" => window.click("forward-start", cx),
                "tryStartWhileLoading" => {
                    assert_eq!(window.find("forward-start").description(), Some("disabled"));
                    window.click("forward-start", cx);
                }
                "save" => window.click("forward-save", cx),
                "restore" => window.click("restore-forwards", cx),
                "stop" | "reconnect" => click_forward_control(window, cx, step, op),
                _ => panic!("unknown forward operation"),
            }
        }
        "expectForwardNotice" => {
            assert!(
                window.try_find("forward-error").is_none(),
                "Forward tab shows an error: {:?}",
                window
                    .try_find("forward-error")
                    .and_then(|node| node.label().map(str::to_owned))
            );
            let notice = window.find("forward-notice");
            assert_eq!(notice.label(), Some(string(step, "text")));
            assert_eq!(notice.description(), Some(string(step, "title")));
        }
        "expectForwardState" => {
            let target = string(step, "target");
            let mut matches = window.find_all_by_label(target);
            if matches.is_empty() {
                let suffix = format!("/{target}");
                matches = window
                    .elements()
                    .iter()
                    .filter(|node| node.label().is_some_and(|label| label.ends_with(&suffix)))
                    .cloned()
                    .collect();
            }
            assert_eq!(
                matches.len() as u64,
                number(step, "count"),
                "Session action: {:?}",
                window
                    .try_find("session-action-message")
                    .and_then(|node| node.label().map(str::to_owned))
            );
            if number(step, "count") > 0 {
                let local = string(step, "local");
                let (status, description) = matches
                    .iter()
                    .filter_map(|row| row.description())
                    .find_map(|description| {
                        let (port, status) = forward_port_and_status(description)?;
                        (port == local).then_some((status, description))
                    })
                    .unwrap_or_else(|| panic!("no forward for {target} on local port {local}"));
                assert_eq!(status, string(step, "status"), "{target} on port {local}");
                if let Some(url) = step["url"].as_str() {
                    assert!(description.split_whitespace().any(|part| part == url));
                }
                if let Some(resolved) = step["resolved"].as_str() {
                    assert!(description.contains(resolved));
                }
            }
        }
        "execControl" => match string(step, "operation") {
            "stop" => window.click("exec-stop", cx),
            "custom" => {
                reveal(window, "detail-body", "exec-other", cx);
                window.click("exec-other", cx);
                window.render_frame(cx);
                window.click("exec-custom", cx);
                window.render_frame(cx);
                window.within("exec-custom-container").click("input", cx);
                window.press("down", cx);
                window.press("enter", cx);
                window.render_frame(cx);
            }
            "arguments" => {
                let input = window
                    .find_by_label("Exec arguments")
                    .path()
                    .iter()
                    .find(|id| matches!(id, gpui_kit::ElementId::NamedInteger(_, _)))
                    .unwrap()
                    .clone();
                window.within(input).click("input-state", cx);
                assert_eq!(
                    window.find_by_label("Exec arguments").focused(),
                    Some(true),
                    "{:?}",
                    window.find_by_label("Exec arguments")
                );
                window.input(string(step, "command"), cx);
                assert_eq!(
                    window.find_by_label("Exec arguments").value(),
                    Some(string(step, "command"))
                );
            }
            // Cmd on macOS, Ctrl elsewhere, like the web's `ControlOrMeta+Enter`.
            "shortcut" => {
                window.press("secondary-enter", cx);
                window.render_frame(cx);
            }
            "run" => {
                assert_eq!(
                    window.find("exec-custom-run").label(),
                    Some(
                        format!(
                            "Run {} in {}",
                            string(step, "command"),
                            string(step, "container")
                        )
                        .as_str()
                    )
                );
                window.click("exec-custom-run", cx);
            }
            "start" => {
                let container = string(step, "container");
                reveal(window, "detail-body", "exec-other", cx);
                if container == "app"
                    && string(step, "command") == "/bin/sh"
                    && window.try_find("exec-start").is_some()
                {
                    window.click("exec-start", cx);
                } else {
                    window.click("exec-other", cx);
                    window.render_frame(cx);
                    window.click(
                        format!("exec-open:{container}:{}", string(step, "command")),
                        cx,
                    );
                }
            }
            "select" => window.click(format!("exec-tab:{}", step["tab"].as_u64().unwrap()), cx),
            "input" => {
                window.click("exec-terminal", cx);
                for part in string(step, "data").split_inclusive('\r') {
                    window.input(part.trim_end_matches('\r'), cx);
                    if part.ends_with('\r') {
                        window.press("enter", cx);
                    }
                }
            }
            "close" => window.click(
                format!("exec-close:{}", step["tab"].as_u64().unwrap_or(0)),
                cx,
            ),
            _ => panic!("unknown exec operation"),
        },
        "expectExecState" => {
            if string(step, "status") == "closed" {
                assert!(window.try_find("session-dock").is_none());
            } else {
                let container = string(step, "container");
                // A tab that joined a debug container has no command of its own.
                let command = if container.starts_with("kubecove-debug-") {
                    "debug"
                } else {
                    "sh"
                };
                let suffix = format!(
                    " · {} · {container}, {}",
                    step["command"].as_str().unwrap_or(command),
                    string(step, "status")
                );
                assert!(
                    window
                        .elements()
                        .iter()
                        .any(|node| node.label().is_some_and(|label| label.ends_with(&suffix))),
                    "exec terminal: {:?}",
                    window
                        .try_find("exec-terminal")
                        .and_then(|e| e.label().map(str::to_owned))
                );
                assert!(
                    window
                        .find("exec-terminal")
                        .label()
                        .unwrap()
                        .contains(string(step, "contains"))
                );
                if let Some(absent) = step["absent"].as_str() {
                    assert!(
                        !window
                            .find("exec-terminal")
                            .label()
                            .unwrap()
                            .contains(absent)
                    );
                }
            }
        }
        _ => return false,
    }
    true
}
