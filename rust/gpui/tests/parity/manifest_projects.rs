//! Offline manifest projects and Kustomize rendering (ADR 0047).
use super::*;
use gpui_kit::test::TestEventExt;

const PAGE: &str = "page";
const DETAIL: &str = "detail-body";

/// The IDs of the elements that start with `prefix`, in the order they render.
fn ids(window: &gpui_kit::Window, prefix: &str) -> Vec<String> {
    // `elements` lists them from top to bottom.
    window
        .elements()
        .iter()
        .filter_map(|element| Some(element.path().last()?.to_string()))
        .filter(|id| id.starts_with(prefix))
        .collect()
}

fn label(window: &gpui_kit::Window, id: &str) -> String {
    window
        .try_find(id.to_owned())
        .unwrap_or_else(|| panic!("{id} does not show"))
        .label()
        .unwrap_or_default()
        .to_owned()
}

fn labels(window: &gpui_kit::Window, prefix: &str) -> Vec<String> {
    let ids = ids(window, prefix);
    ids.iter().map(|id| label(window, id)).collect()
}

/// The first element with one of the prefixes and this label.
fn labeled(window: &gpui_kit::Window, prefixes: &[&str], expected: &str) -> String {
    prefixes
        .iter()
        .flat_map(|prefix| ids(window, prefix))
        .find(|id| label(window, id) == expected)
        .unwrap_or_else(|| panic!("no {prefixes:?} is named {expected:?}"))
}

fn click(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, area: &str, id: &str) {
    reveal(window, area, id, cx);
    window.click(id.to_owned(), cx);
    window.render_frame(cx);
}

fn place(step: &Value) -> String {
    format!("{}:{}", string(step, "path"), number(step, "line"))
}

/// Opens a picker and presses the option with `path` in it. The plain manifests have no path.
fn choose(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, picker: &str, path: &str) {
    click(window, cx, PAGE, picker);
    let options = window.find_all_by_role(gpui_kit::Role::ListItem);
    let option = options
        .iter()
        .find(|option| {
            let title = option.label().unwrap_or_default();
            if path.is_empty() {
                title == "Manifests"
            } else {
                title.contains(path)
            }
        })
        .unwrap_or_else(|| panic!("{picker} has no option {path:?}"));
    // The rows of the list have only their index as an ID.
    let position = option.bounds().center();
    window.pointer_down(position, gpui_kit::MouseButton::Left, cx);
    window.pointer_up(position, gpui_kit::MouseButton::Left, cx);
}

fn open_file(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, path: &str) {
    click(window, cx, PAGE, &format!("manifest-file:{path}"));
}

fn editor_text(window: &gpui_kit::Window, path: &str) -> String {
    let editor = window.find_by_label(&format!("Source of {path}"));
    editor.value().unwrap_or_default().to_owned()
}

/// Whether a control can be pressed.
fn expect_control(window: &gpui_kit::Window, id: &str, step: &Value) {
    let enabled = step["enabled"].as_bool().expect("enabled");
    // AccessKit sets the disabled flag only on disabled controls.
    let disabled = window.find(id.to_owned()).disabled();
    assert_eq!(disabled, (!enabled).then_some(true), "{id}");
}

fn route(step: &Value) -> &'static str {
    match string(step, "route") {
        "Edit local draft" => "manifest-route:localDraft",
        "Open source" => "manifest-route:owningSource",
        "Change live object" => "manifest-route:liveChange",
        other => panic!("unknown route {other}"),
    }
}

/// Applies a step that changes or counts what the fixture saw, before the window acts.
pub(super) fn prepare(backend: &Fixture, step: &Value) {
    let fixture = &backend.areas.manifest_projects;
    match string(step, "action") {
        "configureManifestProjects" => fixture.configure(string(step, "state")),
        "changeManifestFile" => fixture.change(string(step, "path"), string(step, "text")),
        "loseManifestFile" => fixture.lose(string(step, "path")),
        _ => {}
    }
}

pub(super) fn act(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) -> bool {
    let action = string(step, "action");
    if !action.contains("Manifest") {
        return false;
    }
    window.render_frame(cx);
    act_on_project(window, cx, action, step)
        || act_on_files(window, cx, action, step)
        || act_on_cluster(window, cx, action, step)
}

