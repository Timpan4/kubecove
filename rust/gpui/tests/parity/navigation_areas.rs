//! The pages, Details sections and settings category the Wave 3 areas live in.
use super::*;

const SIDEBAR: &str = "sidebar-tree";

/// The sidebar row that stands for an area. Installing a chart has none of its own.
fn row(area: &str) -> String {
    match area {
        "Install chart" => "nav:Helm".into(),
        area => format!("nav:{area}"),
    }
}

fn palette_label(area: &str) -> String {
    match area {
        "Definitions" | "Administration" => format!("GitOps › {area}"),
        "Install chart" => format!("Helm › {area}"),
        area => area.into(),
    }
}

/// Unfolds GitOps when the area's row is inside it.
fn unfold(window: &mut gpui_kit::Window, area: &str, cx: &mut gpui_kit::App) {
    window.render_frame(cx);
    if matches!(area, "Definitions" | "Administration") && window.try_find(row(area)).is_none() {
        reveal(window, SIDEBAR, "nav-toggle:GitOps", cx);
        window.click("nav-toggle:GitOps", cx);
        window.render_frame(cx);
    }
}

fn expect_section(
    window: &mut gpui_kit::Window,
    anchor: &str,
    title: &str,
    cx: &mut gpui_kit::App,
) {
    let id = format!("area-section:{title}");
    reveal(window, anchor, &id, cx);
    let section = window.find(id);
    assert!(section.visible(), "{title} is not visible");
    assert_eq!(section.label(), Some(title));
}

pub(super) fn act(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) -> bool {
    match string(step, "action") {
        "openArea" => {
            let area = string(step, "area");
            unfold(window, area, cx);
            reveal(window, SIDEBAR, &row(area), cx);
            window.click(row(area), cx);
            if area == "Install chart" {
                resource_table::tab_to(window, "helm-install-chart", cx);
                window.press("enter", cx);
            }
        }
        // `finish` presses Enter once the results match the query.
        "openAreaFromPalette" => {
            window.click("open-palette", cx);
            window.render_frame(cx);
            let label = palette_label(string(step, "area"));
            replace_text(window, cx, "palette-query", &label);
        }
        "expectArea" => {
            let area = string(step, "area");
            let title = window.find("area-title");
            assert!(title.visible());
            assert_eq!(title.label(), Some(area));
            unfold(window, area, cx);
            reveal(window, SIDEBAR, &row(area), cx);
            assert_eq!(window.find(row(area)).selected(), Some(true), "{area}");
        }
        "backToGitOps" => {
            let back = if step["page"] == "All deliveries" {
                "deliveries-back"
            } else {
                "area-back"
            };
            resource_table::tab_to(window, back, cx);
            window.press("enter", cx);
        }
        "expectDetailArea" => expect_section(window, "detail-body", string(step, "section"), cx),
        "expectHelmReleaseOperations" => {
            assert!(seek(
                window,
                cx,
                "helm-list",
                "area-section:Release operations"
            ));
            expect_section(window, "helm-list", "Release operations", cx);
        }
        "openAccessExplanation" => {
            resource_table::tab_to(window, "detail-error:explain", cx);
            window.press("enter", cx);
        }
        "expectAccessExplanation" => {
            let anchor = if window.try_find("detail-body").is_some() {
                "detail-body"
            } else {
                RBAC_TOP
            };
            expect_section(window, anchor, "Access explanation", cx);
        }
        _ => return false,
    }
    true
}

pub(super) fn finish(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) {
    // The focus returns after the frame that drops the back button.
    if step["action"] == "backToGitOps" {
        window.render_frame(cx);
        let opener = match string(step, "opener") {
            "button" => "open-deliveries".to_owned(),
            _ => row(string(step, "page")),
        };
        let focused = kubecove_gpui::focused_control(window, cx).map(|id| id.to_string());
        assert_eq!(focused, Some(opener));
        return;
    }
    if step["action"] != "openAreaFromPalette" {
        return;
    }
    let label = palette_label(string(step, "area"));
    let entry = window.within("palette-list").find_by_label(&label);
    assert_eq!(entry.selected(), Some(true), "Enter would not open {label}");
    window.press("enter", cx);
    // The palette stays drawn while it fades out.
    overlay_motion::settle(window, cx);
    assert!(window.try_find("palette-dialog").is_none());
}
