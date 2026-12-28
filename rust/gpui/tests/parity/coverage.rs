use super::*;

pub(super) fn act(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) -> bool {
    match string(step, "action") {
        "coverageSelect" => {
            assert_eq!(string(step, "label"), "Log container");
            // Only opens the menu; `finish` moves the highlight once from the confirmed item.
            reveal(window, "detail-body", "log-container", cx);
            window.click("log-container", cx);
        }
        "coverageCopy" => {
            cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(String::new()));
            let label = string(step, "label");
            if label == "Copy evidence" {
                reveal(window, RBAC_TOP, "rbac-copy", cx);
                window.click("rbac-copy", cx);
            } else {
                let target = window.find_by_label(label);
                window.click(locate::id(&target), cx);
            }
            let copied = cx
                .read_from_clipboard()
                .and_then(|item| item.text())
                .unwrap_or_default();
            match string(step, "match") {
                "exact" => assert_eq!(copied, string(step, "text")),
                "contains" => assert!(copied.contains(string(step, "text"))),
                other => panic!("unknown clipboard match {other}"),
            }
        }
        "coverageScript" => {}
        "coverageClick" => {
            if string(step, "label") == "Open events" {
                let target = locate::id(&window.find_by_label("Open events"));
                locate::click_in(window, "incident-guide", target, cx);
                return true;
            }
            let label = string(step, "label");
            if matches!(
                label,
                "Refresh rollout diagnosis" | "Show observed changes" | "Hide observed changes"
            ) || [
                "Logs of ",
                "Events of ",
                "Details of ",
                "Compare revisions of ",
            ]
            .iter()
            .any(|action| label.starts_with(action))
            {
                let target = locate::id(&window.find_by_label(label));
                let pane = if window.try_find("incident-guide").is_some() {
                    "incident-guide"
                } else {
                    "detail-body"
                };
                locate::click_in(window, pane, target, cx);
                return true;
            }
            let (id, anchor) = match string(step, "label") {
                "Resources" => ("open-resources", "open-resources"),
                "Expand all" => ("timeline-expand-all", "detail-body"),
                "Collapse all" => ("timeline-collapse-all", "detail-body"),
                "Logs for this period" => ("timeline-open-logs", "detail-body"),
                "Read container logs" => ("incident-step:0", "incident-guide"),
                "Previous container" if window.try_find("session-dock-logs").is_some() => {
                    ("log-previous", "session-dock-logs")
                }
                "Previous container" => ("log-previous", "detail-body"),
                "Apply range" => ("log-apply-range", "detail-body"),
                "Reload" if window.try_find("session-dock-logs").is_some() => {
                    ("log-reload", "session-dock-logs")
                }
                "Reload" => ("log-reload", "detail-body"),
                "Review Pods" => ("log-review-pods", "detail-body"),
                "Pause" | "Resume" => ("log-pause", "detail-body"),
                "Clear" => ("log-clear", "detail-body"),
                "Latest first" | "Oldest first" => ("log-order", "detail-body"),
                "Wrap lines" => ("log-wrap", "detail-body"),
                "Log tail and time window" => ("log-tail", "detail-body"),
                "5m" => ("log-since-5m", "detail-body"),
                "Any" => ("log-since-Any", "detail-body"),
                "Allow force-conflicts for this resource" => ("yaml-allow-force", "detail-body"),
                "Clear filters" => ("helm-clear-filters", "helm-list"),
                "Clear Helm search" => ("helm-clear", "helm-list"),
                "Show context" | "Hide context" => ("incident-step-context", "incident-guide"),
                "Dock" => ("exec-dock", "detail-body"),
                "Clear terminal" => ("exec-clear", "session-dock"),
                "Stop session" => ("exec-stop", "session-dock"),
                "Restart session" => ("exec-restart", "session-dock"),
                "Discard" => ("action-discard", "actions-scroll"),
                "Done" => ("action-replicas", "actions-scroll"),
                "Revert" => ("action-revert-replicas", "actions-scroll"),
                "Show full diff" | "Collapse diff" => ("yaml-diff-toggle", "detail-body"),
                "Investigate identity" => ("rbac-investigate", RBAC_TOP),
                "User" => ("rbac-identity-user", RBAC_TOP),
                "Group" => ("rbac-identity-group", RBAC_TOP),
                "ServiceAccount" => ("rbac-identity-sa", RBAC_TOP),
                "Resource" => ("rbac-target-resource", RBAC_TOP),
                "Non-resource" => ("rbac-target-non-resource", RBAC_TOP),
                "Verify access" => ("rbac-verify", RBAC_TOP),
                "Load 50 more" => ("rbac-more", RBAC_TOP),
                "Open in Resources" => ("incident-open-resource", "incident-guide"),
                "Next" => ("next-page", "resource-table"),
                "Previous" => ("previous-page", "resource-table"),
                // A dock tab's own close button, named by its Pod, command and container.
                close if close.starts_with("Close ") || close.starts_with("Stop and close ") => {
                    super::locate::click_label(window, "session-dock", close, cx);
                    return true;
                }
                other => panic!("unmapped coverage control {other}"),
            };
            reveal(window, anchor, id, cx);
            assert!(
                window.find(id).visible(),
                "control {id} remains offscreen: {:?}",
                window.find(id).bounds()
            );
            window.click(id, cx);
        }
        "coverageFill" => {
            let (id, anchor) = match string(step, "label") {
                "Resource action filter" => ("action-filter", "actions-scroll"),
                "Log start UTC" | "Log start local time" => ("log-start", "detail-body"),
                "Log end UTC" | "Log end local time" => ("log-end", "detail-body"),
                "Tail log lines" => ("log-tail-lines", "detail-body"),
                "Desired replicas" => ("action-replicas-input", "actions-scroll"),
                "Saved forward cluster context" => ("preset-context", "page"),
                "Saved forward namespace" => ("preset-namespace", "page"),
                "Saved forward Service port" => ("preset-remote", "page"),
                "Saved forward Service name" => ("preset-service", "page"),
                "Saved forward local port" => ("preset-local", "page"),
                "Search RBAC objects" => ("rbac-search", RBAC_TOP),
                "Identity name" => ("rbac-identity-name", RBAC_TOP),
                "Groups" => ("rbac-identity-groups", RBAC_TOP),
                "ServiceAccount namespace" => ("rbac-identity-namespace", RBAC_TOP),
                "Verb" => ("rbac-verb", RBAC_TOP),
                "Resource" => ("rbac-resource", RBAC_TOP),
                "API group, blank for core" => ("rbac-api-group", RBAC_TOP),
                "Namespace, blank for cluster" => ("rbac-namespace", RBAC_TOP),
                "Subresource, optional" => ("rbac-subresource", RBAC_TOP),
                "Resource name, optional" => ("rbac-resource-name", RBAC_TOP),
                "Non-resource URL" => ("rbac-url", RBAC_TOP),
                other => panic!("unmapped coverage input {other}"),
            };
            reveal(window, anchor, id, cx);
            replace_text(window, cx, id, string(step, "value"));
        }
        "coverageText" => {
            let text = string(step, "text");
            if text == "Helm details unavailable" {
                assert!(seek(window, cx, "helm-list", text));
            }
            if text == "Loading Helm release details..." {
                assert!(seek(
                    window,
                    cx,
                    "helm-list",
                    &format!("helm-pending:{text}")
                ));
            }
            assert_eq!(
                window
                    .elements()
                    .iter()
                    .any(|element| element.label() == Some(text)
                        || (matches!(text, "Log stream failed" | "Port-forward failed")
                            && element.label().is_some_and(|label| label
                                .strip_prefix(text)
                                .is_some_and(|tail| tail.starts_with(": "))))
                        || element
                            .description()
                            .is_some_and(|description| description.contains(text))),
                step["visible"] == true,
                "{step}"
            );
        }
        "paletteKey" => window.press(
            match string(step, "key") {
                "Alt+p" => "alt-p",
                "Alt+ArrowUp" => "alt-up",
                "Alt+ArrowDown" => "alt-down",
                "ArrowDown" => "down",
                "ArrowUp" => "up",
                "Enter" => "enter",
                "Escape" => "escape",
                other => panic!("unknown palette key {other}"),
            },
            cx,
        ),
        "expectPaletteOpen" => assert_eq!(
            window.try_find("palette-query").is_some(),
            step["open"] == true
        ),
        "deleteSavedWorkspace" => {
            let name = string(step, "name");
            let label = format!("Delete {name}");
            locate::click_label(window, "launcher-body", &label, cx);
            assert_eq!(
                window.find("workspace-delete-dialog").label(),
                Some(format!("Delete workspace \"{name}\"?").as_str())
            );
            let button_id = if step["confirm"] == false {
                "workspace-delete-cancel"
            } else {
                "workspace-delete-confirm"
            };
            window.click(button_id, cx);
            assert!(window.try_find("workspace-delete-dialog").is_none());
        }
        "importDecision" => {
            window.click(format!("workspace-import:0:{}", string(step, "choice")), cx)
        }
        "cancelImport" => window.click("workspace-import-cancel", cx),
        "searchEvents" => replace_text(window, cx, "events-search", string(step, "value")),
        _ => return false,
    }
    true
}

pub(super) fn finish(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) {
    assert_eq!(window.find("log-container").expanded(), Some(true));
    let target = string(step, "value");
    if window.find("log-container").value() != Some(target) {
        window.press(
            match target {
                "app" | "uploader" => "up",
                "sidecar" => "down",
                other => panic!("unknown mock log container {other}"),
            },
            cx,
        );
    }
    window.press("enter", cx);
}
