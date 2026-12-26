//! What a dry run of a create proves. Values that the API server picks anew for every request are
//! masked, so two dry runs of one object are equal.

use serde_json::Value;
use std::collections::BTreeMap;

pub(super) const ASSIGNED: &str = "(assigned on create)";
/// The `ServiceAccount` admission plugin adds this volume with a random suffix.
const TOKEN_VOLUME_PREFIX: &str = "kube-api-access-";

/// `uid` is the one of this dry run. A Job copies it into its labels and selector. A value that
/// `submitted` sets is never masked.
pub(super) fn mask_assigned(value: &mut Value, uid: Option<&str>, submitted: &Value) {
    let mut replaced = BTreeMap::new();
    if let Some(uid) = uid.filter(|uid| !uid.is_empty()) {
        replaced.insert(uid.to_owned(), ASSIGNED.to_owned());
    }
    let submitted_volumes = volume_names(submitted);
    for name in volume_names(value) {
        if name.starts_with(TOKEN_VOLUME_PREFIX) && !submitted_volumes.contains(&name) {
            replaced.insert(name.to_owned(), format!("{TOKEN_VOLUME_PREFIX}{ASSIGNED}"));
        }
    }
    replace_strings(value, &replaced);
    if value.get("kind").and_then(Value::as_str) == Some("Service") {
        mask_service_allocations(value, submitted);
    }
}

fn volume_names(value: &Value) -> Vec<&str> {
    value
        .pointer("/spec/volumes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|volume| volume.get("name")?.as_str())
        .collect()
}

fn replace_strings(value: &mut Value, replaced: &BTreeMap<String, String>) {
    match value {
        Value::String(text) => {
            if let Some(replacement) = replaced.get(text.as_str()) {
                text.clone_from(replacement);
            }
        }
        Value::Array(items) => {
            for item in items {
                replace_strings(item, replaced);
            }
        }
        Value::Object(fields) => {
            for field in fields.values_mut() {
                replace_strings(field, replaced);
            }
        }
        _ => {}
    }
}

/// A dry run answers with some free address or port, which is not what the Service gets.
fn mask_service_allocations(value: &mut Value, submitted: &Value) {
    let Some(spec) = value.get_mut("spec").and_then(Value::as_object_mut) else {
        return;
    };
    let set = |pointer: &str| {
        submitted.pointer(pointer).is_some_and(|value| {
            !value.is_null() && value.as_str() != Some("") && value.as_i64() != Some(0)
        })
    };
    // `None` marks a headless Service. ExternalName has no address at all.
    if !set("/spec/clusterIP") && !set("/spec/clusterIPs") {
        if let Some(address) = spec
            .get_mut("clusterIP")
            .filter(|value| value.as_str() != Some("None"))
        {
            *address = ASSIGNED.into();
        }
        for address in spec
            .get_mut("clusterIPs")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
            .filter(|value| value.as_str() != Some("None"))
        {
            *address = ASSIGNED.into();
        }
    }
    if !set("/spec/healthCheckNodePort")
        && let Some(port) = spec.get_mut("healthCheckNodePort")
    {
        *port = ASSIGNED.into();
    }
    for (index, port) in spec
        .get_mut("ports")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
        .enumerate()
    {
        if !set(&format!("/spec/ports/{index}/nodePort"))
            && let Some(node_port) = port.get_mut("nodePort")
        {
            *node_port = ASSIGNED.into();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn masked(mut value: Value, uid: &str, submitted: &Value) -> Value {
        mask_assigned(&mut value, Some(uid), submitted);
        value
    }

    #[test]
    fn two_dry_runs_of_one_job_are_equal() {
        let submitted = json!({"kind": "Job", "spec": {"template": {}}});
        let admitted = |uid: &str| json!({"kind": "Job", "spec": {"selector": {"matchLabels": {"controller-uid": uid}}}});
        assert_eq!(
            masked(admitted("uid-1"), "uid-1", &submitted),
            masked(admitted("uid-2"), "uid-2", &submitted)
        );
    }

    #[test]
    fn a_service_address_is_masked_only_when_the_manifest_leaves_it_open() {
        let admitted = json!({"kind": "Service", "spec": {
            "clusterIP": "10.0.0.7", "ports": [{"port": 80, "nodePort": 30001}]
        }});
        let open = json!({"kind": "Service", "spec": {"ports": [{"port": 80}]}});
        let value = masked(admitted.clone(), "uid", &open);
        assert_eq!(value["spec"]["clusterIP"], ASSIGNED);
        assert_eq!(value["spec"]["ports"][0]["nodePort"], ASSIGNED);

        let fixed = json!({"kind": "Service", "spec": {
            "clusterIP": "10.0.0.7", "ports": [{"port": 80, "nodePort": 30001}]
        }});
        assert_eq!(masked(admitted.clone(), "uid", &fixed), admitted);
    }
}
