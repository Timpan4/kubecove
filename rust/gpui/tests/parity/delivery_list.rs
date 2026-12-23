use super::*;

fn row(step: &Value) -> String {
    let part = |key| string(step, key);
    format!(
        "delivery-row:{}:{}:{}:{}",
        part("context"),
        part("kind"),
        part("namespace"),
        part("name")
    )
}

fn expect_label(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, id: String, text: &str) {
    assert!(seek(window, cx, "gitops-list", &id), "{id} is missing");
    assert_eq!(window.find(id).label(), Some(text));
}

pub(super) fn act(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) -> bool {
    match string(step, "action") {
        "openDeliveries" => {
            if step["from"] == "page" {
                window.click("open-deliveries", cx);
            } else {
                window.click("nav:All deliveries", cx);
            }
        }
        "leaveDeliveries" => window.click("deliveries-back", cx),
        "expectDeliveryHeadline" => {
            expect_label(
                window,
                cx,
                "deliveries-headline".into(),
                string(step, "text"),
            );
        }
        "expectDeliveryTotals" => {
            expect_label(window, cx, "deliveries-totals".into(), string(step, "text"));
        }
        "expectDeliveryCut" => {
            expect_label(window, cx, "deliveries-cut".into(), string(step, "text"));
        }
        "expectDeliveryCoverage" => {
            let context = string(step, "context");
            let summary = format!("deliveries-summary:{context}");
            expect_label(window, cx, summary, string(step, "summary"));
            let gaps = strings(step, "gaps");
            for (index, gap) in gaps.iter().enumerate() {
                let id = format!("deliveries-gap:{context}:{index}");
                expect_label(window, cx, id, gap);
            }
            let more = format!("deliveries-gap:{context}:{}", gaps.len());
            assert!(window.try_find(more).is_none(), "{context} has more gaps");
        }
        "groupDeliveries" => {
            let id = format!("deliveries-group-by:{}", string(step, "by"));
            assert!(seek(window, cx, "gitops-list", &id));
            window.click(id, cx);
        }
        "expectDeliveryGroup" => {
            let label = string(step, "label");
            let text = format!("{label} {}", step["count"]);
            expect_label(window, cx, format!("delivery-group:{label}"), &text);
        }
        "expectDeliveryRow" => {
            let id = row(step);
            assert!(seek(window, cx, "gitops-list", &id), "{id} is missing");
            let label = window.find(id).label().expect("row label").to_owned();
            let parts: Vec<&str> = label.split(" · ").collect();
            let uid = format!("UID {}", string(step, "uid"));
            for fact in strings(step, "facts").into_iter().chain([uid]) {
                assert!(parts.contains(&fact.as_str()), "{fact} is not in {label}");
            }
        }
        "openDeliveryRow" => {
            let id = row(step);
            assert!(seek(window, cx, "gitops-list", &id), "{id} is missing");
            window.click(id, cx);
        }
        "refreshDeliveries" => {
            assert!(seek(window, cx, "gitops-list", "deliveries-refresh"));
            window.click("deliveries-refresh", cx);
        }
        _ => return false,
    }
    true
}
