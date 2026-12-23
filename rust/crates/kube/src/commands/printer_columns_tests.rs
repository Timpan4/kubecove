use super::*;
use serde_json::json;

fn now() -> DateTime<Utc> {
    "2026-07-01T12:00:00Z".parse().unwrap()
}

fn crd(columns: Value) -> String {
    json!({
        "apiVersion": "apiextensions.k8s.io/v1", "kind": "CustomResourceDefinition",
        "spec": {"versions": [
            {"name": "v1alpha1", "additionalPrinterColumns": [
                {"name": "Old", "type": "string", "jsonPath": ".spec.old"}
            ]},
            {"name": "v1", "schema": {"openAPIV3Schema": {"type": "object"}},
             "additionalPrinterColumns": columns}
        ]}
    })
    .to_string()
}

fn definitions(columns: Value) -> Option<PrinterDefinitions> {
    PrinterDefinitions::from_crd(&crd(columns), "v1").unwrap()
}

fn texts(definitions: &PrinterDefinitions, object: Value) -> Vec<Option<String>> {
    let object: DynamicObject = serde_json::from_value::<PrinterRow>(object).unwrap().into();
    let cells = definitions.cells(&object.metadata, &object.data, now());
    cells
        .cells
        .iter()
        .map(|cell| Some(cell.as_ref()?.text.clone()))
        .collect()
}

fn text(value: &str) -> Option<String> {
    Some(value.to_owned())
}

// Failure modes: another version's columns show; a wide-only column or a second
// Age shows; a malformed column is dropped silently, shifts later values under
// the wrong header or fails the read.
#[test]
fn a_version_keeps_its_own_columns_in_order() {
    let definitions = definitions(json!([
        {"name": "Issuer", "type": "string", "jsonPath": ".spec.issuerRef.name", "description": "Signs it"},
        {"name": "Wide", "type": "string", "jsonPath": ".spec.wide", "priority": 1},
        {"name": "Typo", "type": "sting", "jsonPath": ".spec.size"},
        {"name": "Pathless", "type": "string"},
        {"type": "string", "jsonPath": ".spec.size"},
        "not a column",
        {"name": "All", "type": "string", "jsonPath": ".spec.names[*]"},
        {"name": "Token", "type": "string", "format": "password", "jsonPath": ".spec.token"},
        {"name": "Applied", "type": "string", "jsonPath": ".metadata.annotations['kubectl\\.kubernetes\\.io/last-applied-configuration']"},
        {"name": "Size", "type": "integer", "jsonPath": ".spec.size"},
        {"name": "Age", "type": "date", "jsonPath": ".metadata.creationTimestamp"}
    ]))
    .unwrap();

    let shown: Vec<_> = definitions
        .columns
        .items
        .iter()
        .map(|column| (column.name.as_str(), column.unavailable))
        .collect();
    assert_eq!(
        shown,
        [
            ("Issuer", false),
            ("Typo", true),
            ("Pathless", true),
            ("All", true),
            ("Token", true),
            ("Applied", true),
            ("Size", false)
        ]
    );
    let object = json!({
        "metadata": {"name": "web", "annotations": {
            "kubectl.kubernetes.io/last-applied-configuration": "{\"spec\":{\"token\":\"hidden\"}}"
        }},
        "spec": {"issuerRef": {"name": "ca"}, "size": 3, "names": ["a"], "token": "hidden"}
    });
    assert_eq!(
        texts(&definitions, object),
        [text("ca"), None, None, None, None, None, text("3")]
    );
    let old = PrinterDefinitions::from_crd(&crd(json!([])), "v1alpha1").unwrap();
    assert_eq!(old.unwrap().columns.items[0].name, "Old");
}

#[test]
fn a_version_without_usable_columns_keeps_the_generic_table() {
    for columns in [json!(null), json!([]), json!({"name": "Not a list"})] {
        assert_eq!(definitions(columns), None);
    }
    let absent = PrinterDefinitions::from_crd(&crd(json!([])), "v2").unwrap();
    assert_eq!(absent, None);
    assert!(PrinterDefinitions::from_crd("{\"spec\":{}}", "v1").is_err());
}

