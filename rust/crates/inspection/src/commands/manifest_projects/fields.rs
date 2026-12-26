//! Field paths and field differences. A path reads `spec.containers[name=api].image`, and a key
//! with special characters is quoted: `metadata.annotations["example.com/a"]`.
use super::objects::is_withheld;
use crate::models::{ManifestFieldChange, is_sensitive_name, redact_sensitive_detail};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Step {
    Key(String),
    Named(String),
    Index(usize),
}

/// `None` for a path in another form.
pub(super) fn parse_path(path: &str) -> Option<Vec<Step>> {
    let mut steps = Vec::new();
    let mut rest = path;
    while !rest.is_empty() {
        if let Some(quoted) = rest.strip_prefix("[\"") {
            let (key, after) = quoted.split_once("\"]")?;
            steps.push(Step::Key(key.to_owned()));
            rest = after;
        } else if let Some(item) = rest.strip_prefix('[') {
            let (item, after) = item.split_once(']')?;
            steps.push(match item.strip_prefix("name=") {
                Some(name) => Step::Named(name.to_owned()),
                None => Step::Index(item.parse().ok()?),
            });
            rest = after;
        } else {
            let text = rest.strip_prefix('.').unwrap_or(rest);
            let end = text.find(['.', '[']).unwrap_or(text.len());
            if end == 0 {
                return None;
            }
            steps.push(Step::Key(text[..end].to_owned()));
            rest = &text[end..];
        }
    }
    (!steps.is_empty()).then_some(steps)
}

pub(super) fn find<'a>(value: &'a Value, steps: &[Step]) -> Option<&'a Value> {
    steps.iter().try_fold(value, |value, step| match step {
        Step::Key(key) => value.get(key),
        Step::Index(index) => value.get(index),
        Step::Named(name) => named(value.as_array()?, name),
    })
}

/// Whether `metadata.managedFields` entry `fields` owns the field at `steps`.
pub(super) fn owns(fields: &Value, steps: &[Step]) -> bool {
    let mut value = fields;
    for step in steps {
        let next = match step {
            Step::Key(key) => value.get(format!("f:{key}")),
            // A list keyed by more than its name still contains the name in the key.
            Step::Named(name) => value.as_object().and_then(|items| {
                items.iter().find_map(|(key, item)| {
                    let key: Value = serde_json::from_str(key.strip_prefix("k:")?).ok()?;
                    (key.get("name").and_then(Value::as_str) == Some(name)).then_some(item)
                })
            }),
            // Atomic lists have no entry per item, so their owner is the list's owner.
            Step::Index(_) => return true,
        };
        let Some(next) = next else {
            return false;
        };
        value = next;
    }
    true
}

pub(super) fn child_path(parent: &str, key: &str) -> String {
    let plain = !key.is_empty()
        && key
            .chars()
            .all(|char| char.is_ascii_alphanumeric() || matches!(char, '-' | '_'));
    match (plain, parent.is_empty()) {
        (true, true) => key.to_owned(),
        (true, false) => format!("{parent}.{key}"),
        (false, _) => format!("{parent}[\"{key}\"]"),
    }
}

/// The scalar fields of a value by path. Empty maps and lists count as values.
pub(super) fn leaves(value: &Value) -> BTreeMap<String, String> {
    let mut leaves = BTreeMap::new();
    collect(value, String::new(), &mut leaves);
    leaves
}

fn collect(value: &Value, path: String, leaves: &mut BTreeMap<String, String>) {
    match value {
        Value::Object(map) if !map.is_empty() => {
            for (key, value) in map {
                collect(value, child_path(&path, key), leaves);
            }
        }
        Value::Array(items) if !items.is_empty() => {
            let names = item_names(items);
            for (index, item) in items.iter().enumerate() {
                let path = match &names {
                    Some(names) => format!("{path}[name={}]", names[index]),
                    None => format!("{path}[{index}]"),
                };
                collect(item, path, leaves);
            }
        }
        value => {
            leaves.insert(path, value.to_string());
        }
    }
}

/// The names of list items, when every item has its own.
fn item_names(items: &[Value]) -> Option<Vec<&str>> {
    let names: Option<Vec<&str>> = items
        .iter()
        .map(|item| {
            item.get("name")
                .and_then(Value::as_str)
                .filter(|name| !name.contains(']'))
        })
        .collect();
    names.filter(|names| names.iter().collect::<BTreeSet<_>>().len() == names.len())
}

/// What a comparison may show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Exposure {
    Full,
    /// `data` and `stringData` of a Secret are withheld.
    Secret,
    /// Helm values: fields with a sensitive name, or with a credential in their text.
    Values,
}

