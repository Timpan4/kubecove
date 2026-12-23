//! The order of the Details sections and what each one states, matching
//! `web-details-composition.ts`.
use super::resource_table::tab_to;
use super::*;
use gpui_kit::test::ElementSnapshot;

const BODY: &str = "detail-body";
const PREFIX: &str = "details-section:";

fn section(title: &str) -> String {
    format!("{PREFIX}{title}")
}

/// The title of the section that contains `element`.
fn title(element: &ElementSnapshot) -> Option<String> {
    element
        .path()
        .iter()
        .find_map(|part| part.to_string().strip_prefix(PREFIX).map(str::to_owned))
}

/// Every section that says `text`, once for each time it does.
fn stating(window: &gpui_kit::Window, text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for element in window.elements().iter() {
        let Some(title) = title(element) else {
            continue;
        };
        let count: usize = [element.label(), element.description()]
            .into_iter()
            .flatten()
            .map(|shown| shown.matches(text).count())
            .sum();
        found.extend(std::iter::repeat_n(title, count));
    }
    found
}

/// Clicks a control, or reaches it with Tab and presses Enter.
fn use_control(window: &mut gpui_kit::Window, id: &str, step: &Value, cx: &mut gpui_kit::App) {
    if step["via"] == "keyboard" {
        tab_to(window, id.to_owned(), cx);
        window.press("enter", cx);
    } else {
        reveal(window, BODY, id, cx);
        window.click(id.to_owned(), cx);
    }
}

pub(super) fn act(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) -> bool {
    match string(step, "action") {
        "expectSections" => {
            window.render_frame(cx);
            let mut shown: Vec<_> = window
                .elements()
                .iter()
                .filter(|element| {
                    element
                        .path()
                        .last()
                        .is_some_and(|id| id.to_string().starts_with(PREFIX))
                        && f32::from(element.bounds().size.height) > 0.
                })
                .map(|element| (element.bounds().top(), title(element).unwrap()))
                .collect();
            shown.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
            let shown: Vec<_> = shown.iter().map(|(_, title)| title.as_str()).collect();
            let expected: Vec<_> = step["sections"]
                .as_array()
                .unwrap()
                .iter()
                .map(|title| title.as_str().unwrap())
                .collect();
            assert_eq!(shown, expected);
        }
        "openEvidence" => {
            let scope = section(string(step, "section"));
            let scope = gpui_kit::ElementId::Name(scope.into());
            let id = window
                .elements()
                .iter()
                .find(|element| {
                    element.path().contains(&scope)
                        && element
                            .label()
                            .is_some_and(|label| label.starts_with("Evidence for "))
                })
                .map(locate::id)
                .expect("closed evidence");
            use_control(window, &id.to_string(), step, cx);
        }
        "expectStatedOnce" => {
            assert_eq!(
                stating(window, string(step, "text")),
                [string(step, "section")],
                "sections that state {:?}",
                string(step, "text")
            );
        }
        "expectSectionText" => {
            let states = stating(window, string(step, "text"));
            assert!(
                states.iter().any(|title| title == string(step, "section")),
                "only {states:?} state {:?}",
                string(step, "text")
            );
        }
        "expectSectionOmits" => {
            let own = string(step, "section");
            assert!(window.try_find(section(own)).is_some(), "{own} is hidden");
            assert!(
                !stating(window, string(step, "text"))
                    .iter()
                    .any(|title| title == own),
                "{own} repeats {:?}",
                string(step, "text")
            );
        }
        "followSectionLink" => {
            let target = string(step, "target");
            let text = format!("{} {target}.", string(step, "text"));
            let links = window
                .within(section(string(step, "section")))
                .find_all_by_label(&text);
            let id = format!(
                "{}:show",
                locate::id(links.first().expect("a section link"))
            );
            assert_eq!(
                window.find(id.clone()).label(),
                Some(format!("Show {target}").as_str())
            );
            use_control(window, &id, step, cx);
            // The scroll starts with the next frame.
            window.simulate_next_frame(cx);
            window.render_frame(cx);
            assert_eq!(
                window.find(section(target)).focused(),
                Some(true),
                "the link leaves the focus outside {target}"
            );
        }
        "expectSectionAtTop" => {
            window.render_frame(cx);
            let distance = window.find(section(string(step, "section"))).bounds().top()
                - window.find(BODY).bounds().top();
            assert!(
                f32::from(distance).abs() <= 16.,
                "{distance:?} from the top"
            );
        }
        "expectPreviousLogs" => {
            // A docked stream has the same toolbar.
            let pane = window.within("detail");
            assert_eq!(pane.find("log-previous").checked(), Some(true));
            // The mock returns this line only when the request asks for the previous run.
            let pane = gpui_kit::ElementId::Name("detail".into());
            assert!(
                window.elements().iter().any(|element| {
                    element.path().contains(&pane)
                        && element
                            .label()
                            .is_some_and(|label| label.contains("previous instance terminated"))
                }),
                "the panel shows no line of the previous run"
            );
        }
        _ => return false,
    }
    true
}
