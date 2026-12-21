use crate::models::{AppError, AppErrorKind};
use serde_json::{Map, Value};

const MALFORMED_DOCUMENT: &str = "resource document must be a JSON object";
const MISSING_KIND: &str = "resource document has no kind";
const SECRET_KIND: &str = "Secret documents are not normalized for comparison";
const MALFORMED_METADATA: &str = "resource document metadata is malformed";
const LAST_APPLIED_ANNOTATION: &str = "kubectl.kubernetes.io/last-applied-configuration";
const VOLATILE_METADATA_FIELDS: [&str; 8] = [
    "managedFields",
    "uid",
    "resourceVersion",
    "generation",
    "creationTimestamp",
    "selfLink",
    "deletionTimestamp",
    "deletionGracePeriodSeconds",
];

/// Renders a built-in object as comparable YAML: per-copy bookkeeping is removed
/// and keys are sorted, while spec, labels, owner UIDs and list order are kept.
pub(super) fn normalized_document(mut document: Value) -> Result<String, AppError> {
    let root = document
        .as_object_mut()
        .ok_or_else(|| invalid(MALFORMED_DOCUMENT))?;
    ensure_comparable_kind(root)?;
    root.remove("status");
    let Some(Value::Object(metadata)) = root.get_mut("metadata") else {
        return Err(invalid(MALFORMED_METADATA));
    };
    strip_volatile_metadata(metadata)?;
    document.sort_all_objects();
    serde_yaml::to_string(&document).map_err(|error| {
        AppError::new(
            "failed to serialize normalized resource document",
            AppErrorKind::Serialization,
        )
        .with_source(error)
    })
}

fn invalid(message: &'static str) -> AppError {
    AppError::new(message, AppErrorKind::Validation)
}

fn ensure_comparable_kind(root: &Map<String, Value>) -> Result<(), AppError> {
    match root.get("kind").and_then(Value::as_str) {
        Some(kind) if kind.eq_ignore_ascii_case("Secret") => Err(invalid(SECRET_KIND)),
        Some(kind) if !kind.trim().is_empty() => Ok(()),
        _ => Err(invalid(MISSING_KIND)),
    }
}

