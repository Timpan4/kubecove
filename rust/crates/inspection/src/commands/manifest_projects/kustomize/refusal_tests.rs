//! What must never be rendered silently: refused input, limits and Secret values.

use super::super::project::{ProjectFiles, Rendered};
use super::resource::WITHHELD_SECRET_VALUE;
use super::{Budget, render};
use crate::models::{
    ManifestDiagnosticCode as Code, ManifestDiagnosticSeverity as Severity, PlanInputFile,
};
use serde_json::json;

const CONFIG_MAP: &str = "apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: a\ndata:\n  k: v\n";

fn render_files(files: &[(&str, &str)], entry: &str) -> Rendered {
    let files = files
        .iter()
        .map(|(path, content)| PlanInputFile {
            path: (*path).into(),
            content: (*content).into(),
        })
        .collect();
    render(
        &ProjectFiles::new(files).unwrap(),
        entry,
        &mut Budget::default(),
    )
}

/// Renders a kustomization next to `a.yaml`, which holds one `ConfigMap`.
fn render_with_config_map(kustomization: &str) -> Rendered {
    render_files(
        &[
            ("kustomization.yaml", kustomization),
            ("a.yaml", CONFIG_MAP),
        ],
        "",
    )
}

/// Code and line of every error.
fn errors(rendered: &Rendered) -> Vec<(Code, Option<u32>)> {
    rendered
        .diagnostics
        .iter()
        .filter(|found| found.severity == Severity::Error)
        .map(|found| {
            (
                found.code,
                found.origin.as_ref().and_then(|origin| origin.line),
            )
        })
        .collect()
}

#[test]
fn unsupported_fields_are_errors_at_their_line_and_keep_the_rest() {
    let fields = [
        "openapi: {path: schema.json}",
        "crds: [crd.yaml]",
        "configurations: [config.yaml]",
        "generators: [generator.yaml]",
        "transformers: [transformer.yaml]",
        "validators: [validator.yaml]",
        "helmCharts: [{name: chart}]",
        "helmGlobals: {chartHome: charts}",
        "vars: [{name: X}]",
        "buildMetadata: [originAnnotations]",
    ];
    for field in fields {
        let rendered = render_with_config_map(&format!("resources:\n  - a.yaml\n{field}\n"));
        assert_eq!(
            errors(&rendered),
            [(Code::UnsupportedKustomizeFeature, Some(3))],
            "{field}"
        );
        assert_eq!(rendered.objects.len(), 1, "{field}");
    }
}

#[test]
fn unknown_fields_and_wrong_types_are_errors() {
    for (field, line) in [
        ("resource: [b.yaml]", 2),
        ("images: [{name: a, newtag: b}]", 2),
        ("commonLabels: {a: 1}", 2),
        ("replicas: [{name: a, count: many}]", 2),
    ] {
        let rendered = render_with_config_map(&format!("resources: [a.yaml]\n{field}\n"));
        assert_eq!(
            errors(&rendered),
            [(Code::InvalidKustomization, Some(line))],
            "{field}"
        );
    }
}

#[test]
fn remote_and_outside_references_are_refused() {
    for (reference, code) in [
        ("https://example.com/a.yaml", Code::RemoteBaseRefused),
        ("github.com/org/repo//base?ref=v1", Code::RemoteBaseRefused),
        ("git@example.com:org/repo.git", Code::RemoteBaseRefused),
        ("../outside.yaml", Code::ReferenceOutsideProject),
        ("/etc/passwd", Code::ReferenceOutsideProject),
        ("missing.yaml", Code::MissingReference),
    ] {
        let rendered =
            render_with_config_map(&format!("resources:\n  - a.yaml\n  - {reference}\n"));
        assert_eq!(errors(&rendered), [(code, Some(3))], "{reference}");
        assert_eq!(rendered.objects.len(), 1, "{reference}");
    }
}

/// Kustomize reads a file only from its own directory or below, but a directory from anywhere.
#[test]
fn a_file_beside_the_kustomization_directory_is_refused() {
    let rendered = render_files(
        &[
            ("app/kustomization.yaml", "resources: [../a.yaml]\n"),
            ("a.yaml", CONFIG_MAP),
        ],
        "app",
    );
    assert_eq!(
        errors(&rendered),
        [(Code::ReferenceOutsideProject, Some(1))]
    );
}

#[test]
fn a_cycle_ends_with_an_error() {
    let rendered = render_files(
        &[
            ("a/kustomization.yaml", "resources: [../b]\n"),
            ("b/kustomization.yaml", "resources: [../a]\n"),
        ],
        "a",
    );
    assert_eq!(errors(&rendered), [(Code::ReferenceCycle, Some(1))]);
}

