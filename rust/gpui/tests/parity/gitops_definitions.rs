//! Drafts and reviewed changes of Argo CD and Flux definitions (ADR 0051).
use super::*;
use gpui_kit::test::ElementSnapshot;

const DIALOG: &str = "definition-dialog";
const SCROLL: &str = "definition-scroll";
const SERVER: &str = "definition-use-server";

/// Applies a step that changes or counts what the fixture saw, before the window acts.
pub(super) fn prepare(backend: &Fixture, step: &Value) {
    let definitions = &backend.areas.gitops_definitions;
    match string(step, "action") {
        "configureGitopsDefinitions" => definitions.configure(string(step, "state")),
        "expectDefinitionWrites" => assert_eq!(definitions.writes(), number(step, "count")),
        _ => {}
    }
}

/// The elements whose ID is `prefix` and an index, in that order.
fn numbered(window: &gpui_kit::Window, prefix: &str) -> Vec<ElementSnapshot> {
    let mut found: Vec<_> = window
        .elements()
        .into_iter()
        .filter_map(|element| {
            let id = locate::id(&element).to_string();
            let index: usize = id.strip_prefix(prefix)?.parse().ok()?;
            Some((index, element))
        })
        .collect();
    found.sort_by_key(|(index, _)| *index);
    found.into_iter().map(|(_, element)| element).collect()
}

/// The title and state of each object in the shared Plan view, in the order they render.
fn plan_items(window: &gpui_kit::Window) -> Vec<(String, String)> {
    window
        .elements()
        .iter()
        .filter_map(|element| {
            let id = locate::id(element).to_string();
            let state = id.strip_prefix("plan-item:")?;
            let state = window.find(format!("plan-item-state:{state}"));
            let text = |element: &ElementSnapshot| element.label().unwrap_or_default().to_owned();
            Some((text(element), text(&state)))
        })
        .collect()
}

fn assert_label(window: &gpui_kit::Window, id: &'static str, expected: &str) {
    let element = window
        .try_find(id)
        .unwrap_or_else(|| panic!("{id} does not show, expected {expected:?}"));
    assert_eq!(element.label(), Some(expected), "{id}");
}

fn flag(step: &Value, name: &str) -> bool {
    step[name].as_bool().expect("a boolean")
}

/// The ID of the input that a labeled editor is in. The editor itself is `input-state` in each.
fn field_id(editor: &ElementSnapshot) -> String {
    let mut ids = editor.path().iter().rev().map(ToString::to_string);
    ids.find(|id| id.starts_with("definition-field:"))
        .expect("the editor is in a field")
}

/// Whether "Use the connected Argo CD server" is on. `None` when no server is offered.
fn server(window: &gpui_kit::Window) -> Option<bool> {
    let choice = window.try_find(SERVER)?;
    Some(choice.description() == Some("checked"))
}

fn yaml(window: &mut gpui_kit::Window) -> String {
    let editor = window.within(DIALOG).find_by_label("Definition YAML");
    editor.value().expect("the editor has a value").to_owned()
}

/// Replaces the text of the control that was just clicked.
fn type_over(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, text: &str) {
    window.press("secondary-a", cx);
    window.input(text, cx);
    window.render_frame(cx);
}

fn edit(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) {
    locate::click_label(window, SCROLL, string(step, "file"), cx);
    window.render_frame(cx);
    let before = yaml(window);
    let from = string(step, "from");
    assert!(before.contains(from), "{step} is not in\n{before}");
    let after = before.replacen(from, string(step, "to"), 1);
    locate::click_in(window, SCROLL, "definition-yaml".into(), cx);
    type_over(window, cx, &after);
    assert_eq!(yaml(window), after);
}