fn strip_volatile_metadata(metadata: &mut Map<String, Value>) -> Result<(), AppError> {
    for field in VOLATILE_METADATA_FIELDS {
        metadata.remove(field);
    }
    let annotations_empty = match metadata.get_mut("annotations") {
        None => false,
        Some(Value::Object(annotations)) => {
            annotations.remove(LAST_APPLIED_ANNOTATION);
            annotations.is_empty()
        }
        Some(_) => return Err(invalid(MALFORMED_METADATA)),
    };
    if annotations_empty {
        metadata.remove("annotations");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn normalized(document: Value) -> String {
        normalized_document(document).expect("document normalizes")
    }

    fn rejection(document: Value) -> AppError {
        normalized_document(document).expect_err("document is rejected")
    }

    // Two copies of one Deployment: same spec, different per-copy bookkeeping.
    fn live_copy(uid: &str, resource_version: &str, ready: u32) -> Value {
        json!({
            "apiVersion": "apps/v1",
            "kind": "Deployment",
            "metadata": {
                "name": "web",
                "namespace": "shop",
                "uid": uid,
                "resourceVersion": resource_version,
                "generation": 7,
                "creationTimestamp": "2026-12-01T10:00:00Z",
                "selfLink": "/apis/apps/v1/namespaces/shop/deployments/web",
                "managedFields": [{"manager": "kubectl", "operation": "Apply"}],
                "labels": {"app": "web"},
                "annotations": {
                    "kubectl.kubernetes.io/last-applied-configuration": "{\"spec\":{}}"
                }
            },
            "spec": {"replicas": 3},
            "status": {"readyReplicas": ready, "replicas": 3}
        })
    }

    #[test]
    fn same_spec_with_different_volatile_fields_normalizes_identically() {
        let first = normalized(live_copy("uid-1", "101", 3));
        let second = normalized(live_copy("uid-2", "999", 1));

        assert_eq!(first, second);
        for volatile in [
            "uid-1",
            "resourceVersion",
            "generation",
            "creationTimestamp",
            "selfLink",
            "managedFields",
            "last-applied",
            "annotations",
            "status",
        ] {
            assert!(!first.contains(volatile), "{volatile} leaked into output");
        }
    }

    #[test]
    fn spec_change_produces_a_different_document() {
        let before = normalized(live_copy("uid-1", "101", 3));
        let mut changed = live_copy("uid-1", "101", 3);
        changed["spec"]["replicas"] = json!(4);
        let after = normalized(changed);

        assert_ne!(before, after);
        assert!(after.contains("replicas: 4"));
    }

    #[test]
    fn keeps_owner_uids_labels_list_order_and_unknown_fields() {
        let output = normalized(json!({
            "apiVersion": "v1",
            "kind": "Pod",
            "metadata": {
                "name": "api",
                "labels": {"app": "api"},
                "ownerReferences": [{
                    "apiVersion": "apps/v1",
                    "kind": "ReplicaSet",
                    "name": "api-7d",
                    "uid": "owner-uid-9"
                }]
            },
            "spec": {
                "containers": [{"name": "first"}, {"name": "second"}],
                "status": {"kept": true}
            },
            "x-unknown": {"keep": 1}
        }));

        assert!(output.contains("owner-uid-9"));
        assert!(output.contains("app: api"));
        assert!(output.contains("x-unknown:"));
        assert!(output.contains("kept: true"));
        let first = output.find("name: first").expect("first container kept");
        let second = output.find("name: second").expect("second container kept");
        assert!(first < second, "list order changed");
    }

    #[test]
    fn keeps_other_annotations_and_drops_an_annotations_map_left_empty() {
        let with_team = normalized(json!({
            "apiVersion": "v1",
            "kind": "ConfigMap",
            "metadata": {
                "name": "cfg",
                "annotations": {
                    "kubectl.kubernetes.io/last-applied-configuration": "{}",
                    "team": "payments"
                }
            }
        }));
        assert!(with_team.contains("team: payments"));
        assert!(!with_team.contains("last-applied"));

        let only_last_applied = normalized(json!({
            "apiVersion": "v1",
            "kind": "ConfigMap",
            "metadata": {
                "name": "cfg",
                "annotations": {
                    "kubectl.kubernetes.io/last-applied-configuration": "{}"
                }
            }
        }));
        assert!(!only_last_applied.contains("annotations"));
    }

    #[test]
    fn key_order_in_the_input_does_not_change_the_output() {
        let forward: Value = serde_json::from_str(
            r#"{"apiVersion":"v1","kind":"ConfigMap","metadata":{"name":"cfg","labels":{"a":"1","z":"2"}}}"#,
        )
        .expect("valid JSON");
        let reverse: Value = serde_json::from_str(
            r#"{"metadata":{"labels":{"z":"2","a":"1"},"name":"cfg"},"kind":"ConfigMap","apiVersion":"v1"}"#,
        )
        .expect("valid JSON");

        let output = normalized(forward);
        assert_eq!(output, normalized(reverse));
        let api_version = output.find("apiVersion:").expect("apiVersion kept");
        let kind = output.find("kind:").expect("kind kept");
        assert!(api_version < kind, "top-level keys are not sorted");
    }

    #[test]
    fn rejects_documents_that_are_not_objects() {
        for document in [json!(["kind"]), json!("ConfigMap"), Value::Null] {
            assert!(matches!(rejection(document).kind, AppErrorKind::Validation));
        }
    }

    #[test]
    fn rejects_missing_empty_or_non_string_kind() {
        let documents = [
            json!({"apiVersion": "v1", "metadata": {"name": "a"}}),
            json!({"apiVersion": "v1", "kind": "", "metadata": {"name": "a"}}),
            json!({"apiVersion": "v1", "kind": "  ", "metadata": {"name": "a"}}),
            json!({"apiVersion": "v1", "kind": 7, "metadata": {"name": "a"}}),
        ];
        for document in documents {
            assert!(matches!(rejection(document).kind, AppErrorKind::Validation));
        }
    }

    #[test]
    fn rejects_missing_or_malformed_metadata() {
        let documents = [
            json!({"apiVersion": "v1", "kind": "ConfigMap"}),
            json!({"apiVersion": "v1", "kind": "ConfigMap", "metadata": "cfg"}),
            json!({"apiVersion": "v1", "kind": "ConfigMap", "metadata": null}),
            json!({
                "apiVersion": "v1",
                "kind": "ConfigMap",
                "metadata": {"name": "cfg", "annotations": "oops"}
            }),
        ];
        for document in documents {
            assert!(matches!(rejection(document).kind, AppErrorKind::Validation));
        }
    }

    #[test]
    fn rejects_secret_documents_without_echoing_their_data() {
        let error = rejection(json!({
            "apiVersion": "v1",
            "kind": "Secret",
            "metadata": {"name": "db"},
            "data": {"password": "c3VwZXItc2VjcmV0LXZhbHVl"}
        }));

        assert!(matches!(error.kind, AppErrorKind::Validation));
        assert!(!error.message.contains("c3VwZXItc2VjcmV0LXZhbHVl"));
        assert!(!error.message.contains("password"));
    }

    #[test]
    fn malformed_kind_error_does_not_echo_its_value() {
        let error = rejection(json!({
            "apiVersion": "v1",
            "kind": {"token": "tok-private-123"},
            "metadata": {"name": "a"}
        }));

        assert!(!error.message.contains("tok-private-123"));
    }
}