#[test]
fn deep_nesting_stops_the_render() {
    let names: Vec<_> = (0..40).map(|level| format!("d{level}")).collect();
    let mut files = vec![("a/a.yaml".to_owned(), CONFIG_MAP.to_owned())];
    for (level, name) in names.iter().enumerate() {
        files.push((
            format!("{name}/kustomization.yaml"),
            format!("resources: [../d{}]\n", level + 1),
        ));
    }
    let files: Vec<_> = files
        .iter()
        .map(|(path, text)| (path.as_str(), text.as_str()))
        .collect();
    let rendered = render_files(&files, "d0");
    assert_eq!(errors(&rendered), [(Code::LimitExceeded, Some(1))]);
}

/// Each level uses the one below it ten times, so a few small files ask for a million objects.
#[test]
fn a_multiplying_project_stops_the_render() {
    let base = "resources: [a.yaml]\n".to_owned();
    let mut files = vec![
        ("l0/kustomization.yaml".to_owned(), base),
        ("l0/a.yaml".to_owned(), CONFIG_MAP.to_owned()),
    ];
    for level in 1..=6 {
        let mut entries = vec!["resources:\n".to_owned()];
        for copy in 0..10 {
            entries.push(format!("  - ../l{level}-{copy}\n"));
            files.push((
                format!("l{level}-{copy}/kustomization.yaml"),
                format!("resources: [../l{}]\nnamePrefix: p{copy}-\n", level - 1),
            ));
        }
        files.push((format!("l{level}/kustomization.yaml"), entries.concat()));
    }
    let files: Vec<_> = files
        .iter()
        .map(|(path, text)| (path.as_str(), text.as_str()))
        .collect();
    let rendered = render_files(&files, "l6");
    assert_eq!(rendered.objects.len(), 0);
    assert!(
        errors(&rendered)
            .iter()
            .any(|(code, _)| *code == Code::LimitExceeded)
    );
}

/// Two million values in about eight kilobytes, wherever the file is read.
#[test]
fn a_file_that_aliases_make_huge_stops_the_render() {
    let huge = format!(
        "{CONFIG_MAP}x: &x [{}]\ny: [{}]\n",
        "x,".repeat(1000),
        "*x,".repeat(2000)
    );
    for kustomization in [
        "resources: [a.yaml, huge.yaml]\n",
        "resources: [a.yaml]\npatches: [{path: huge.yaml}]\n",
        "resources: [a.yaml]\npatchesStrategicMerge: [huge.yaml]\n",
        "resources: [a.yaml]\nreplacements: [{path: huge.yaml}]\n",
    ] {
        let rendered = render_files(
            &[
                ("kustomization.yaml", kustomization),
                ("a.yaml", CONFIG_MAP),
                ("huge.yaml", huge.as_str()),
            ],
            "",
        );
        assert!(rendered.objects.is_empty(), "{kustomization}");
        assert_eq!(
            errors(&rendered)[0].0,
            Code::LimitExceeded,
            "{kustomization}"
        );
    }
}

#[test]
fn duplicates_and_missing_names_are_errors() {
    let rendered = render_files(
        &[
            (
                "kustomization.yaml",
                "resources: [a.yaml, b.yaml, c.yaml]\n",
            ),
            ("a.yaml", CONFIG_MAP),
            ("b.yaml", CONFIG_MAP),
            ("c.yaml", "\n\napiVersion: v1\nkind: ConfigMap\n"),
        ],
        "",
    );
    assert_eq!(
        errors(&rendered),
        [
            (Code::DuplicateIdentity, Some(1)),
            (Code::IdentityMissing, Some(3)),
        ]
    );
    assert_eq!(rendered.objects.len(), 1);
}

#[test]
fn a_patch_that_does_not_fit_leaves_the_object_alone() {
    for patch in [
        "- target: {kind: ConfigMap}\n    patch: '[{\"op\": \"add\", \"path\": \"/data/x\", \"value\": \"1\"}, {\"op\": \"remove\", \"path\": \"/data/y\"}]'",
        "- patch: '{\"apiVersion\": \"v1\", \"kind\": \"ConfigMap\", \"metadata\": {\"name\": \"other\"}}'",
        "- target: {kind: ConfigMap}\n    patch: '{\"kind\": \"ConfigMap\", \"metadata\": {\"name\": \"x\"}, \"data\": [1]}'",
    ] {
        let rendered =
            render_with_config_map(&format!("resources:\n  - a.yaml\npatches:\n  {patch}\n"));
        assert_eq!(errors(&rendered), [(Code::PatchFailed, Some(4))], "{patch}");
        assert_eq!(rendered.objects[0].value["data"], json!({ "k": "v" }));
    }
}

