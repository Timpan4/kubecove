//! The delivery of two compared copies, matching `web-delivery-compare.ts`.
use super::*;

const BODY: &str = "detail-body";

/// The index of the side card for the step's role and exact context.
fn side(window: &gpui_kit::Window, step: &Value) -> usize {
    let label = format!("{} · {}", string(step, "side"), string(step, "context"));
    (0..2)
        .find(|index| {
            let id = format!("delivery-compare-side:{index}");
            window.find(id).label() == Some(label.as_str())
        })
        .unwrap_or_else(|| panic!("no side {label:?}"))
}

fn assert_lines(shown: &str, step: &Value, key: &str) {
    for line in step[key].as_array().unwrap() {
        let line = line.as_str().unwrap();
        assert!(
            shown.lines().any(|text| text == line),
            "missing {line:?} in {shown}"
        );
    }
}

pub(super) fn act(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) -> bool {
    match string(step, "action") {
        "expectDeliveryComparison" => {
            window.render_frame(cx);
            let found = ["delivery-compare-images", "delivery-compare-source"]
                .map(|id| window.find(id))
                .into_iter()
                .find(|statement| statement.label() == Some(string(step, "headline")));
            let statement = found.unwrap_or_else(|| {
                panic!(
                    "no {:?}: {:?}",
                    string(step, "headline"),
                    ["delivery-compare-images", "delivery-compare-source"]
                        .map(|id| window.find(id).label().map(str::to_owned))
                )
            });
            assert_lines(statement.description().unwrap_or_default(), step, "lines");
        }
        "expectDeliverySide" => {
            window.render_frame(cx);
            let index = side(window, step);
            let card = window.find(format!("delivery-compare-side:{index}"));
            assert_lines(card.description().unwrap_or_default(), step, "texts");
            if let Some(state) = step["state"].as_str() {
                let badge = window.find(format!("delivery-compare-state:{index}"));
                assert_eq!(badge.label(), Some(state));
            }
        }
        "inspectDeliverySideBlocker" => {
            let index = side(window, step);
            let label = format!("Inspect {}", string(step, "inspect"));
            let id = (0..)
                .map(|row| format!("delivery-compare-inspect:{index}:{row}"))
                .take_while(|id| window.try_find(id.clone()).is_some())
                .find(|id| window.find(id.clone()).label() == Some(label.as_str()))
                .unwrap_or_else(|| panic!("no button {label:?}"));
            reveal(window, BODY, &id, cx);
            window.click(id, cx);
        }
        "expectNoDeliveryComparison" => {
            window.render_frame(cx);
            assert!(window.try_find("detail-identity").is_some());
            assert!(window.try_find("delivery-compare").is_none());
        }
        "expectDeliveryComparisonFits" => {
            window.render_frame(cx);
            let body = window.find(BODY).bounds();
            for id in [
                "delivery-compare-images",
                "delivery-compare-source",
                "delivery-compare-side:0",
                "delivery-compare-side:1",
                "delivery-compare-inspect:0:0",
            ] {
                let bounds = window.find(id).bounds();
                assert!(
                    bounds.left() >= body.left() && bounds.right() <= body.right(),
                    "{id} at {bounds:?} leaves the detail body at {body:?}"
                );
            }
        }
        _ => return false,
    }
    true
}