/// Differing scalar fields, in document order. An added or removed subtree lists its scalars. A
/// value that is withheld on one side is left out, because nothing says that it differs.
pub(super) fn diff(left: &Value, right: &Value, exposure: Exposure) -> Vec<ManifestFieldChange> {
    let mut changes = Vec::new();
    walk(
        Some(left),
        Some(right),
        &Place {
            path: String::new(),
            hidden: false,
        },
        exposure,
        &mut changes,
    );
    changes
}

struct Place {
    path: String,
    hidden: bool,
}

impl Place {
    fn key(&self, key: &str, exposure: Exposure) -> Self {
        let hidden = self.hidden
            || match exposure {
                Exposure::Full => false,
                Exposure::Secret => {
                    self.path.is_empty() && matches!(key, "data" | "stringData")
                        || key == "kubectl.kubernetes.io/last-applied-configuration"
                }
                Exposure::Values => is_sensitive_name(key),
            };
        Self {
            path: child_path(&self.path, key),
            hidden,
        }
    }

    fn item(&self, label: &str, exposure: Exposure) -> Self {
        Self {
            path: format!("{}[{label}]", self.path),
            hidden: self.hidden || exposure == Exposure::Values && is_sensitive_name(label),
        }
    }
}

fn walk(
    left: Option<&Value>,
    right: Option<&Value>,
    place: &Place,
    exposure: Exposure,
    changes: &mut Vec<ManifestFieldChange>,
) {
    if left == right {
        return;
    }
    if let (Some(left), Some(right)) = (left, right)
        && (is_withheld(left) || is_withheld(right))
    {
        return;
    }
    let map = |side: Option<&Value>| side.is_none_or(Value::is_object);
    let list = |side: Option<&Value>| side.is_none_or(Value::is_array);
    let filled = [left, right].into_iter().flatten().any(|side| match side {
        Value::Object(map) => !map.is_empty(),
        Value::Array(items) => !items.is_empty(),
        _ => false,
    });
    if filled && map(left) && map(right) {
        let empty = Map::new();
        let left = left.and_then(Value::as_object).unwrap_or(&empty);
        let right = right.and_then(Value::as_object).unwrap_or(&empty);
        let mut keys: Vec<&String> = left.keys().collect();
        keys.extend(right.keys().filter(|key| !left.contains_key(*key)));
        for key in keys {
            let place = place.key(key, exposure);
            walk(left.get(key), right.get(key), &place, exposure, changes);
        }
        return;
    }
    if filled && list(left) && list(right) {
        let left = left
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        let right = right
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        walk_lists(left, right, place, exposure, changes);
        return;
    }
    if filled {
        // Another type replaced this value. As one text, its fields would escape the rules by name.
        walk(left, None, place, exposure, changes);
        walk(None, right, place, exposure, changes);
        return;
    }
    let text = |side: Option<&Value>| side.map(Value::to_string);
    let (left, right) = (text(left), text(right));
    let credential = exposure == Exposure::Values
        && [&left, &right]
            .into_iter()
            .flatten()
            .any(|text| redact_sensitive_detail(text) != *text);
    let redacted = place.hidden || credential;
    changes.push(ManifestFieldChange {
        path: place.path.clone(),
        left: left.filter(|_| !redacted),
        right: right.filter(|_| !redacted),
        redacted,
    });
}

fn walk_lists(
    left: &[Value],
    right: &[Value],
    place: &Place,
    exposure: Exposure,
    changes: &mut Vec<ManifestFieldChange>,
) {
    let (Some(left_names), Some(right_names)) = (item_names(left), item_names(right)) else {
        for index in 0..left.len().max(right.len()) {
            let place = place.item(&index.to_string(), exposure);
            walk(left.get(index), right.get(index), &place, exposure, changes);
        }
        return;
    };
    let mut names = left_names.clone();
    names.extend(right_names.iter().filter(|name| !left_names.contains(name)));
    for name in names {
        walk(
            named(left, name),
            named(right, name),
            &place.item(&format!("name={name}"), exposure),
            exposure,
            changes,
        );
    }
    let sorted = |names: &[&str]| {
        names
            .iter()
            .copied()
            .map(str::to_owned)
            .collect::<BTreeSet<_>>()
    };
    if left_names != right_names && sorted(&left_names) == sorted(&right_names) {
        let order = |names: &[&str]| Some(Value::from(names.to_vec()).to_string());
        changes.push(ManifestFieldChange {
            path: place.path.clone(),
            left: order(&left_names).filter(|_| !place.hidden),
            right: order(&right_names).filter(|_| !place.hidden),
            redacted: place.hidden,
        });
    }
}

