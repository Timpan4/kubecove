use super::*;

// Complete the high-level launcher action for the seeded sessions. A raw
// requestLauncher leaves the decision to the scenario.
pub(super) fn finish_launcher(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) {
    if (step["action"] == "openLauncher"
        || (step["action"] == "overviewOperation" && step["destination"] == "Workspaces"))
        && window.try_find("exec-leave-confirm").is_some()
    {
        window.click("exec-leave-confirm", cx);
    }
}

pub(super) fn act(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) -> bool {
    match string(step, "action") {
        "openLauncher" => window.click("header-workspaces", cx),
        "expectSavedWorkspace" => assert_eq!(
            window
                .within("launcher")
                .find_by_label(string(step, "name"))
                .description(),
            Some(string(step, "summary"))
        ),
        "expectContextUnavailable" => assert_eq!(
            window
                .within("launcher")
                .try_find_by_label(&format!("{} Context unavailable", string(step, "name")))
                .is_some(),
            step["visible"]
                .as_bool()
                .expect("contract validates visible"),
            "{} Context unavailable badge",
            string(step, "name")
        ),
        "expectScopeChoiceUnavailable" => assert_eq!(
            window
                .within("launcher")
                .find_by_label(string(step, "name"))
                .description(),
            Some("Unavailable")
        ),
        "openSavedWorkspace" => {
            let label = format!("Open {}", string(step, "name"));
            locate::click_label(window, "launcher-body", &label, cx);
        }
        "nameWorkspace" => replace_text(window, cx, "workspace-name", string(step, "value")),
        "selectWorkspaceContext" => {
            window.click("workspace-context", cx);
            window.render_frame(cx);
            window.click(format!("workspace-context:{}", string(step, "context")), cx);
        }
        "toggleWorkspaceNamespace" => {
            let id = format!("workspace-namespace:{}", string(step, "namespace"));
            locate::click_in(window, "workspace-namespaces", id.into(), cx);
        }
        "createWorkspace" => window.click("workspace-create", cx),
        "expectOpenWorkspace" => {
            let title = window.find("workspace-title");
            assert_eq!(title.label(), Some(string(step, "name")));
            let context = window.find("scope-context");
            assert_eq!(context.label(), Some(string(step, "context")));
        }
        "selectRbacCategory" => locate::click_in(
            window,
            "page",
            format!("rbac-category:{}", string(step, "category")).into(),
            cx,
        ),
        "expectRbacCategory" => assert_eq!(
            window
                .find(format!("rbac-category:{}", string(step, "category")))
                .selected(),
            Some(true)
        ),
        "filterRbacRisk" => {
            window.click(format!("rbac-risk-filter:{}", string(step, "filter")), cx)
        }
        "expectRbacItem" => assert_eq!(
            window
                .within("rbac-queue")
                .find_by_label(string(step, "title"))
                .description(),
            Some(string(step, "risk"))
        ),
        "expectNoRbacItem" => assert!(
            window
                .within("rbac-queue")
                .try_find_by_label(string(step, "title"))
                .is_none()
        ),
        "selectRbacItem" => {
            // A card partly below the window counts as visible, so reveal it
            // whole before the click lands on its center.
            let gpui_kit::ElementId::Name(target) = locate::id(
                &window
                    .within("rbac-queue")
                    .find_by_label(string(step, "title")),
            ) else {
                panic!("RBAC queue cards have named IDs");
            };
            reveal(window, RBAC_TOP, &target, cx);
            window.click(target.to_string(), cx);
        }
        "editRbacReviewNote" => {
            locate::click_in(window, "page", "rbac-review-editor".into(), cx);
            window.press("secondary-a", cx);
            window.input(string(step, "value"), cx);
        }
        "expectRbacReviewNote" => assert_eq!(
            window.find_by_label("RBAC review note").value(),
            Some(string(step, "value"))
        ),
        "saveRbacReview" => locate::click_in(
            window,
            "page",
            format!("rbac-mark-{}", string(step, "disposition")).into(),
            cx,
        ),
        "expectRbacReview" => assert_eq!(
            window.find("rbac-review-status").label(),
            Some(string(step, "label"))
        ),
        "clearRbacReview" => locate::click_in(window, "page", "rbac-clear-review".into(), cx),
        "investigateRbacSubject" => {
            let target = format!("rbac-subject:{}", string(step, "subject"));
            reveal(window, RBAC_TOP, &target, cx);
            window.click(target, cx);
        }
        "expectRbacIdentity" => assert_eq!(
            window.find("rbac-identity").label(),
            Some(string(step, "identity"))
        ),
        "expectRbacGrant" => assert!(
            !window
                .within("rbac-grants")
                .find_all_by_label(string(step, "grant"))
                .is_empty()
        ),
        "expectNoRbacGrant" => assert!(
            window
                .within("rbac-grants")
                .find_all_by_label(string(step, "grant"))
                .is_empty()
        ),
        "verifyRbacAccess" => {
            // The verifier sits below the fold of the page's scroll area. The
            // click follows in `finish`, after the edit's change events apply.
            reveal(window, RBAC_TOP, "rbac-verb", cx);
            replace_text(window, cx, "rbac-verb", string(step, "verb"));
        }
        "expectRbacVerifyEnabled" => assert_eq!(
            window.find("rbac-verify").description(),
            Some(if step["enabled"] == true {
                "enabled"
            } else {
                "disabled"
            })
        ),
        "expectRbacVerdict" => assert_eq!(
            window.find("rbac-verdict").label(),
            Some(string(step, "outcome"))
        ),
        "openSettings" => {
            let launcher = window.try_find("launcher-settings").is_some();
            let id = if launcher {
                "launcher-settings"
            } else {
                "open-settings"
            };
            window.click(id, cx);
        }
        "closeSettings" => locate::click_in(window, "page", "settings-back".into(), cx),
        "showSettingsSection" => locate::click_in(
            window,
            "page",
            format!("settings-section:{}", string(step, "section")).into(),
            cx,
        ),
        "searchSettings" => replace_text(window, cx, "settings-search", string(step, "value")),
        "expectSettingsHeading" => assert_eq!(
            window.find("settings-heading").label(),
            Some(string(step, "heading"))
        ),
        "expectSettingRow" => assert!(
            window
                .try_find(format!("setting-row:{}", string(step, "title")))
                .is_some()
        ),
        "expectNoSettingRow" => assert!(
            window
                .try_find(format!("setting-row:{}", string(step, "title")))
                .is_none()
        ),
        "expectSettingsEmpty" => assert_eq!(
            window.find("settings-empty").label(),
            Some(format!("No settings match \"{}\".", string(step, "value")).as_str())
        ),
        "setKubeconfigEnvVar" => {
            replace_text(window, cx, "kubeconfig-env-var", string(step, "value"));
            window.click("kubeconfig-env-save", cx);
        }
        "expectKubeconfigEnvVar" => assert_eq!(
            window.find("kubeconfig-env-var").value(),
            Some(string(step, "value"))
        ),
        "selectSettingOption" => locate::click_in(
            window,
            "page",
            format!(
                "setting-option:{}:{}",
                string(step, "setting"),
                string(step, "value")
            )
            .into(),
            cx,
        ),
        "expectSettingOption" => assert_eq!(
            window
                .find(format!(
                    "setting-option:{}:{}",
                    string(step, "setting"),
                    string(step, "value")
                ))
                .selected(),
            Some(true)
        ),
        "moveResourceKindEarlier" => locate::click_in(
            window,
            "page",
            format!("kind-order:{}:Earlier", string(step, "kind")).into(),
            cx,
        ),
        "expectResourceKindPosition" => assert_eq!(
            window
                .find(format!("kind-order-item:{}", string(step, "kind")))
                .description(),
            Some(format!("{}:{}", string(step, "lane"), step["index"]).as_str())
        ),
        "expectDeliveryView" => assert_eq!(
            window
                .find(format!(
                    "{}-view:{}",
                    if string(step, "page") == "GitOps" {
                        "gitops"
                    } else {
                        "helm"
                    },
                    string(step, "mode")
                ))
                .selected(),
            Some(true)
        ),
        "restartClient" => {}
        "toggleSetting" => locate::click_in(
            window,
            "page",
            format!("setting:{}", string(step, "setting")).into(),
            cx,
        ),
        "expectSetting" => assert_eq!(
            window
                .find(format!("setting:{}", string(step, "setting")))
                .checked(),
            Some(step["checked"].as_bool().expect("missing checked"))
        ),
        "openPalette" => {
            match string(step, "via") {
                // Cmd on macOS, Ctrl elsewhere, like the web's `ControlOrMeta+K`.
                "shortcut" => window.press("secondary-k", cx),
                "button" => window.click("open-palette", cx),
                other => panic!("unknown palette opener: {other}"),
            }
            window.render_frame(cx);
            assert!(window.find("palette-dialog").visible());
        }
        "searchPalette" => replace_text(window, cx, "palette-query", string(step, "value")),
        "filterPalette" => {
            let id = format!("palette-filter:{}", string(step, "filter"));
            window.click(id.clone(), cx);
            window.render_frame(cx);
            assert_eq!(window.find(id).selected(), Some(true));
        }
        "togglePalettePreview" => {
            assert!(window.find("palette-preview-shortcut").visible());
            window.click("palette-preview-toggle", cx);
        }
        "expectPalettePreview" => {
            let title = step["title"].as_str().unwrap();
            if title.is_empty() {
                assert!(window.try_find("palette-preview-title").is_none());
            } else {
                let heading = window.find("palette-preview-title");
                assert!(heading.visible());
                assert_eq!(heading.label(), Some(title));
            }
        }
        "openPalettePreview" => window.click("palette-preview-open", cx),
        "expectPaletteActions" => {
            let prompt = Some("Search views, namespaces, resources, and actions");
            assert_eq!(
                window.find("open-palette").label(),
                Some("Search resources & actions")
            );
            assert_eq!(window.find("palette-query").label(), prompt);
            let heading = window.find("palette-heading:Actions");
            assert_eq!(heading.label(), Some("Actions"));
            let list = window.find("palette-list").bounds();
            let settings = window.find("palette-entry:action:settings").bounds();
            assert!(heading.bounds().top() >= list.top());
            assert!(heading.bounds().bottom() <= settings.top());
            assert!(settings.bottom() <= list.bottom());
            assert!(settings.bottom() <= window.find("palette-heading:Go to").bounds().top());
        }
        "expectPaletteActionRow" => {
            let row = string(step, "row");
            assert_eq!(window.find("show-actions").selected(), Some(true));
            let rows: Vec<_> = window
                .elements()
                .iter()
                .filter_map(|element| match element.path().last()? {
                    gpui_kit::ElementId::Name(id) => {
                        id.strip_prefix("action-row-").map(str::to_owned)
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(rows, [row]);
        }
        "expectPaletteResource" => assert!(palette_resource(window, step).is_some()),
        "expectNoPaletteResource" => assert!(palette_resource(window, step).is_none()),
        "choosePaletteResource" => {
            let target = locate::id(&palette_resource(window, step).expect("palette resource"));
            locate::click_in(window, "palette-list", target, cx);
        }
        "expectPaletteEntry" => assert!(
            window
                .within("palette-list")
                .try_find_by_label(string(step, "label"))
                .is_some()
        ),
        "expectNoPaletteEntry" => assert!(
            window
                .within("palette-list")
                .try_find_by_label(string(step, "label"))
                .is_none()
        ),
        "choosePaletteEntry" => {
            locate::click_label(window, "palette-list", string(step, "label"), cx)
        }
        _ => return false,
    }
    true
}
