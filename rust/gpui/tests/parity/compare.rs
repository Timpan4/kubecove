use super::*;

pub(super) fn act(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) -> bool {
    let control = match string(step, "action") {
        "openComparison" => "compare-open",
        "chooseComparison" => {
            let label = format!(
                "{} · {}/{}",
                string(step, "context"),
                string(step, "namespace"),
                string(step, "name")
            );
            // A chosen copy hides the list until the user changes it.
            if window.try_find("compare-change").is_some() {
                reveal(window, "detail-body", "compare-change", cx);
                window.click("compare-change", cx);
                window.render_frame(cx);
            }
            for _ in 0..10 {
                if window
                    .within("detail-body")
                    .try_find_by_label(&label)
                    .is_some()
                    || window.try_find("compare-next").is_none()
                {
                    break;
                }
                reveal(window, "detail-body", "compare-next", cx);
                window.click("compare-next", cx);
            }
            locate::click_label(window, "detail-body", &label, cx);
            return true;
        }
        "runComparison" => "compare-run",
        "refreshComparison" => "compare-refresh",
        "expectComparisonChanged" => {
            reveal(window, "detail-body", "compare-diff", cx);
            for (id, context) in [
                ("compare-focus", "focused"),
                ("compare-selected", "compared"),
            ] {
                let info = window.find(id);
                let description = info.description().unwrap();
                for field in [context, "kind", "namespace", "name"] {
                    assert!(description.contains(string(step, field)), "{description}");
                }
                assert!(
                    description.contains("apps/v1")
                        && description.contains("UID ")
                        && description.contains("Read at ")
                );
            }
            let diff = window.find("compare-diff");
            let lines = diff.description().unwrap();
            for (sign, count) in [('-', "before"), ('+', "after")] {
                let expected = format!("replicas: {}", step[count]);
                assert!(
                    lines.lines().any(|line| line
                        .strip_prefix(sign)
                        .is_some_and(|s| s.trim() == expected)),
                    "{lines}"
                );
            }
            return true;
        }
        "expectComparisonCopies" => {
            reveal(window, "detail-body", "compare-diff", cx);
            let diff = window.find("compare-diff");
            let lines = diff.description().unwrap();
            for (sign, field) in [('-', "left"), ('+', "right")] {
                let expected = format!("name: {}", string(step, field));
                assert!(
                    lines.lines().any(|line| line
                        .strip_prefix(sign)
                        .is_some_and(|s| s.trim() == expected)),
                    "{lines}"
                );
            }
            return true;
        }
        "expectComparisonHidden" => {
            assert!(window.try_find("compare-open").is_none());
            return true;
        }
        "expectComparisonUnavailable" => {
            let (id, message) = match string(step, "reason") {
                "denied" => ("compare-selected", "Permission denied"),
                "missing" => ("compare-selected", "no longer exists"),
                "stale" => ("compare-focus", "replaced"),
                other => panic!("Unknown reason {other}"),
            };
            reveal(window, "detail-body", id, cx);
            let selected = window.find(id);
            let description = selected.description().unwrap();
            assert!(
                description.contains(string(step, "context")) && description.contains(message),
                "{description}"
            );
            assert!(window.try_find("compare-refresh").is_some());
            assert!(window.try_find("compare-diff").is_none());
            return true;
        }
        "closeComparison" => "compare-close",
        _ => return false,
    };
    reveal(window, "detail-body", control, cx);
    window.click(control, cx);
    true
}