fn expect_field(window: &mut gpui_kit::Window, step: &Value) {
    let field = window.within(DIALOG).find_by_label(string(step, "label"));
    assert_eq!(field.value(), Some(string(step, "value")), "{step}");
    let issue = field_id(&field).replacen("definition-field:", "definition-field-issue:", 1);
    let said = window.try_find(issue);
    assert_eq!(
        said.as_ref().and_then(|issue| issue.label()),
        step["error"].as_str(),
        "{step}"
    );
}

fn expect_difference(window: &gpui_kit::Window, step: &Value) {
    let title = format!("Difference for {}", string(step, "object"));
    let index = numbered(window, "definition-difference:")
        .iter()
        .enumerate()
        .position(|(index, element)| {
            let basis = window.find(format!("definition-difference-basis:{index}"));
            element.label() == Some(title.as_str()) && basis.label() == Some(string(step, "basis"))
        })
        .unwrap_or_else(|| panic!("no difference for {step}"));
    let part = |part: &str| window.try_find(format!("definition-difference-{part}:{index}"));
    if let Some(reason) = step["withheld"].as_str() {
        let withheld = part("withheld").expect("the difference is withheld");
        assert_eq!(withheld.label(), Some(reason));
        assert!(part("patch").is_none(), "{step} shows a patch");
    }
    if step["lines"].is_array() {
        let patch = part("patch").expect("the difference has a patch");
        let text = patch.description().unwrap_or_default();
        for expected in strings(step, "lines") {
            // Each line starts with its diff marker.
            let shown = text.lines().any(|line| line.get(1..) == Some(&*expected));
            assert!(shown, "{expected:?} is not in\n{text}");
        }
    }
}

fn expect_drafts(window: &gpui_kit::Window, step: &Value) {
    let drafts: Vec<_> = numbered(window, "definition-draft-title:")
        .iter()
        .map(|title| title.label().unwrap_or_default().to_owned())
        .collect();
    assert_eq!(drafts, strings(step, "drafts"));
    let empty = window.try_find("gitops-definitions-empty").is_some();
    assert_eq!(empty, drafts.is_empty());
}

