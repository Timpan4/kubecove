//! Who owns the fields of an object, read from its `managedFields`.
//!
//! Kubernetes tells managers apart by name and operation. A create is an `Update`, so the fields of
//! an object that a Plan created belong to another manager than the one that applies, although both
//! are called `kubecove`. An apply may take fields from the first one, and from nobody else.

use super::write::FIELD_MANAGER;
use kube::api::ObjectMeta;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

const MAX_NAMED_FIELDS: usize = 5;

/// The segments of a `fieldsV1` path, such as `f:data` and `f:color`.
type Path = Vec<String>;
type Fields = BTreeSet<Path>;

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Manager {
    name: String,
    operation: String,
    subresource: String,
    api_version: String,
}

impl Manager {
    fn is_kubecove(&self, operation: &str) -> bool {
        self.name == FIELD_MANAGER && self.subresource.is_empty() && self.operation == operation
    }
}

/// What every manager except `KubeCove` owned at the reviewed resourceVersion.
pub struct OtherOwners(BTreeMap<Manager, Fields>);

impl OtherOwners {
    /// `None` when `KubeCove` wrote no field with an `Update`, or when an entry cannot be read. An
    /// apply is then never forced.
    pub fn beside_kubecove(live: &ObjectMeta) -> Option<Self> {
        let mut owners = owners(live)?;
        let all = owners.len();
        owners.retain(|manager, _| !manager.is_kubecove("Update"));
        if owners.len() == all {
            return None;
        }
        owners.retain(|manager, _| !manager.is_kubecove("Apply"));
        Some(Self(owners))
    }

    /// Whether they all still own everything after a forced apply. The API server takes exactly
    /// the conflicting fields from their owners, so a lost field is a conflict with that owner.
    pub fn keep_everything(&self, after: &ObjectMeta) -> bool {
        let Some(after) = owners(after) else {
            return false;
        };
        self.0.iter().all(|(manager, fields)| {
            after
                .get(manager)
                .is_some_and(|kept| fields.is_subset(kept))
        })
    }
}

/// Names fields that `KubeCove` set with an `Update` and that the applied manifest leaves out. An
/// apply only removes what an earlier apply set, so these stay. Fields that Kubernetes can have
/// filled in are left out, because the manifest never had them.
pub(super) fn kept_by_create(after: &ObjectMeta, kind: &str) -> Option<String> {
    let owners = owners(after)?;
    let fields = |operation| {
        owners
            .iter()
            .filter(move |(manager, _)| manager.is_kubecove(operation))
            .flat_map(|(_, fields)| fields)
    };
    let applied: BTreeSet<_> = fields("Apply").collect();
    let kept: Vec<_> = fields("Update")
        .filter(|path| !applied.contains(path) && was_written(path, kind))
        .map(|path| shown(path))
        .collect();
    if kept.is_empty() {
        return None;
    }
    let more = kept.len().saturating_sub(MAX_NAMED_FIELDS);
    let names = kept[..kept.len() - more].join(", ");
    Some(if more > 0 {
        format!("{names} and {more} more")
    } else {
        names
    })
}

/// Whether only a request can have set this field: a list item, or a key in a free-form map.
fn was_written(path: &[String], kind: &str) -> bool {
    let [.., parent, last] = path else {
        return false;
    };
    // Admission adds a token volume and its mounts to a Pod.
    if kind == "Pod" && path[0] == "f:spec" {
        return false;
    }
    last.starts_with("k:")
        || last.starts_with("v:")
        || (matches!(
            parent.as_str(),
            "f:data" | "f:binaryData" | "f:labels" | "f:annotations"
        ) && last != "f:kubernetes.io/metadata.name")
}

fn owners(metadata: &ObjectMeta) -> Option<BTreeMap<Manager, Fields>> {
    let mut owners = BTreeMap::<_, Fields>::new();
    for entry in metadata.managed_fields.as_ref()? {
        if entry.fields_type.as_deref() != Some("FieldsV1") {
            return None;
        }
        let manager = Manager {
            name: entry.manager.clone().unwrap_or_default(),
            operation: entry.operation.clone().unwrap_or_default(),
            subresource: entry.subresource.clone().unwrap_or_default(),
            api_version: entry.api_version.clone().unwrap_or_default(),
        };
        let fields = entry.fields_v1.as_ref()?.0.as_object()?;
        collect(fields, &mut Path::new(), owners.entry(manager).or_default())?;
    }
    Some(owners)
}