/// The steps that need no cluster.
fn act_on_project(
    window: &mut gpui_kit::Window,
    cx: &mut gpui_kit::App,
    action: &str,
    step: &Value,
) -> bool {
    match action {
        // `prepare` handles this.
        "configureManifestProjects" => {}
        "openManifestProject" => click(window, cx, PAGE, "manifests-open-folder"),
        "closeManifestProject" => {
            click(window, cx, PAGE, "manifests-close");
            if step["discard"] == true {
                click(window, cx, PAGE, "manifest-discard");
            }
            assert!(window.try_find("manifests-empty").is_some());
        }
        "selectManifestEntry" => choose(window, cx, "manifest-entry", string(step, "path")),
        "expectManifestObjects" => {
            assert_eq!(
                label(window, "manifest-offline"),
                "Offline preview. The cluster has not checked these objects."
            );
            let shown = labels(window, "manifest-object:");
            assert_eq!(shown, strings(step, "objects"));
        }
        "expectManifestDiagnostic" => {
            let prefix = format!("manifest-diagnostic:{}:", string(step, "code"));
            let place = place(step);
            let shown = ids(window, &prefix)
                .into_iter()
                .any(|id| window.find(id).description() == Some(place.as_str()));
            assert!(shown, "no {prefix} at {place}");
        }
        "checkManifestSchemas" => click(window, cx, PAGE, "manifest-schemas"),
        "expectManifestSchemas" => {
            let shown = label(window, "manifest-schema-state");
            assert!(shown.contains(string(step, "text")), "{shown}");
        }
        "openManifestOrigin" => {
            let buttons = ["manifest-diagnostic:", "manifest-origin:"];
            let id = labeled(window, &buttons, &place(step));
            click(window, cx, PAGE, &id);
        }
        "expectManifestSource" => {
            assert_eq!(label(window, "manifest-source-path"), place(step));
            // The text is there, and not hidden behind "Show values and edit".
            assert!(!editor_text(window, string(step, "path")).is_empty());
        }
        "expectManifestReaders" => {
            open_file(window, cx, string(step, "path"));
            let expected: Vec<_> = strings(step, "readers")
                .iter()
                .map(|reader| format!("Read by: {reader}"))
                .collect();
            assert_eq!(labels(window, "manifest-reader:"), expected);
        }
        "editManifestSource" => {
            open_file(window, cx, string(step, "path"));
            click(window, cx, PAGE, "manifest-editor");
            window.press("secondary-a", cx);
            window.input(string(step, "text"), cx);
        }
        "expectManifestDraft" => {
            let path = string(step, "path");
            assert_eq!(editor_text(window, path), string(step, "text"));
            let row = window.find(format!("manifest-file:{path}"));
            let about = row.description().unwrap_or_default();
            assert!(about.starts_with("Changed"), "{path}: {about:?}");
        }
        "previewManifestDraft" => click(window, cx, PAGE, "manifest-draft-preview"),
        // `finish` presses Compare once the picker has the choice.
        "compareManifestEntry" => {
            choose(window, cx, "manifest-compare-with", string(step, "path"));
        }
        "expectManifestComparison" => {
            let expected = strings(step, "rows");
            let values = expected
                .first()
                .is_some_and(|row| row.contains('→') || row.contains("hidden"));
            let prefix = if values {
                "manifest-value:"
            } else {
                "manifest-change:"
            };
            assert_eq!(labels(window, prefix), expected);
        }
        "expectManifestPlan" => {
            expect_control(window, "manifest-review", step);
            if let Some(reason) = step["reason"].as_str() {
                let shown = label(window, "manifest-review-note");
                assert!(shown.contains(reason), "{shown}");
            }
        }
        _ => return false,
    }
    true
}

