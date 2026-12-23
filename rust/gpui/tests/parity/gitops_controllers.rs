use super::*;

fn row(step: &Value) -> String {
    format!(
        "gitops-controller:{}:{}:{}",
        string(step, "kind"),
        string(step, "namespace"),
        string(step, "name")
    )
}

pub(super) fn act(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) -> bool {
    match string(step, "action") {
        "configureGitOpsControllers" => {
            assert!(seek(window, cx, "gitops-list", "live-status"));
            window.click("live-status", cx);
            window.render_frame(cx);
            window.click("refresh", cx);
            // The menu stays open after a refresh, so close it before later steps click under it.
            window.render_frame(cx);
            window.click("live-status", cx);
        }
        "expectGitOpsControllers" => {
            let provider = string(step, "provider");
            assert_eq!(
                window
                    .find(format!("gitops-controllers-status:{provider}"))
                    .label(),
                Some(string(step, "status"))
            );
            let detail = window.try_find(format!("gitops-controllers-detail:{provider}"));
            assert_eq!(
                detail.as_ref().and_then(|detail| detail.label()),
                step["detail"].as_str()
            );
        }
        "toggleGitOpsControllers" => {
            let id = format!("gitops-controllers-toggle:{}", string(step, "provider"));
            assert_eq!(
                window.find(id.clone()).expanded(),
                Some(step["expanded"] != true)
            );
            window.click(id, cx);
        }
        "expectGitOpsController" => {
            let label = window.find(row(step)).label().map(str::to_owned);
            let label = label.expect("the controller row has a label");
            let parts: Vec<&str> = label.split(" · ").collect();
            for fact in step["facts"].as_array().expect("facts") {
                let fact = fact.as_str().expect("fact text");
                assert!(parts.contains(&fact), "{fact} is not in {label}");
            }
        }
        "expectNoGitOpsController" => assert!(window.try_find(row(step)).is_none()),
        "openGitOpsController" => {
            let id = row(step);
            reveal(window, "gitops-list", &id, cx);
            window.click(id, cx);
        }
        _ => return false,
    }
    true
}