/// `.` stands for the field that holds it, and an empty object ends a path.
fn collect(node: &Map<String, Value>, path: &mut Path, fields: &mut Fields) -> Option<()> {
    for (segment, below) in node {
        if segment == "." {
            fields.insert(path.clone());
            continue;
        }
        let below = below.as_object()?;
        path.push(segment.clone());
        if below.is_empty() {
            fields.insert(path.clone());
        } else {
            collect(below, path, fields)?;
        }
        path.pop();
    }
    Some(())
}

fn shown(path: &[String]) -> String {
    let mut text = String::new();
    for segment in path {
        if let Some(name) = segment.strip_prefix("f:") {
            if !text.is_empty() {
                text.push('.');
            }
            text.push_str(name);
            continue;
        }
        let item = segment.get(2..).unwrap_or_default();
        let keys = serde_json::from_str::<Map<String, Value>>(item).map(|keys| {
            let keys = keys.iter().map(|(key, value)| match value {
                Value::String(value) => format!("{key}={value}"),
                value => format!("{key}={value}"),
            });
            keys.collect::<Vec<_>>().join(",")
        });
        text.push('[');
        text.push_str(&keys.unwrap_or_else(|_| item.to_owned()));
        text.push(']');
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entry(manager: &str, operation: &str, fields: &Value) -> Value {
        json!({"manager": manager, "operation": operation, "apiVersion": "apps/v1",
            "fieldsType": "FieldsV1", "fieldsV1": fields})
    }

    fn metadata(entries: &[Value]) -> ObjectMeta {
        serde_json::from_value(json!({"managedFields": entries})).unwrap()
    }

    #[test]
    fn an_apply_is_only_forced_beside_a_readable_kubecove_update() {
        let replicas = json!({"f:spec": {"f:replicas": {}}});
        let created = entry("kubecove", "Update", &replicas);
        assert!(OtherOwners::beside_kubecove(&ObjectMeta::default()).is_none());
        for other in [("kubectl-create", "Update"), ("kubecove", "Apply")] {
            let live = metadata(&[entry(other.0, other.1, &replicas)]);
            assert!(OtherOwners::beside_kubecove(&live).is_none());
        }
        assert!(OtherOwners::beside_kubecove(&metadata(std::slice::from_ref(&created))).is_some());

        let mut unknown = entry("other", "Update", &replicas);
        unknown["fieldsType"] = json!("FieldsV2");
        assert!(OtherOwners::beside_kubecove(&metadata(&[created, unknown])).is_none());
    }

    #[test]
    fn a_field_that_a_controller_loses_is_noticed() {
        let created = entry("kubecove", "Update", &json!({"f:spec": {"f:paused": {}}}));
        let scaler = |fields: &Value| {
            let mut scaler = entry("kube-controller-manager", "Update", fields);
            scaler["subresource"] = json!("scale");
            scaler
        };
        let both = json!({"f:spec": {"f:replicas": {}, "f:minReadySeconds": {}}});
        let one = json!({"f:spec": {"f:minReadySeconds": {}}});
        let live = metadata(&[created, scaler(&both)]);
        let others = OtherOwners::beside_kubecove(&live).unwrap();
        assert!(others.keep_everything(&metadata(&[scaler(&both)])));
        assert!(!others.keep_everything(&metadata(&[scaler(&one)])));
        assert!(!others.keep_everything(&metadata(&[])));
        assert!(!others.keep_everything(&ObjectMeta::default()));
    }

    #[test]
    fn only_fields_that_a_manifest_had_are_named() {
        let container = |extra: Value| {
            let mut fields = json!({".": {}, "f:image": {}, "f:name": {}});
            for (key, value) in extra.as_object().unwrap() {
                fields[key] = value.clone();
            }
            json!({"f:spec": {"f:template": {"f:spec": {
                "f:containers": {"k:{\"name\":\"web\"}": fields}}}}})
        };
        let created = container(json!({
            "f:terminationMessagePath": {},
            "f:env": {".": {}, "k:{\"name\":\"DEBUG\"}": {".": {}, "f:name": {}, "f:value": {}}},
        }));
        let after = metadata(&[
            entry("kubecove", "Update", &created),
            entry("kubecove", "Apply", &container(json!({}))),
        ]);
        assert_eq!(
            kept_by_create(&after, "Deployment").as_deref(),
            Some("spec.template.spec.containers[name=web].env[name=DEBUG]")
        );
    }
}