/// Kustomize merges no lists of custom resources, so a directive in one would reach the cluster.
#[test]
fn a_directive_left_in_an_object_is_an_error() {
    let rendered = render_files(
        &[
            (
                "kustomization.yaml",
                "resources: [w.yaml]\npatches:\n  - patch: |-\n      apiVersion: example.com/v1\n      kind: Widget\n      metadata: {name: w}\n      spec: {parts: [{name: a, $patch: delete}]}\n",
            ),
            (
                "w.yaml",
                "apiVersion: example.com/v1\nkind: Widget\nmetadata: {name: w}\nspec: {parts: [{name: a}]}\n",
            ),
        ],
        "",
    );
    assert_eq!(errors(&rendered), [(Code::PatchFailed, Some(3))]);
}

/// Every way a Secret value could get out of its Secret.
#[test]
fn secret_values_never_reach_the_result() {
    // "hunter2" as text and as base64.
    let forms = ["hunter2", "aHVudGVyMg=="];
    let secret = "apiVersion: v1\nkind: Secret\nmetadata:\n  name: s\n  annotations:\n    kubectl.kubernetes.io/last-applied-configuration: '{\"stringData\":{\"p\":\"hunter2\"}}'\ndata:\n  p: aHVudGVyMg==\nstringData:\n  q: hunter2\n";
    let replacement = |source: &str| {
        format!(
            "resources: [a.yaml, s.yaml]\nreplacements:\n  - source: {{kind: Secret, fieldPath: {source}}}\n    targets:\n      - select: {{kind: ConfigMap}}\n        fieldPaths: [data.k]\n        options: {{create: true}}\n"
        )
    };
    let json_patch = |operation: &str| {
        format!(
            "resources: [s.yaml]\npatches:\n  - target: {{kind: Secret}}\n    patch: '[{operation}]'\n"
        )
    };
    let cases = [
        "resources: [s.yaml]\n".to_owned(),
        "secretGenerator:\n  - name: g\n    literals: [p=hunter2]\n    files: [value.txt]\n    envs: [value.env]\n".to_owned(),
        replacement("data.p"),
        replacement("stringData.q"),
        replacement("' .stringData.q'"),
        replacement("'metadata.annotations.[kubectl.kubernetes.io/last-applied-configuration]'"),
        json_patch("{\"op\": \"copy\", \"from\": \"/stringData/q\", \"path\": \"/metadata/annotations/x\"}"),
        json_patch("{\"op\": \"move\", \"from\": \"/data\", \"path\": \"/copied\"}"),
        json_patch("{\"op\": \"test\", \"path\": \"/stringData/q\", \"value\": \"other\"}"),
        json_patch("{\"op\": \"replace\", \"path\": \"/stringData\", \"value\": \"hunter2\"}"),
        "resources: [s.yaml]\npatches:\n  - target: {kind: Secret}\n    options: {allowKindChange: true}\n    patch: '{\"kind\": \"ConfigMap\", \"metadata\": {\"name\": \"s\"}}'\n".to_owned(),
        "resources: [s.yaml]\npatches:\n  - patch: 'hunter2: ['\n".to_owned(),
    ];
    for kustomization in cases {
        let rendered = render_files(
            &[
                ("kustomization.yaml", &kustomization),
                ("a.yaml", CONFIG_MAP),
                ("s.yaml", secret),
                ("value.txt", "hunter2"),
                ("value.env", "e=hunter2\n"),
            ],
            "",
        );
        assert!(!rendered.objects.is_empty(), "{kustomization}");
        let shown = format!("{rendered:?}");
        for form in forms {
            assert!(!shown.contains(form), "{kustomization}\n{shown}");
        }
    }
}

#[test]
fn a_secret_keeps_its_keys_and_gets_a_warning() {
    let rendered = render_files(
        &[(
            "kustomization.yaml",
            "secretGenerator:\n  - name: s\n    literals: [user=a, password=b]\n",
        )],
        "",
    );
    assert_eq!(
        rendered.objects[0].value["data"],
        json!({ "user": WITHHELD_SECRET_VALUE, "password": WITHHELD_SECRET_VALUE })
    );
    let [warning] = rendered.diagnostics.as_slice() else {
        panic!("expected one diagnostic: {:?}", rendered.diagnostics);
    };
    assert_eq!(warning.severity, Severity::Warning);
    assert_eq!(warning.code, Code::SecretWithheld);
    assert_eq!(
        warning.object.as_ref().map(|object| object.kind.as_str()),
        Some("Secret")
    );
}
