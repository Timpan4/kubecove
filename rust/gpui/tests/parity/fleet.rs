//! Fleet comparison, API compatibility and certificate expiry (ADR 0055).
use super::*;
use gpui_kit::test::ElementSnapshot;
use gpui_kit::{ElementId, Role};

/// Applies a step that changes or counts what the fixture saw, before the window acts.
pub(super) fn prepare(backend: &Fixture, step: &Value) {
    if step["action"] == "configureFleet" {
        backend.areas.fleet.configure(string(step, "state"));
    }
}

fn press(window: &mut gpui_kit::Window, id: &str, cx: &mut gpui_kit::App) {
    reveal(window, "page", id, cx);
    window.click(id.to_owned(), cx);
    window.render_frame(cx);
}

/// The elements whose ID starts with `prefix`, in reading order, with the rest of the ID.
fn starting(elements: Vec<ElementSnapshot>, prefix: &str) -> Vec<(String, ElementSnapshot)> {
    elements
        .into_iter()
        .filter_map(|element| {
            let ElementId::Name(id) = locate::id(&element) else {
                return None;
            };
            let rest = id.strip_prefix(prefix)?.to_owned();
            Some((rest, element))
        })
        .collect()
}

fn labels(window: &gpui_kit::Window, prefix: &str) -> Vec<String> {
    starting(window.elements(), prefix)
        .iter()
        .map(|(_, element)| element.label().unwrap_or_default().to_owned())
        .collect()
}

fn contexts(elements: Vec<ElementSnapshot>) -> Vec<String> {
    starting(elements, "fleet-context:")
        .into_iter()
        .map(|(context, _)| context)
        .collect()
}

/// Each fact reads `Label: value`.
fn expect_facts(window: &gpui_kit::Window, prefix: &str, facts: &[String]) {
    let shown = labels(window, prefix);
    for fact in facts {
        assert!(shown.contains(fact), "missing {fact:?} in {shown:?}");
    }
}

/// `Deployment payments/api on mock-dev`.
fn object(step: &Value) -> String {
    let namespace = step["namespace"]
        .as_str()
        .map(|namespace| format!("{namespace}/"))
        .unwrap_or_default();
    format!(
        "{} {namespace}{} on {}",
        string(step, "kind"),
        string(step, "name"),
        string(step, "context")
    )
}

/// The rows of a list that open the step's object, as `(ID, label)`.
fn rows(window: &gpui_kit::Window, prefix: &str, step: &Value) -> Vec<(String, String)> {
    let start = format!("Open {} · ", object(step));
    starting(window.elements(), prefix)
        .into_iter()
        .filter_map(|(rest, element)| {
            let label = element.label()?.to_owned();
            label
                .starts_with(&start)
                .then(|| (format!("{prefix}{rest}"), label))
        })
        .collect()
}

fn expect_row(window: &gpui_kit::Window, prefix: &str, step: &Value) {
    let rows = rows(window, prefix, step);
    let facts = strings(step, "facts");
    let found = rows.iter().any(|(_, label)| {
        let parts: Vec<_> = label.split(" · ").collect();
        facts.iter().all(|fact| parts.contains(&fact.as_str()))
    });
    assert!(found, "{} shows {rows:?}, not {facts:?}", object(step));
}

fn choose(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, select: &str, option: &str) {
    press(window, select, cx);
    // The menu takes its place from the frame before.
    window.render_frame(cx);
    let row = window
        .find_all_by_role(Role::ListItem)
        .into_iter()
        .filter(|row| row.label() == Some(option))
        .find_map(|row| {
            let id = locate::id(&row);
            matches!(&id, ElementId::Name(name) if name.starts_with("list-item-")).then_some(id)
        })
        .unwrap_or_else(|| panic!("{select} has no option {option}"));
    window.click(row, cx);
}

fn expect_group(window: &mut gpui_kit::Window, step: &Value) {
    let expected = strings(step, "contexts");
    let heading = format!("{} {}", string(step, "label"), expected.len());
    let (key, _) = starting(window.elements(), "fleet-group:")
        .into_iter()
        .find(|(_, element)| element.label() == Some(heading.as_str()))
        .unwrap_or_else(|| panic!("no group {heading}"));
    let list = format!("fleet-group-list:{key}");
    assert_eq!(
        window.find(list.clone()).label(),
        Some(string(step, "label"))
    );
    assert_eq!(contexts(window.within(list).elements()), expected);
}

fn expect_read_only(window: &mut gpui_kit::Window) {
    const OPERATIONS: [&str; 9] = [
        "Apply",
        "Delete",
        "Restart",
        "Scale",
        "Sync",
        "Reconcile",
        "Drain",
        "Cordon",
        "Review",
    ];
    for element in window.within("page").elements() {
        assert_ne!(element.role(), Some(Role::CheckBox), "rows can be selected");
        let word = element.label().and_then(|label| label.split(' ').next());
        assert!(
            element.role() != Some(Role::Button)
                || !word.is_some_and(|word| OPERATIONS.contains(&word)),
            "the page offers {:?}",
            element.label()
        );
    }
}

