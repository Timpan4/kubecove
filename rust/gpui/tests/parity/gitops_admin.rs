//! Argo CD and Flux administration (ADR 0054).
use super::*;
use gpui_kit::test::ElementSnapshot;

/// Elements whose own ID starts with `prefix`, from top to bottom.
fn starting(window: &gpui_kit::Window, prefix: &str) -> Vec<(String, ElementSnapshot)> {
    window
        .elements()
        .into_iter()
        .filter_map(|element| {
            let id = element.path().last()?.to_string();
            id.starts_with(prefix).then_some((id, element))
        })
        .collect()
}

fn labels(found: &[(String, ElementSnapshot)]) -> Vec<String> {
    found
        .iter()
        .map(|(_, element)| element.label().unwrap_or_default().to_owned())
        .collect()
}

/// The ID of the one `prefix` element with this label.
fn labeled(window: &gpui_kit::Window, prefix: &str, label: &str) -> String {
    let all = starting(window, prefix);
    let mut found: Vec<_> = all
        .iter()
        .filter(|(_, element)| element.label() == Some(label))
        .collect();
    assert_eq!(found.len(), 1, "one {prefix} {label:?}: {:?}", labels(&all));
    found.remove(0).0.clone()
}

/// The `<provider>:<group>` key of a cause, which its elements share.
fn cause(window: &gpui_kit::Window, provider: &str, label: &str) -> String {
    let id = labeled(window, &format!("gitops-admin-group:{provider}:"), label);
    id.trim_start_matches("gitops-admin-group:").to_owned()
}

fn label(window: &gpui_kit::Window, id: String) -> String {
    window.find(id).label().unwrap_or_default().to_owned()
}

fn click(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, id: &str) {
    reveal(window, "page", id, cx);
    window.click(id.to_owned(), cx);
    window.render_frame(cx);
}

/// `Kind namespace/name` of each listed object, in order.
fn consumers(window: &gpui_kit::Window, key: &str) -> Vec<String> {
    labels(&starting(window, &format!("gitops-admin-consumer:{key}:")))
        .iter()
        .map(|label| {
            let name = label.split(" · ").next().unwrap_or_default();
            name.trim_start_matches("Open ").to_owned()
        })
        .collect()
}

/// The ID and label of the row that a step names.
fn row(window: &gpui_kit::Window, step: &Value) -> (String, String) {
    let (section, name) = (string(step, "section"), string(step, "name"));
    let prefix = format!("gitops-admin-section:{}:", string(step, "provider"));
    let group = labeled(window, &prefix, section);
    let group = group.replacen("gitops-admin-section:", "gitops-admin-row:", 1);
    let rows = starting(window, &format!("{group}:"));
    let shown = labels(&rows);
    rows.iter()
        .zip(&shown)
        .find(|(_, label)| label.split(" · ").next() == Some(name))
        .map(|((id, _), label)| (id.clone(), label.clone()))
        .unwrap_or_else(|| panic!("no {name} in {section}: {shown:?}"))
}

const CREDENTIAL: &str = "Credential Secret";

/// The ID of the text field with this label.
fn field(label: &str) -> &'static str {
    match label {
        "Name" => "gitops-admin-name",
        "URL" | "API server URL" => "gitops-admin-address",
        "Description" => "gitops-admin-description",
        "Source repositories" => "gitops-admin-repositories",
        "Destinations" => "gitops-admin-destinations",
        _ => panic!("no form field {label}"),
    }
}

/// The section or row button that opens this form.
fn opener(window: &gpui_kit::Window, form: &str) -> String {
    let creates = starting(window, "gitops-admin-create:");
    let prefix = if labels(&creates).iter().any(|label| label == form) {
        "gitops-admin-create:"
    } else {
        "gitops-admin-edit:"
    };
    labeled(window, prefix, form)
}

fn expect_form(window: &gpui_kit::Window, step: &Value) {
    assert_eq!(
        window.find("gitops-admin-form").label(),
        Some(string(step, "form"))
    );
}

/// Replaces the text of a field. Enter starts each further line.
fn fill(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, id: &'static str, text: &str) {
    reveal(window, "page", id, cx);
    let mut lines = text.split('\n');
    replace_text(window, cx, id, lines.next().unwrap_or_default());
    for line in lines {
        window.press("enter", cx);
        window.input(line, cx);
    }
}

