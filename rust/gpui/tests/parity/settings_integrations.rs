//! User actions for the settings host adapters. No dialog or external server opens.
use super::{locate, replace_text, string};
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{App, ScrollDelta, Window, point, px};
use serde_json::Value;

pub fn act(window: &mut Window, cx: &mut App, step: &Value) -> bool {
    match string(step, "action") {
        "fillSettingsField" => replace_text(
            window,
            cx,
            match string(step, "field") {
                "Server URL" => "remote-server-url",
                "KubeCove groups" => "kubecove-groups",
                _ => "remote-server-token",
            },
            string(step, "value"),
        ),
        "clickSettingsButton" => {
            let id = format!("settings-button:{}", string(step, "label"));
            reveal_in_page(window, cx, &id);
            window.click(id, cx)
        }
        "expectSettingsText" => {
            assert!(
                window.elements().iter().any(|element| element
                    .label()
                    .is_some_and(|text| text.contains(string(step, "value")))),
                "Missing settings text {:?}; rendered labels: {:?}",
                string(step, "value"),
                window
                    .elements()
                    .iter()
                    .filter_map(|element| element.label().map(str::to_owned))
                    .collect::<Vec<_>>()
            );
        }
        "expectNoSettingsText" => {
            assert!(
                !window.elements().iter().any(|element| element
                    .label()
                    .is_some_and(|text| text.contains(string(step, "value")))),
                "Unexpected settings text"
            );
        }
        "addServerKubeconfigPath" => {
            locate::click_in(window, "page", "kubeconfig-server-path".into(), cx);
            window.press("secondary-a", cx);
            window.input(string(step, "value"), cx);
            locate::click_in(window, "page", "settings-button:Add server path".into(), cx);
        }
        "addPastedKubeconfigPaths" | "fillKubeconfigPathDraft" => {
            locate::click_in(window, "page", "kubeconfig-paths-input".into(), cx);
            window.press("secondary-a", cx);
            window.input(string(step, "value"), cx);
            if string(step, "action") == "addPastedKubeconfigPaths" {
                locate::click_in(
                    window,
                    "page",
                    "settings-button:Add pasted paths".into(),
                    cx,
                );
            }
        }
        "expectKubeconfigPathDraft" => {
            window.render_frame(cx);
            // The field of the current mode: the server path when remote, else the pasted paths.
            let (label, id) = if window
                .try_find_by_label("Kubeconfig path on server")
                .is_some()
            {
                ("Kubeconfig path on server", "kubeconfig-server-path")
            } else {
                ("Paste kubeconfig paths", "kubeconfig-paths-input")
            };
            let draft = |window: &mut Window| {
                window
                    .find_by_label(label)
                    .value()
                    .unwrap_or_default()
                    .to_owned()
            };
            let value = string(step, "value");
            assert_eq!(draft(window), value);
            // GPUI inputs expose no disabled flag, so typing tells: a disabled field keeps its text.
            let probe = format!("{value}#");
            locate::click_in(window, "page", id.into(), cx);
            window.press("secondary-a", cx);
            window.input(&probe, cx);
            window.render_frame(cx);
            let accepted = draft(window) == probe;
            if accepted {
                window.press("secondary-a", cx);
                if value.is_empty() {
                    window.press("backspace", cx);
                } else {
                    window.input(value, cx);
                }
                window.render_frame(cx);
            }
            let enabled = step["enabled"].as_bool().expect("missing enabled");
            assert_eq!(accepted, enabled, "{label} accepts input");
            assert_eq!(draft(window), value);
        }
        "expectAccessibleName" => {
            let name = string(step, "name");
            assert!(
                !window.find_all_by_label(name).is_empty(),
                "no element is labeled {name:?}"
            );
        }
        "clickKubeconfigPathButton" => {
            let id = format!(
                "kubeconfig-path-button:{}:{}",
                string(step, "label"),
                string(step, "value")
            );
            locate::click_in(window, "page", id.into(), cx);
        }
        "expectKubeconfigPathBefore" => {
            // A row above another has the smaller y origin.
            let row = |path: &str| {
                window
                    .find(format!("kubeconfig-path:{path}"))
                    .bounds()
                    .origin
                    .y
            };
            assert!(
                row(string(step, "value")) < row(string(step, "other")),
                "{} is not above {}",
                string(step, "value"),
                string(step, "other")
            );
        }
        "expectMaskedToken" => {
            // GPUI Kit excludes password values from accessibility and test snapshots.
            assert!(!window.elements().iter().any(|element| {
                element
                    .value()
                    .is_some_and(|text| text.contains("parity-controlled-credential"))
            }));
        }
        "configureSettingsMock"
        | "configureAccountMock"
        | "expectRuntimeEndpoint"
        | "expectWorkspaceExport"
        | "expectExportedShortcut"
        | "dropRemoteConnection"
        | "remoteSessionSignal" => {}
        "expectRemoteNotice" => {
            let texts = remote_notice_texts(window);
            assert!(
                texts
                    .iter()
                    .any(|text| text.contains(string(step, "value"))),
                "Missing remote notice {:?}; notice: {texts:?}",
                string(step, "value")
            );
        }
        "expectNoRemoteNotice" => {
            assert!(window.try_find("remote-content-notice-message").is_none());
        }
        "clickRemoteNoticeButton" => window.click(
            format!("remote-content-notice-button:{}", string(step, "label")),
            cx,
        ),
        "reopenStoredSettings" => {
            window.click("settings-back", cx);
        }
        _ => return false,
    }
    true
}

/// The labels of the notice shown in the workspace and in Settings: its title, its message
/// and the detail lines of a refused sign-in (`{place}-detail-{n}`, numbered from zero).
fn remote_notice_texts(window: &mut Window) -> Vec<String> {
    let mut texts = Vec::new();
    for place in ["remote-content-notice", "settings-notice"] {
        for id in [format!("{place}-title"), format!("{place}-message")] {
            texts.extend(
                window
                    .try_find(id)
                    .and_then(|element| element.label().map(str::to_owned)),
            );
        }
        for index in 0.. {
            let Some(element) = window.try_find(format!("{place}-detail-{index}")) else {
                break;
            };
            texts.extend(element.label().map(str::to_owned));
        }
    }
    texts
}

/// A web click scrolls its target into view first. Scrolls the settings page until the
/// button's centre is in the page, so a long Users list is reachable without a scroll step.
fn reveal_in_page(window: &mut Window, cx: &mut App, id: &str) {
    for _ in 0..8 {
        window.render_frame(cx);
        let Some(target) = window
            .try_find(id.to_owned())
            .map(|element| element.bounds())
        else {
            return;
        };
        let page = window.find("page").bounds();
        let offset = target.center().y - page.center().y;
        if f32::from(offset).abs() < 4. {
            return;
        }
        window.scroll(
            "page",
            ScrollDelta::Pixels(point(px(0.), px(-f32::from(offset)))),
            cx,
        );
    }
}
