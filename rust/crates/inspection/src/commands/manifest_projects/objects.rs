//! What leaves Rust for one rendered object: its identity, and YAML without Secret values.
use super::project::RenderedObject;
use crate::commands::helpers::serialize_json_value_document;
use crate::models::{AppError, ManifestProjectObject, PlanObjectRef, YamlEncoding};
use serde_json::{Map, Value};

/// What the Kustomize renderer and `redacted` write in place of a value. A file saved from a
/// redacted view has them too.
const WITHHELD: [&str; 2] = ["<redacted>", "REDACTED"];
const LAST_APPLIED: &str =
    "/metadata/annotations/kubectl.kubernetes.io~1last-applied-configuration";

pub(super) fn is_withheld(value: &Value) -> bool {
    value.as_str().is_some_and(|text| WITHHELD.contains(&text))
}

/// Whether any value in it was withheld, so that it can look equal to another one and is not.
pub(super) fn has_withheld(value: &Value) -> bool {
    match value {
        Value::Object(map) => map.values().any(has_withheld),
        Value::Array(items) => items.iter().any(has_withheld),
        value => is_withheld(value),
    }
}

/// What is known about a Secret when one side of a comparison has no values: its keys, in `data`
/// as the renderer writes them. Another object is returned as it is.
pub(super) fn known_part(value: &Value) -> Value {
    let mut value = value.clone();
    if !is_secret(&value) {
        return value;
    }
    if let Some(annotation) = value.pointer_mut(LAST_APPLIED) {
        *annotation = WITHHELD[0].into();
    }
    if let Value::Object(root) = &mut value {
        let mut keys = Map::new();
        for field in ["data", "stringData"] {
            if let Some(Value::Object(entries)) = root.remove(field) {
                keys.extend(
                    entries
                        .into_iter()
                        .map(|(key, _)| (key, WITHHELD[0].into())),
                );
            }
        }
        if !keys.is_empty() {
            root.insert("data".to_owned(), Value::Object(keys));
        }
    }
    value
}

/// `None` when `apiVersion`, `kind` or `metadata.name` is missing.
pub(in crate::commands) fn object_ref(value: &Value) -> Option<PlanObjectRef> {
    let text = |pointer: &str| {
        value
            .pointer(pointer)
            .and_then(Value::as_str)
            .filter(|text| !text.trim().is_empty())
            .map(str::to_owned)
    };
    Some(PlanObjectRef {
        api_version: text("/apiVersion")?,
        kind: text("/kind")?,
        namespace: text("/metadata/namespace"),
        name: text("/metadata/name")?,
    })
}

pub(in crate::commands) fn group_of(api_version: &str) -> &str {
    api_version.split_once('/').map_or("", |(group, _)| group)
}

/// The same object in any served version.
pub(in crate::commands) fn same_kind_and_name(left: &PlanObjectRef, right: &PlanObjectRef) -> bool {
    left.kind == right.kind
        && left.name == right.name
        && group_of(&left.api_version) == group_of(&right.api_version)
}

pub(in crate::commands) fn title(object: &PlanObjectRef) -> String {
    match &object.namespace {
        Some(namespace) => format!("{} {namespace}/{}", object.kind, object.name),
        None => format!("{} {}", object.kind, object.name),
    }
}

pub(in crate::commands) fn is_secret(value: &Value) -> bool {
    value
        .get("kind")
        .and_then(Value::as_str)
        .is_some_and(|kind| kind.eq_ignore_ascii_case("Secret"))
}

/// Replaces Secret values. Anything in `data` that is not a map is dropped as a whole.
pub(super) fn redacted(value: &Value) -> Value {
    let mut value = value.clone();
    if !is_secret(&value) {
        return value;
    }
    for field in ["data", "stringData"] {
        match value.get_mut(field) {
            Some(Value::Object(entries)) => {
                for entry in entries.values_mut() {
                    *entry = "REDACTED".into();
                }
            }
            Some(other) => *other = "REDACTED".into(),
            None => {}
        }
    }
    if let Some(annotation) = value.pointer_mut(LAST_APPLIED) {
        *annotation = "REDACTED".into();
    }
    value
}

pub(super) fn project_object(
    rendered: &RenderedObject,
    encoding: YamlEncoding,
) -> Result<Option<ManifestProjectObject>, AppError> {
    let Some(object) = object_ref(&rendered.value) else {
        return Ok(None);
    };
    Ok(Some(ManifestProjectObject {
        object,
        origin: rendered.origin.clone(),
        yaml: serialize_json_value_document(&redacted(&rendered.value), encoding)?,
        redacted: is_secret(&rendered.value) || has_withheld(&rendered.value),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn secret_values_do_not_reach_the_yaml() {
        for data in [
            json!({"token": "hunter2"}),
            json!("hunter2"),
            json!(["hunter2"]),
        ] {
            let secret = RenderedObject {
                value: json!({
                    "apiVersion": "v1", "kind": "Secret",
                    "metadata": {"name": "a", "annotations": {
                        "kubectl.kubernetes.io/last-applied-configuration": "hunter2"
                    }},
                    "data": data, "stringData": data,
                }),
                origin: super::super::yaml::origin("a.yaml", 1),
            };
            let object = project_object(&secret, YamlEncoding::Yaml)
                .unwrap()
                .unwrap();
            assert!(object.redacted);
            assert!(!object.yaml.contains("hunter2"), "{}", object.yaml);
        }
    }
}
