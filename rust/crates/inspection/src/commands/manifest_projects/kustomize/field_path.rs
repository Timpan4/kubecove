//! Walks kustomize field specs such as `spec/template/spec/containers[]/image`.

use super::yaml::MAX_DEPTH;
use serde_json::{Map, Value};

/// A safe sentence for a diagnostic.
pub(super) type Problem = &'static str;

const NOT_A_CONTAINER: Problem =
    "A field on the way to the one kustomize changes is neither a map nor a list.";

/// What to create when the last field is missing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Create {
    Never,
    /// The setter gets a null and has to replace it.
    Scalar,
    Map,
}

/// Splits at `delimiter`, unless a backslash comes before it.
pub(super) fn split_path(path: &str, delimiter: char) -> Vec<String> {
    let path = path.strip_prefix(delimiter).unwrap_or(path);
    let mut parts: Vec<String> = Vec::new();
    let mut continues = false;
    for part in path.split(delimiter) {
        if continues && let Some(last) = parts.last_mut() {
            last.pop();
            last.push(delimiter);
            last.push_str(part);
        } else {
            parts.push(part.to_owned());
        }
        continues = part.ends_with('\\');
    }
    parts
}

/// Calls `set` for every value at `path`. Lists on the way are searched element by element.
pub(super) fn visit(
    value: &mut Value,
    path: &str,
    create: Create,
    set: &mut dyn FnMut(&mut Value) -> Result<(), Problem>,
) -> Result<(), Problem> {
    let parts = split_path(path, '/');
    if parts.len() > MAX_DEPTH / 2 {
        return Err("The field path has too many parts.");
    }
    visit_parts(value, &parts, create, set)
}

fn visit_parts(
    value: &mut Value,
    parts: &[String],
    create: Create,
    set: &mut dyn FnMut(&mut Value) -> Result<(), Problem>,
) -> Result<(), Problem> {
    let Some((part, rest)) = parts.split_first() else {
        return set(value);
    };
    let fields = match value {
        Value::Null => return Ok(()),
        Value::Array(items) => {
            for item in items {
                visit_parts(item, parts, create, set)?;
            }
            return Ok(());
        }
        Value::Object(fields) => fields,
        _ => return Err(NOT_A_CONTAINER),
    };

    let (name, is_list) = part
        .strip_suffix("[]")
        .map_or((part.as_str(), false), |name| (name, true));
    if name.is_empty() {
        return Err("The field path has an empty part.");
    }
    let creates = create != Create::Never && !is_list;
    if creates && !fields.contains_key(name) {
        fields.insert(name.to_owned(), Value::Null);
    }
    let Some(field) = fields.get_mut(name) else {
        return Ok(());
    };
    if field.is_null() {
        if is_list {
            *field = Value::Array(Vec::new());
        } else if creates && !(rest.is_empty() && create == Create::Scalar) {
            *field = Value::Object(Map::new());
        }
    }
    visit_parts(field, rest, create, set)
}