// Failure modes: an object or a value of another type shows as text; a missing
// value shows as zero or false; a future date shows as an age.
#[test]
fn values_show_only_as_their_declared_scalar_type() {
    let definitions = definitions(json!([
        {"name": "Text", "type": "string", "jsonPath": ".v"},
        {"name": "Whole", "type": "integer", "jsonPath": ".v"},
        {"name": "Number", "type": "number", "jsonPath": ".v"},
        {"name": "Flag", "type": "boolean", "jsonPath": ".v"},
        {"name": "When", "type": "date", "jsonPath": ".v"}
    ]))
    .unwrap();
    for (value, expected) in [
        (json!("1.5"), [text("1.5"), None, None, None, None]),
        (
            json!(1.5),
            [text("1.5"), text("1"), text("1.5"), None, None],
        ),
        (json!(2.0), [text("2"), text("2"), text("2"), None, None]),
        (
            json!(9_007_199_254_740_993_i64),
            [
                text("9007199254740993"),
                text("9007199254740993"),
                text("9007199254740993"),
                None,
                None,
            ],
        ),
        (
            json!(false),
            [text("false"), None, None, text("false"), None],
        ),
        (
            json!("2026-06-29T12:00:00+02:00"),
            [
                text("2026-06-29T12:00:00+02:00"),
                None,
                None,
                None,
                text("2d"),
            ],
        ),
        (
            json!("2026-07-31T12:00:00Z"),
            [
                text("2026-07-31T12:00:00Z"),
                None,
                None,
                None,
                text("in 30d"),
            ],
        ),
        (json!({"a": 1}), [None, None, None, None, None]),
        (json!([1]), [None, None, None, None, None]),
        (json!(null), [None, None, None, None, None]),
    ] {
        assert_eq!(
            texts(&definitions, json!({"v": value})),
            expected,
            "{value}"
        );
    }

    let data = json!({"v": "2026-06-29T12:00:00.75+02:00"});
    let cells = definitions.cells(&ObjectMeta::default(), &data, now());
    let time = cells.cells[4].as_ref().unwrap().time.as_deref();
    assert_eq!(time, Some("2026-06-29T10:00:00Z"));
}

#[test]
fn labels_and_annotations_are_read_from_a_listed_row() {
    let definitions = definitions(json!([
        {"name": "Tier", "type": "string", "jsonPath": ".metadata.labels.example\\.com/tier"},
        {"name": "Note", "type": "string", "jsonPath": ".metadata.annotations['example\\.com/note']"},
        {"name": "Finalizers", "type": "string", "jsonPath": ".metadata.finalizers[0]"},
        {"name": "Generation", "type": "integer", "jsonPath": ".metadata.generation"}
    ]))
    .unwrap();
    assert!(definitions.columns.items[2].unavailable);
    let object = json!({"metadata": {
        "generation": 4, "finalizers": ["keep"],
        "labels": {"example.com/tier": "gold"}, "annotations": {"example.com/note": "hi"}
    }});
    assert_eq!(
        texts(&definitions, object),
        [text("gold"), text("hi"), None, text("4")]
    );
}

#[test]
fn columns_and_values_are_bounded_and_say_so() {
    let declared: Vec<_> = (0..MAX_PRINTER_COLUMNS + 3)
        .map(|index| json!({"name": format!("C{index}"), "type": "string", "jsonPath": ".v"}))
        .collect();
    let definitions = definitions(declared.into()).unwrap();
    assert_eq!(definitions.columns.items.len(), MAX_PRINTER_COLUMNS);
    assert_eq!(definitions.columns.omitted, 3);

    let exact = "é".repeat(MAX_VALUE_CHARS);
    for (value, truncated) in [(exact.clone(), false), (format!("{exact}é"), true)] {
        let data = json!({"v": value});
        let cells = definitions.cells(&ObjectMeta::default(), &data, now());
        let cell = cells.cells[0].as_ref().unwrap();
        assert_eq!(cell.truncated, truncated);
        assert_eq!(cell.text.ends_with('…'), truncated);
    }
}

// Failure mode: a Receiver's Status column and health evidence repeat the webhook
// path, which is part of what authorizes a call.
#[test]
fn a_receiver_row_hides_its_webhook_path() {
    let definitions = definitions(json!([
        {"name": "Status", "type": "string",
         "jsonPath": ".status.conditions[?(@.type==\"Ready\")].message"},
        {"name": "Path", "type": "string", "jsonPath": ".status.webhookPath"}
    ]))
    .unwrap();
    let kind: crate::models::DiscoveredResourceKind = serde_json::from_value(json!({
        "group": "notification.toolkit.fluxcd.io", "version": "v1",
        "apiVersion": "notification.toolkit.fluxcd.io/v1", "kind": "Receiver",
        "plural": "receivers", "namespaced": true
    }))
    .unwrap();
    let object: DynamicObject = serde_json::from_value::<PrinterRow>(json!({
        "metadata": {"name": "github", "namespace": "flux-system"},
        "status": {"webhookPath": "/hook/0a1b2c", "conditions": [{
            "type": "Ready", "status": "True",
            "message": "Receiver initialized for path: /hook/0a1b2c"
        }]}
    }))
    .unwrap()
    .into();

    let row = crate::commands::dynamic_projection::dynamic_resource_row(
        "dev",
        &kind,
        &object,
        Some(&definitions),
    );

    let shown = serde_json::to_string(&row).unwrap();
    assert!(!shown.contains("0a1b2c"), "{shown}");
    assert!(
        shown.contains("Receiver initialized for path: (hidden)"),
        "{shown}"
    );
}