/// The steps about local text and the files on disk.
fn act_on_files(
    window: &mut gpui_kit::Window,
    cx: &mut gpui_kit::App,
    action: &str,
    step: &Value,
) -> bool {
    match action {
        // `prepare` handles these.
        "changeManifestFile" | "loseManifestFile" => {}
        "openManifestFile" => open_file(window, cx, string(step, "path")),
        "expectManifestText" => {
            let path = string(step, "path");
            assert_eq!(label(window, "manifest-source-path"), path);
            let editable = step["editable"].as_bool().expect("editable");
            let hidden = window.try_find("manifest-source-hidden").is_some();
            assert_eq!(hidden, !editable, "{path}");
            let shown = if editable {
                editor_text(window, path)
            } else {
                label(window, "manifest-source-lines")
            };
            let text = string(step, "text");
            let found = shown.lines().any(|line| line.trim() == text);
            assert!(found, "no line {text:?}");
            if let Some(without) = step["without"].as_str() {
                assert!(!shown.contains(without), "{path} shows {without}");
            }
        }
        "showManifestValues" => click(window, cx, PAGE, "manifest-source-reveal"),
        "reloadManifestFiles" => click(window, cx, PAGE, "manifests-reload"),
        "expectManifestFilesNotice" => {
            let id = format!("manifest-files-{}", string(step, "state"));
            let shown = label(window, &id);
            if let Some(path) = step["path"].as_str() {
                assert!(shown.contains(path), "{shown}");
            }
            if step["state"] == "failed" {
                assert!(
                    shown.contains("Showing the last readable preview."),
                    "{shown}"
                );
                assert!(shown.contains("Reload files"), "{shown}");
            }
        }
        _ => return false,
    }
    true
}

/// The steps that need a cluster: the comparison, the Plan and the owner of a live object.
fn act_on_cluster(
    window: &mut gpui_kit::Window,
    cx: &mut gpui_kit::App,
    action: &str,
    step: &Value,
) -> bool {
    match action {
        "compareManifestWithCluster" => {
            let (kind, name) = (string(step, "kind"), string(step, "name"));
            let id = ids(window, "manifest-live:")
                .into_iter()
                .find(|id| id.contains(&format!(":{kind}:")) && id.ends_with(&format!(":{name}")))
                .unwrap_or_else(|| panic!("no rendered {kind} {name}"));
            click(window, cx, PAGE, &id);
        }
        "expectManifestPart" => {
            let part = string(step, "part").to_lowercase();
            let state = string(step, "state");
            let id = format!("manifest-part:{part}:{state}");
            let Some(shown) = window.try_find(id.clone()) else {
                let parts = ids(window, "manifest-part:");
                panic!("no {id} among {parts:?}");
            };
            if let Some(reason) = step["reason"].as_str() {
                assert_eq!(shown.description(), Some(reason));
            }
            let yaml = window.try_find(format!("manifest-part-yaml:{part}"));
            assert_eq!(yaml.is_some(), state == "available", "{part} YAML");
        }
        "expectManifestVerdict" => {
            let shown = label(window, "manifest-cluster-verdict");
            assert_eq!(shown, string(step, "text"));
        }
        "reviewManifestPlan" => click(window, cx, PAGE, "manifest-review"),
        "expectManifestPlanReview" => {
            assert_eq!(label(window, "plan-dialog"), "Review manifests");
        }
        "expectNoManifestPlanReview" => {
            assert!(window.try_find("plan-dialog").is_none(), "a review is open");
        }
        "openManifestOwner" => click(window, cx, DETAIL, "manifest-owner-find"),
        "closeManifestOwner" => click(window, cx, DETAIL, "manifest-owner-close"),
        "expectManifestOwner" => {
            let id = format!("manifest-owner:{}", string(step, "decision"));
            assert!(window.try_find(id.clone()).is_some(), "{id} does not show");
            let candidates = ids(window, "manifest-owner-candidate:");
            assert_eq!(candidates.len() as u64, number(step, "count"));
        }
        "expectManifestCandidate" => {
            let id = labeled(window, &["manifest-owner-candidate:"], string(step, "name"));
            let evidence = window.find(id).description().unwrap_or_default().to_owned();
            assert!(!evidence.is_empty(), "a candidate without evidence");
        }
        "expectManifestRoute" => {
            expect_control(window, route(step), step);
            if let Some(reason) = step["reason"].as_str() {
                assert_eq!(window.find(route(step)).description(), Some(reason));
            }
        }
        "openManifestRoute" => click(window, cx, DETAIL, route(step)),
        _ => return false,
    }
    true
}

/// The input that has to wait until the picker took its choice.
pub(super) fn finish(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, step: &Value) {
    if step["action"] == "compareManifestEntry" {
        click(window, cx, PAGE, "manifest-compare");
    }
}
