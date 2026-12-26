//! Compares renders with the output of real kustomize.
//!
//! Every `testdata/<case>/expected.yaml` was written by kustomize v5.8.1, the version inside
//! kubectl v1.37.2, with `kubectl kustomize testdata/<case>/<entry>`. Write a new case the same
//! way and never by hand. `follows_kubectl_where_kustomize_leaves_directives` has no golden,
//! because `KubeCove` differs from kustomize there.

use super::super::project::{ProjectFiles, Rendered};
use super::resource::Resource;
use super::yaml::parse_documents;
use super::{Budget, render};
use crate::commands::helpers::YamlBudget;
use crate::models::{
    ManifestDiagnosticCode as Code, ManifestDiagnosticSeverity as Severity, PlanInputFile,
    PlanItemOrigin,
};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};

const EXPECTED: &str = "expected.yaml";

fn case_directory(case: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src/commands/manifest_projects/kustomize/testdata")
        .join(case)
}

fn collect(directory: &Path, prefix: &str, files: &mut Vec<PlanInputFile>) {
    for entry in fs::read_dir(directory).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().into_string().unwrap();
        let path = format!("{prefix}{name}");
        if entry.file_type().unwrap().is_dir() {
            collect(&entry.path(), &format!("{path}/"), files);
        } else if path != EXPECTED {
            files.push(PlanInputFile {
                path,
                content: read(&entry.path()),
            });
        }
    }
}

/// A Windows checkout can have other line endings, and those would change the hashes.
fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap().replace("\r\n", "\n")
}

fn render_case(case: &str, entry: &str) -> Rendered {
    let mut files = Vec::new();
    collect(&case_directory(case), "", &mut files);
    render(
        &ProjectFiles::new(files).unwrap(),
        entry,
        &mut Budget::default(),
    )
}

/// The objects kustomize wrote, with the Secret values withheld like in a render.
fn expected(case: &str) -> Vec<Value> {
    parse_documents(
        &read(&case_directory(case).join(EXPECTED)),
        &mut YamlBudget::default(),
    )
    .unwrap()
    .into_iter()
    .map(|document| {
        let origin = PlanItemOrigin {
            path: EXPECTED.into(),
            line: Some(document.line),
        };
        let mut resource = Resource::new(document.value, origin);
        resource.withhold_secret_values();
        resource.value
    })
    .collect()
}

fn assert_matches_kustomize(case: &str, entry: &str) {
    let rendered = render_case(case, entry);
    let problems: Vec<_> = rendered
        .diagnostics
        .iter()
        .filter(|found| found.severity == Severity::Error)
        .collect();
    assert!(problems.is_empty(), "{case}: {problems:#?}");

    let expected = expected(case);
    let title = |value: &Value| {
        let part = |pointer| value.pointer(pointer).cloned().unwrap_or_default();
        format!("{} {}", part("/kind"), part("/metadata/name"))
    };
    let found: Vec<_> = rendered
        .objects
        .iter()
        .map(|object| title(&object.value))
        .collect();
    let wanted: Vec<_> = expected.iter().map(title).collect();
    assert_eq!(found, wanted, "{case}: the objects or their order differ");
    for (object, expected) in rendered.objects.iter().zip(&expected) {
        assert_eq!(object.value, *expected, "{case}: {}", title(expected));
    }
}

#[test]
fn an_overlay_renames_labels_and_keeps_references() {
    assert_matches_kustomize("overlay", "production");
}

#[test]
fn generators_hash_merge_and_replace() {
    assert_matches_kustomize("generators", "overlay");
}

#[test]
fn strategic_merge_patches() {
    assert_matches_kustomize("strategic", "");
}

#[test]
fn json_patches() {
    assert_matches_kustomize("json-patches", "");
}

#[test]
fn deprecated_fields() {
    assert_matches_kustomize("deprecated", "overlay");
}

#[test]
fn replacements() {
    assert_matches_kustomize("replacements", "");
}

#[test]
fn components_change_the_objects_of_their_parent() {
    assert_matches_kustomize("components", "overlay");
}

#[test]
fn sort_options() {
    assert_matches_kustomize("order", "");
    assert_matches_kustomize("fifo", "");
}

#[test]
fn lists_images_octal_modes_and_local_objects() {
    assert_matches_kustomize("documents", "");
}

/// Not verified against kustomize on purpose: v5.8.1 leaves both directives in its output. The
/// expected value follows the strategic merge patch documentation of Kubernetes.
#[test]
fn follows_kubectl_where_kustomize_leaves_directives() {
    let deployment = "apiVersion: apps/v1\nkind: Deployment\nmetadata: {name: web}\nspec:\n  strategy: {type: RollingUpdate, rollingUpdate: {maxSurge: 1}}\n  template:\n    spec:\n      containers:\n        - {name: a, image: a}\n        - {name: b, image: b}\n";
    let patch = "apiVersion: apps/v1\nkind: Deployment\nmetadata: {name: web}\nspec:\n  strategy: {$retainKeys: [type], type: Recreate}\n  template:\n    spec:\n      $setElementOrder/containers: [{name: b}, {name: c}, {name: a}]\n      containers:\n        - {name: c, image: c}\n";
    let file = |path: &str, content: &str| PlanInputFile {
        path: path.into(),
        content: content.into(),
    };
    let files = ProjectFiles::new(vec![
        file(
            "kustomization.yaml",
            "resources: [web.yaml]\npatches:\n  - path: patch.yaml\n",
        ),
        file("web.yaml", deployment),
        file("patch.yaml", patch),
    ])
    .unwrap();

    let rendered = render(&files, "", &mut Budget::default());

    let spec = &rendered.objects[0].value["spec"];
    assert_eq!(spec["strategy"], json!({ "type": "Recreate" }));
    assert_eq!(
        spec["template"]["spec"],
        json!({ "containers": [
            { "name": "b", "image": "b" },
            { "name": "c", "image": "c" },
            { "name": "a", "image": "a" },
        ] })
    );
    let found: Vec<_> = rendered
        .diagnostics
        .iter()
        .map(|found| (found.severity, found.code))
        .collect();
    assert_eq!(
        found,
        [(Severity::Warning, Code::UnsupportedKustomizeFeature)]
    );
}