/// Confirms the Secret that `fillAdministrationForm` searched for, once the list is filtered. Also
/// checks the answer to a save and the focus after a cancelled form.
pub(super) fn finish(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) {
    if step["action"] == "fillAdministrationForm" && step["fields"].get(CREDENTIAL).is_some() {
        window.press("enter", cx);
    }
    if step["action"] == "downloadFluxAdministrationFile" {
        // The fixture refuses files that differ from the export.
        assert_eq!(
            label(window, "gitops-admin-saved".into()),
            "Saved to /picked/fleet."
        );
    }
    // The focus returns after the frame that drops the form.
    if step["action"] == "cancelAdministrationForm" {
        window.render_frame(cx);
        assert!(window.try_find("gitops-admin-form").is_none());
        let focused = kubecove_gpui::focused_control(window, cx).map(|id| id.to_string());
        assert_eq!(focused, Some(opener(window, string(step, "form"))));
    }
}

/// Applies a step that changes or counts what the fixture saw, before the window acts.
pub(super) fn prepare(backend: &Fixture, step: &Value) {
    if step["action"] == "configureGitOpsAdmin" {
        *backend.areas.gitops_admin.mode.lock().unwrap() = string(step, "mode").into();
    }
}

pub(super) fn act(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) -> bool {
    let provider = step["provider"].as_str().unwrap_or_default();
    match string(step, "action") {
        // `prepare` switched the fixture.
        "configureGitOpsAdmin" => click(window, cx, "gitops-admin-refresh"),
        "expectSharedFailure" => {
            window.render_frame(cx);
            let key = cause(window, provider, string(step, "cause"));
            let part = |part: &str| label(window, format!("gitops-admin-{part}:{key}"));
            assert_eq!(part("affected"), string(step, "affected"));
            assert_eq!(part("message"), string(step, "message"));
            if let Some(since) = step["since"].as_str() {
                assert_eq!(part("since"), since);
            }
            if let Some(hidden) = step["hidden"].as_str() {
                assert_eq!(part("hidden"), hidden);
            }
        }
        "expectNoSharedFailures" => {
            window.render_frame(cx);
            let region = format!("gitops-admin-failures:{provider}");
            assert!(window.try_find(region).is_none(), "{provider} has failures");
        }
        "toggleSharedFailure" => {
            window.render_frame(cx);
            let expanded = step["expanded"] == true;
            let key = cause(window, provider, string(step, "cause"));
            let id = format!("gitops-admin-toggle:{key}");
            assert_eq!(window.find(id.clone()).expanded(), Some(!expanded));
            click(window, cx, &id);
            let toggle = window.find(id);
            assert_eq!(toggle.expanded(), Some(expanded));
            let verb = if expanded { "Hide" } else { "Show" };
            let expected = format!("{verb} objects affected by {}", string(step, "cause"));
            assert_eq!(toggle.label(), Some(expected.as_str()));
        }
        "expectAffectedConsumers" => {
            window.render_frame(cx);
            let key = cause(window, provider, string(step, "cause"));
            assert_eq!(consumers(window, &key), strings(step, "consumers"));
        }
        "expectIndependentFailures" => {
            window.render_frame(cx);
            let key = cause(window, provider, "Independent failures");
            assert_eq!(consumers(window, &key), strings(step, "consumers"));
        }
        "openAffectedConsumer" => {
            window.render_frame(cx);
            let key = cause(window, provider, string(step, "cause"));
            let position = consumers(window, &key)
                .iter()
                .position(|name| name == string(step, "consumer"))
                .expect("the affected object is listed");
            click(
                window,
                cx,
                &format!("gitops-admin-consumer:{key}:{position}"),
            );
        }
        "expectAdministrationDenied" => {
            window.render_frame(cx);
            labeled(
                window,
                &format!("gitops-admin-denied:{provider}"),
                string(step, "reason"),
            );
            let panel = window.within(format!("gitops-admin-panel:{provider}"));
            for role in [gpui_kit::Role::Group, gpui_kit::Role::Button] {
                assert!(
                    panel.find_all_by_role(role).is_empty(),
                    "a denied administration has a {role:?}"
                );
            }
        }
        "expectAdministrationRow" => {
            window.render_frame(cx);
            let name = string(step, "name");
            let (_, label) = row(window, step);
            let parts: Vec<_> = label.split(" · ").collect();
            for fact in strings(step, "facts") {
                assert!(
                    parts.contains(&fact.as_str()),
                    "{name} lacks {fact}: {label}"
                );
            }
        }
        "expectAdministrationNotes" => {
            window.render_frame(cx);
            let (id, _) = row(window, step);
            let prefix = id.replacen("gitops-admin-row:", "gitops-admin-row-note:", 1);
            let notes = labels(&starting(window, &format!("{prefix}:")));
            assert_eq!(notes, strings(step, "notes"), "{}", string(step, "name"));
        }
        "expectNoAdministrationSection" => {
            window.render_frame(cx);
            let sections = starting(window, &format!("gitops-admin-section:{provider}:"));
            assert!(!labels(&sections).contains(&string(step, "section").to_owned()));
        }
        "reviewAdministration" => {
            window.render_frame(cx);
            let name = format!("{} {}", string(step, "label"), string(step, "name"));
            let prefix = if string(step, "label") == "Remove" {
                "gitops-admin-remove:"
            } else {
                "gitops-admin-edit:"
            };
            let id = labeled(window, prefix, &name);
            click(window, cx, &id);
        }
        "openAdministrationForm" => {
            window.render_frame(cx);
            let id = opener(window, string(step, "form"));
            click(window, cx, &id);
            expect_form(window, step);
        }
        "fillAdministrationForm" => {
            window.render_frame(cx);
            expect_form(window, step);
            let fields = step["fields"].as_object().expect("form fields");
            for (label, value) in fields {
                let value = value.as_str().unwrap();
                match label.as_str() {
                    // Last, because `finish` confirms the open picker.
                    CREDENTIAL => {}
                    "Type" => click(window, cx, &format!("gitops-admin-type:{value}")),
                    "Orphan monitoring" => {
                        click(window, cx, &format!("gitops-admin-orphans:{value}"));
                    }
                    label => fill(window, cx, field(label), value),
                }
            }
            if let Some(secret) = fields.get(CREDENTIAL) {
                reveal(window, "page", "gitops-admin-secret", cx);
                window.within("gitops-admin-secret").click("input", cx);
                window.input(secret.as_str().unwrap(), cx);
            }
        }
        "submitAdministrationForm" => {
            window.render_frame(cx);
            expect_form(window, step);
            if let Some(label) = step["enter"].as_str() {
                click(window, cx, field(label));
                window.press("enter", cx);
            } else {
                click(window, cx, "gitops-admin-form-review");
            }
        }
        "cancelAdministrationForm" => {
            window.render_frame(cx);
            expect_form(window, step);
            click(window, cx, "gitops-admin-form-cancel");
        }
        "expectAdministrationFormNote" => {
            window.render_frame(cx);
            expect_form(window, step);
            let text = string(step, "text");
            let notes = ["gitops-admin-form-note", "gitops-admin-secret-note"].map(|id| {
                window
                    .try_find(id)
                    .and_then(|note| note.label().map(str::to_owned))
            });
            assert!(notes.iter().flatten().any(|note| note == text), "{notes:?}");
        }
        "expectAdministrationFormError" => {
            window.render_frame(cx);
            expect_form(window, step);
            assert_eq!(
                label(window, "gitops-admin-form-error".into()),
                string(step, "text")
            );
            assert!(window.try_find("plan-dialog").is_none());
        }
        "expectNoAdministrationForm" => {
            window.render_frame(cx);
            assert!(window.try_find("gitops-admin-form").is_none());
        }
        "expectAdministrationReview" => {
            window.render_frame(cx);
            assert!(window.find("plan-dialog").visible());
            let (id, item) = starting(window, "plan-item:").remove(0);
            let id = id.trim_start_matches("plan-item:");
            let title = item.label().unwrap_or_default();
            assert!(title.ends_with(string(step, "object")), "{title}");
            assert_eq!(
                label(window, format!("plan-item-effect:{id}")),
                string(step, "effect")
            );
            let notes = labels(&starting(window, &format!("plan-item-note:{id}:")));
            for line in strings(step, "uses") {
                assert!(notes.contains(&line), "{line} is not in {notes:?}");
            }
        }
        "exportFluxAdministration" => {
            if let Some(version) = step["version"].as_str() {
                reveal(window, "page", "gitops-admin-flux-version", cx);
                replace_text(window, cx, "gitops-admin-flux-version", version);
            }
            let purpose = string(step, "purpose").to_lowercase();
            click(
                window,
                cx,
                &format!("gitops-admin-prepare:Prepare {purpose} files"),
            );
        }
        "expectFluxAdministrationExport" => {
            window.render_frame(cx);
            assert_eq!(
                label(window, "gitops-admin-repository".into()),
                string(step, "repository")
            );
            // An export without files has only steps, and nothing to save.
            let path = step["path"].as_str();
            let files = labels(&starting(window, "gitops-admin-file:"));
            assert_eq!(files, path.into_iter().collect::<Vec<_>>());
            let saves = window.try_find("gitops-admin-save-files").is_some();
            assert_eq!(saves, path.is_some());
            labeled(window, "gitops-admin-notice:", string(step, "notice"));
            if let Some(text) = step["step"].as_str() {
                labeled(window, "gitops-admin-step:", text);
            }
        }
        // The desktop saves every file at once, below a folder that the user picks.
        "downloadFluxAdministrationFile" => {
            window.render_frame(cx);
            let path = string(step, "path");
            labeled(window, "gitops-admin-file:", path);
            assert_eq!(path.rsplit('/').next(), Some(string(step, "name")));
            click(window, cx, "gitops-admin-save-files");
        }
        _ => return false,
    }
    true
}