pub(super) fn act(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) -> bool {
    let action = string(step, "action");
    if !action.contains("Definition") {
        return false;
    }
    window.render_frame(cx);
    match action {
        // `finish` picks the template, which is read when the dialog opens.
        "startDefinitionDraft" => window.click("new-definition", cx),
        "openDefinition" => {
            reveal(window, "detail-body", "edit-definition", cx);
            window.click("edit-definition", cx);
        }
        "closeDefinition" => window.click("definition-close", cx),
        "startDefinitionFromPage" => {
            let template = string(step, "template");
            let button = window
                .within("definition-templates")
                .find_by_label(template);
            window.click(locate::id(&button), cx);
        }
        "expectDefinitionDrafts" => expect_drafts(window, step),
        "openDefinitionDraft" | "discardDefinitionDraft" => {
            let verb = if action == "openDefinitionDraft" {
                "Open"
            } else {
                "Discard"
            };
            let label = format!("{verb} draft {}", string(step, "draft"));
            let button = window.within("definition-draft-list").find_by_label(&label);
            window.click(locate::id(&button), cx);
        }
        "setDefinitionField" => {
            let label = string(step, "label");
            let field = field_id(&window.within(SCROLL).find_by_label(label));
            locate::click_in(window, SCROLL, field.into(), cx);
            type_over(window, cx, string(step, "value"));
        }
        "expectDefinitionField" => expect_field(window, step),
        "expectDefinitionYaml" => {
            let text = yaml(window);
            let line = string(step, "line");
            assert!(text.lines().any(|found| found == line), "{line}\n{text}");
        }
        "expectNoDefinitionPreview" => {
            for id in [
                "definition-preview",
                "definition-review",
                "definition-export",
            ] {
                assert!(window.try_find(id).is_none(), "{id} shows");
            }
        }
        "expectDefinitionRoute" => {
            assert_label(window, "definition-route", "Where to change it");
            assert_label(window, "definition-route-message", string(step, "text"));
            assert!(window.try_find("definition-review").is_none());
        }
        "openDefinitionParent" => {
            let label = format!("Open {}", string(step, "object"));
            assert_label(window, "definition-open-parent", &label);
            locate::click_in(window, SCROLL, "definition-open-parent".into(), cx);
        }
        "editDefinition" => edit(window, cx, step),
        "setDefinitionServer" => {
            if server(window) != Some(flag(step, "on")) {
                locate::click_in(window, SCROLL, SERVER.into(), cx);
            }
        }
        "expectDefinitionServer" => {
            let expected = flag(step, "offered").then(|| flag(step, "on"));
            assert_eq!(server(window), expected, "{step}");
        }
        "previewDefinition" => window.click("definition-preview-button", cx),
        "expectDefinitionPreview" => {
            assert_label(window, "definition-preview-status", string(step, "status"));
            let context = format!("Context: {}", string(step, "context"));
            assert_label(window, "definition-preview-context", &context);
        }
        "expectDefinitionSection" => {
            let prefix = format!("definition-line:{}:", string(step, "section"));
            let lines: Vec<_> = numbered(window, &prefix)
                .iter()
                .map(|line| line.label().unwrap_or_default().to_owned())
                .collect();
            assert_eq!(lines, strings(step, "lines"), "{}", step["section"]);
        }
        "expectDefinitionDifference" => expect_difference(window, step),
        "expectDefinitionExportOnly" => {
            assert_label(window, "definition-blocked", string(step, "reason"));
            assert_eq!(window.find("definition-review").disabled(), Some(true));
            assert_ne!(window.find("definition-export").disabled(), Some(true));
        }
        "exportDefinition" => window.click("definition-export", cx),
        "chooseDefinitionRetirement" => {
            window.click("definition-retire", cx);
            window.render_frame(cx);
            locate::click_label(window, SCROLL, string(step, "mode"), cx);
        }
        "reviewDefinition" => window.click("definition-review", cx),
        "expectDefinitionReview" => {
            let items: Vec<_> = plan_items(window)
                .into_iter()
                .map(|(title, _)| title.replacen(' ', ": ", 1))
                .collect();
            assert_eq!(items, strings(step, "items"));
            if step["notices"].is_array() {
                let notices: Vec<_> = numbered(window, "plan-warning:")
                    .iter()
                    .map(|line| line.label().unwrap_or_default().to_owned())
                    .collect();
                assert_eq!(notices, strings(step, "notices"));
            }
        }
        "expectDefinitionError" => assert_label(window, "plan-error", string(step, "text")),
        "startDefinitionPlan" => {
            // Pressed twice, because a second press must not start it again.
            window.click("plan-confirm", cx);
            window.click("plan-confirm", cx);
        }
        "expectDefinitionRun" => {
            assert_label(window, "plan-status", string(step, "status"));
            let items: Vec<_> = plan_items(window)
                .into_iter()
                .map(|(title, state)| {
                    let (_, object) = title.split_once(' ').expect("operation and object");
                    format!("{state}: {object}")
                })
                .collect();
            assert_eq!(items, strings(step, "items"));
        }
        // The fixture already answered these.
        "configureGitopsDefinitions" | "expectDefinitionWrites" => {}
        _ => return false,
    }
    true
}

/// Checks and clicks that need what `act` started to be read first.
pub(super) fn finish(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) {
    match string(step, "action") {
        "startDefinitionDraft" => {
            window.render_frame(cx);
            let template = window
                .within(DIALOG)
                .find_by_label(string(step, "template"));
            window.click(locate::id(&template), cx);
        }
        "closeDefinition" => {
            window.render_frame(cx);
            assert!(window.try_find(DIALOG).is_none());
        }
        "exportDefinition" => {
            window.render_frame(cx);
            let text = format!("Exported {}", strings(step, "files").join(", "));
            assert_label(window, "definition-exported", &text);
        }
        _ => {}
    }
}