fn named<'a>(items: &'a [Value], name: &str) -> Option<&'a Value> {
    items
        .iter()
        .find(|item| item.get("name").and_then(Value::as_str) == Some(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn named_items_are_matched_by_name_and_a_new_order_is_a_change() {
        let left = json!({"c": [{"name": "a", "image": "x:1"}, {"name": "b"}]});
        let right = json!({"c": [{"name": "b"}, {"name": "a", "image": "x:2"}]});
        let changes = diff(&left, &right, Exposure::Full);
        let paths: Vec<_> = changes.iter().map(|change| change.path.as_str()).collect();
        assert_eq!(paths, ["c[name=a].image", "c"]);
        assert_eq!(changes[0].left.as_deref(), Some("\"x:1\""));
    }

    #[test]
    fn sensitive_values_are_never_shown_not_even_in_an_added_subtree() {
        let left = json!({"replicas": 1, "url": "https://user:hunter2@example.com/"});
        let right = json!({
            "replicas": 2,
            "url": "https://example.com/",
            "db": {"adminPassword": "hunter2", "nested": {"token": {"value": "hunter2"}}},
            "env": [{"name": "API_TOKEN", "value": "hunter2"}],
        });
        let changes = diff(&left, &right, Exposure::Values);
        assert!(!format!("{changes:?}").contains("hunter2"));
        let shown: Vec<_> = changes
            .iter()
            .filter(|change| !change.redacted)
            .map(|change| change.path.as_str())
            .collect();
        assert_eq!(shown, ["replicas"]);
    }

    // Failure mode: `database` as one JSON text, where no rule sees `auth.user`.
    #[test]
    fn a_value_replaced_by_a_map_or_a_list_lists_every_field_by_its_path() {
        let plain = json!({"database": "x"});
        for (filled, expected) in [
            (
                json!({"database": {"auth": {"user": "hunter2"}, "port": 1}}),
                vec![
                    ("database", false),
                    ("database.auth.user", true),
                    ("database.port", false),
                ],
            ),
            (
                json!({"database": [{"token": "hunter2"}, {"host": "a"}]}),
                vec![
                    ("database", false),
                    ("database[0].token", true),
                    ("database[1].host", false),
                ],
            ),
            (
                json!({"database": [{"name": "API_KEY", "value": "hunter2"}]}),
                vec![
                    ("database", false),
                    ("database[name=API_KEY].name", true),
                    ("database[name=API_KEY].value", true),
                ],
            ),
        ] {
            for (left, right) in [(&plain, &filled), (&filled, &plain)] {
                let changes = diff(left, right, Exposure::Values);
                assert!(!format!("{changes:?}").contains("hunter2"), "{changes:?}");
                let mut found: Vec<_> = changes
                    .iter()
                    .map(|change| (change.path.as_str(), change.redacted))
                    .collect();
                found.sort_unstable();
                assert_eq!(found, expected);
                // Each change has the value of the one side that holds it.
                assert!(
                    changes
                        .iter()
                        .all(|change| change.left.is_none() || change.right.is_none())
                );
            }
        }
    }

    #[test]
    fn a_map_replaced_by_a_list_or_an_empty_value_lists_its_fields() {
        let map = json!({"a": {"auth": {"user": "hunter2"}, "b": 1}});
        for other in [
            json!({"a": [{"b": 1}]}),
            json!({"a": []}),
            json!({"a": null}),
        ] {
            for (left, right) in [(&map, &other), (&other, &map)] {
                let changes = diff(left, right, Exposure::Values);
                assert!(!format!("{changes:?}").contains("hunter2"), "{changes:?}");
                let paths: BTreeSet<_> = changes.iter().map(|change| &change.path).collect();
                assert_eq!(paths.len(), 3, "{changes:?}");
                assert!(paths.iter().any(|path| *path == "a.auth.user"));
            }
        }
    }

    #[test]
    fn secret_data_is_reported_as_changed_without_its_value() {
        let secret =
            |value: &str| json!({"kind": "Secret", "stringData": {"a": value}, "type": "x"});
        let changes = diff(&secret("one"), &secret("two"), Exposure::Secret);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].path, "stringData.a");
        assert!(changes[0].redacted && changes[0].left.is_none() && changes[0].right.is_none());
    }

    #[test]
    fn a_path_finds_its_value_and_its_field_manager() {
        let path = parse_path("spec.containers[name=api].image").unwrap();
        let object = json!({"spec": {"containers": [{"name": "api", "image": "x"}]}});
        assert_eq!(find(&object, &path), Some(&json!("x")));
        let owned = json!({"f:spec": {"f:containers": {"k:{\"name\":\"api\"}": {"f:image": {}}}}});
        assert!(owns(&owned, &path));
        assert!(!owns(&json!({"f:spec": {"f:replicas": {}}}), &path));
        let quoted = parse_path("metadata.annotations[\"a.b/c\"]").unwrap();
        assert_eq!(quoted[2], Step::Key("a.b/c".into()));
    }
}
