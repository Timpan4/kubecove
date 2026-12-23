//! Gateway API evidence steps. A card lists its rows and conditions in its
//! description, and a section lists its notes there.
use super::*;

/// The evidence card titled `title`. A metadata field can carry the same label.
fn find_card(window: &mut gpui_kit::Window, title: &str) -> gpui_kit::test::ElementSnapshot {
    let mut cards: Vec<_> = window
        .within("detail-body")
        .find_all_by_label(title)
        .into_iter()
        .filter(|card| locate::id(card).to_string().starts_with("gateway-card:"))
        .collect();
    assert_eq!(cards.len(), 1, "Gateway evidence cards titled {title:?}");
    cards.remove(0)
}

fn has_text(window: &mut gpui_kit::Window, text: &str) -> bool {
    window
        .within("detail-body")
        .elements()
        .iter()
        .any(|element| {
            let id = format!("{:?}", locate::id(element));
            id.contains("gateway-")
                && !id.contains("gateway-card:")
                && (element.label() == Some(text)
                    || element
                        .description()
                        .is_some_and(|notes| notes.lines().any(|line| line == text)))
        })
}

pub(super) fn act(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) -> bool {
    match string(step, "action") {
        "expectGatewayCard" => {
            let card = find_card(window, string(step, "card"));
            let description = card.description().unwrap();
            for text in strings(step, "texts") {
                let value = format!(": {text}");
                assert!(
                    description
                        .lines()
                        .any(|line| line == text || line.ends_with(&value)),
                    "{text:?} is not in {description}"
                );
            }
        }
        "expectGatewayText" => {
            let text = string(step, "text");
            assert!(has_text(window, text), "no Gateway evidence text {text:?}");
        }
        "expectNoGatewayText" => {
            let text = string(step, "text");
            assert!(!has_text(window, text), "Gateway evidence shows {text:?}");
        }
        "openGatewayTarget" => {
            let card = find_card(window, string(step, "card"));
            let card = locate::id(&card).to_string();
            let buttons = card.replace("gateway-card:", "gateway-open:") + ":";
            let label = format!("Open {}", string(step, "target"));
            let button = window
                .within("detail-body")
                .find_all_by_label(&label)
                .iter()
                .map(locate::id)
                .find(|id| id.to_string().starts_with(&buttons))
                .unwrap_or_else(|| panic!("no {label:?} in {card}"));
            locate::click_in(window, "detail-body", button, cx);
        }
        "expectGatewayOpenError" => {
            let card = find_card(window, string(step, "card")).bounds();
            let area = window.find("detail-body").bounds();
            let error = window.find("gateway-open-error");
            assert_eq!(error.label(), Some(string(step, "text")));
            let shown = error.bounds();
            assert!(
                shown.top() >= card.top() && shown.bottom() <= card.bottom(),
                "the error at {shown:?} is outside its card at {card:?}"
            );
            assert!(
                error.visible() && shown.top() >= area.top() && shown.bottom() <= area.bottom(),
                "the error at {shown:?} is outside the viewport {area:?}"
            );
        }
        "expectRouteOutcome" => {
            let route = window
                .within("detail-body")
                .find_all_by_label(string(step, "route"))
                .iter()
                .map(|element| locate::id(element).to_string())
                .find(|id| id.starts_with("request-route:"))
                .unwrap_or_else(|| panic!("no route {:?}", string(step, "route")));
            let outcome = [format!("{route}:message"), format!("{route}:clear")]
                .into_iter()
                .find_map(|id| window.try_find(id))
                .unwrap_or_else(|| panic!("{route} states no outcome"));
            assert_eq!(outcome.label(), Some(string(step, "text")));
        }
        "refreshGateway" => {
            locate::click_label(window, "detail-body", "Refresh evidence", cx);
        }
        _ => return false,
    }
    true
}