fn set_labels(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) {
    let context = string(step, "context");
    press(window, &format!("fleet-labels:{context}"), cx);
    assert_eq!(
        window.find("fleet-dialog").label(),
        Some(format!("Labels of {context}").as_str())
    );
    for (key, id) in [
        ("environment", "fleet-label-environment"),
        ("team", "fleet-label-team"),
    ] {
        if let Some(text) = step[key].as_str() {
            replace_text(window, cx, id, text);
        }
    }
    window.click("fleet-label-save", cx);
    window.render_frame(cx);
    assert!(
        window.try_find("fleet-dialog").is_none(),
        "labels not saved"
    );
}

fn expect_api(window: &gpui_kit::Window, step: &Value) {
    let context = string(step, "context");
    let api = string(step, "api");
    let key = format!("{context}:{api}");
    assert_eq!(
        window.find(format!("fleet-api:{key}")).label(),
        Some(format!("{api} on {context}").as_str())
    );
    expect_facts(
        window,
        &format!("fleet-api-fact:{key}:"),
        &strings(step, "facts"),
    );
    assert_eq!(
        labels(window, &format!("fleet-evidence-line:{key}:")),
        strings(step, "evidence")
    );
}

pub(super) fn act(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) -> bool {
    window.render_frame(cx);
    match string(step, "action") {
        // `prepare` scripts the fixture.
        "configureFleet" => {}
        "openFleet" => {
            press(window, "compare-contexts", cx);
            assert_eq!(window.find("area-title").label(), Some("Fleet"));
        }
        "leaveFleet" => {
            press(window, "area-back", cx);
            assert!(window.try_find("area-title").is_none());
        }
        "refreshFleet" => press(window, "fleet-refresh", cx),
        "expectFleetHeadline" => assert_eq!(
            window.find("fleet-headline").label(),
            Some(string(step, "text"))
        ),
        "expectFleetContext" => {
            let prefix = format!("fleet-fact:{}:", string(step, "context"));
            expect_facts(window, &prefix, &strings(step, "facts"));
        }
        "expectFleetContextState" => {
            let context = string(step, "context");
            assert_eq!(
                window
                    .find(format!("fleet-context-state:{context}"))
                    .label(),
                Some(string(step, "text"))
            );
            let counts = labels(window, &format!("fleet-fact:{context}:"));
            assert!(
                counts.is_empty(),
                "{context} has no report and shows {counts:?}"
            );
        }
        "expectFleetGaps" => {
            let prefix = format!("fleet-gaps:{}:", string(step, "context"));
            assert_eq!(labels(window, &prefix), strings(step, "gaps"));
        }
        "setFleetLabels" => set_labels(window, cx, step),
        "groupFleet" => {
            let id = format!("fleet-group-by:{}", string(step, "by"));
            press(window, &id, cx);
            assert_eq!(window.find(id).selected(), Some(true));
        }
        "expectFleetGroup" => expect_group(window, step),
        "filterFleet" => choose(window, cx, "fleet-show-group", string(step, "group")),
        "expectFleetContexts" => {
            assert_eq!(contexts(window.elements()), strings(step, "contexts"));
        }
        "expectFleetReadOnly" => expect_read_only(window),
        "chooseFleetBaseline" => choose(window, cx, "fleet-baseline", string(step, "context")),
        "expectFleetComparison" => {
            let prefix = format!("fleet-difference:{}:", string(step, "context"));
            assert_eq!(labels(window, &prefix), strings(step, "lines"));
        }
        "expectFleetFindingCount" => assert_eq!(
            window.find("fleet-heading:Findings").label(),
            Some(format!("Findings {}", number(step, "count")).as_str())
        ),
        "expectFleetFindingsIncomplete" => {
            for (id, text) in [
                ("fleet-heading:Findings", "Findings"),
                ("fleet-findings-note:0", string(step, "note")),
                ("fleet-findings-empty", "No findings in what was read."),
            ] {
                assert_eq!(window.find(id).label(), Some(text));
            }
        }
        "expectFleetFinding" => expect_row(window, "fleet-finding:", step),
        "openFleetFinding" => {
            let (id, _) = rows(window, "fleet-finding:", step).swap_remove(0);
            press(window, &id, cx);
        }
        "readFleetTlsSecrets" => {
            press(window, "fleet-read-tls", cx);
            assert_eq!(
                window.find("fleet-dialog").label(),
                Some("Read TLS Secrets?")
            );
            window.click("fleet-tls-confirm", cx);
        }
        "expectFleetCertificate" => expect_row(window, "fleet-certificate:", step),
        "checkFleetApis" => {
            reveal(window, "page", "fleet-target-version", cx);
            let version = step["version"].as_str().unwrap_or_default();
            replace_text(window, cx, "fleet-target-version", version);
            press(window, "fleet-check-apis", cx);
        }
        "expectFleetApiSummary" => assert_eq!(
            window
                .find(format!("fleet-api-summary:{}", string(step, "context")))
                .label(),
            Some(string(step, "text"))
        ),
        "expectFleetApi" => expect_api(window, step),
        "openFleetEvidence" => {
            let prefix = format!(
                "fleet-evidence-open:{}:{}:",
                string(step, "context"),
                string(step, "api")
            );
            let label = format!("Open {}", object(step));
            let (index, _) = starting(window.elements(), &prefix)
                .into_iter()
                .find(|(_, element)| element.label() == Some(label.as_str()))
                .unwrap_or_else(|| panic!("no evidence {label}"));
            press(window, &format!("{prefix}{index}"), cx);
        }
        _ => return false,
    }
    true
}
