//! JSON patches (RFC 6902), with the extras of `evanphx/json-patch` v4.13.0 that kustomize uses:
//! `replace` adds a missing map key, and a negative index counts from the end.

use super::field_path::Problem;
use super::resource::{holds_secret_value, is_withheld_place};
use super::yaml::{MAX_DEPTH, depth, size};
use serde_json::Value;

/// `copy` can double an object with every step.
const MAX_COPIED_BYTES: usize = 8 * 1024 * 1024;

const NO_PARENT: Problem = "The JSON patch names a path that the object does not have.";
const BAD_INDEX: Problem = "The JSON patch uses a list index that does not exist.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Add,
    Remove,
    Replace,
    Move,
    Copy,
    Test,
}

#[derive(Debug)]
pub(super) struct Operation {
    action: Action,
    path: Vec<String>,
    from: Vec<String>,
    value: Value,
}

pub(super) fn parse(patch: &Value) -> Result<Vec<Operation>, Problem> {
    let Value::Array(items) = patch else {
        return Err("A JSON patch must be a list of operations.");
    };
    items.iter().map(parse_operation).collect()
}

fn parse_operation(item: &Value) -> Result<Operation, Problem> {
    let text = |field| item.get(field).and_then(Value::as_str);
    let action = match text("op") {
        Some("add") => Action::Add,
        Some("remove") => Action::Remove,
        Some("replace") => Action::Replace,
        Some("move") => Action::Move,
        Some("copy") => Action::Copy,
        Some("test") => Action::Test,
        _ => return Err("A JSON patch operation has no known op."),
    };
    let path = text("path").ok_or("A JSON patch operation has no path.")?;
    let from = match action {
        Action::Move | Action::Copy => {
            text("from").ok_or("A JSON patch move or copy has no from.")?
        }
        _ => "",
    };
    Ok(Operation {
        action,
        path: pointer(path),
        from: pointer(from),
        value: item.get("value").cloned().unwrap_or(Value::Null),
    })
}

/// Kustomize drops what comes before the first slash.
fn pointer(path: &str) -> Vec<String> {
    path.split('/')
        .skip(1)
        .map(|part| part.replace("~1", "/").replace("~0", "~"))
        .collect()
}

/// Changes `object` step by step. After an error it is only partly changed, so the caller works
/// on a copy.
pub(super) fn apply(
    object: &mut Value,
    operations: &[Operation],
    is_secret: bool,
) -> Result<(), Problem> {
    let mut copied = 0;
    for operation in operations {
        let Operation {
            action,
            path,
            from,
            value,
        } = operation;
        if is_secret
            && matches!(action, Action::Move | Action::Copy)
            && holds_secret_value(from)
            && !is_withheld_place(path)
        {
            return Err("KubeCove does not copy a Secret value to a field that it would show.");
        }
        match action {
            Action::Add => add(object, path, value.clone())?,
            Action::Remove => {
                remove(object, path)?;
            }
            Action::Replace if path.is_empty() => {
                if !value.is_object() {
                    return Err("A JSON patch can only replace the object with another object.");
                }
                *object = value.clone();
            }
            Action::Replace => replace(object, path, value.clone())?,
            Action::Move => {
                let moved = remove(object, from)?;
                add(object, path, moved)?;
            }
            Action::Copy => {
                let source = get(object, from)?.cloned().unwrap_or(Value::Null);
                copied += size(&source);
                if copied > MAX_COPIED_BYTES {
                    return Err("The JSON patch copies too much data.");
                }
                add(object, path, source)?;
            }
            Action::Test => {
                let found = if path.is_empty() {
                    Some(&*object)
                } else {
                    get(object, path)?
                };
                if found.unwrap_or(&Value::Null) != value {
                    return Err("A test in the JSON patch does not hold for the object.");
                }
            }
        }
    }
    Ok(())
}

/// The map or list that holds the last part of `path`.
fn parent<'a, 'p>(
    object: &'a mut Value,
    path: &'p [String],
) -> Result<(&'a mut Value, &'p str), Problem> {
    let (last, parts) = path.split_last().ok_or(NO_PARENT)?;
    let mut current = object;
    for part in parts {
        current = match current {
            Value::Object(fields) => fields.get_mut(part).ok_or(NO_PARENT)?,
            Value::Array(items) => {
                let index = index_of(part, items.len())?;
                items.get_mut(index).ok_or(BAD_INDEX)?
            }
            _ => return Err(NO_PARENT),
        };
    }
    if current.is_object() || current.is_array() {
        Ok((current, last.as_str()))
    } else {
        Err(NO_PARENT)
    }
}

/// `length` is one past the last index that is allowed.
fn index_of(part: &str, length: usize) -> Result<usize, Problem> {
    let index: i64 = part.parse().map_err(|_| BAD_INDEX)?;
    let distance = usize::try_from(index.unsigned_abs()).map_err(|_| BAD_INDEX)?;
    let found = if index < 0 {
        length.checked_sub(distance)
    } else {
        Some(distance)
    };
    found.filter(|index| *index < length).ok_or(BAD_INDEX)
}

fn get<'a>(object: &'a mut Value, path: &[String]) -> Result<Option<&'a Value>, Problem> {
    let (parent, last) = parent(object, path)?;
    match parent {
        Value::Array(items) => {
            let index = index_of(last, items.len())?;
            Ok(items.get(index))
        }
        other => Ok(other.get(last)),
    }
}

fn check_depth(path: &[String], value: &Value) -> Result<(), Problem> {
    if path.len() + depth(value) > MAX_DEPTH {
        return Err("The JSON patch nests values too deeply.");
    }
    Ok(())
}

fn add(object: &mut Value, path: &[String], value: Value) -> Result<(), Problem> {
    check_depth(path, &value)?;
    match parent(object, path)? {
        (Value::Array(items), "-") => items.push(value),
        (Value::Array(items), last) => {
            let index = index_of(last, items.len() + 1)?;
            items.insert(index, value);
        }
        (Value::Object(fields), last) => {
            fields.insert(last.to_owned(), value);
        }
        _ => return Err(NO_PARENT),
    }
    Ok(())
}

fn replace(object: &mut Value, path: &[String], value: Value) -> Result<(), Problem> {
    check_depth(path, &value)?;
    match parent(object, path)? {
        (Value::Array(items), last) => {
            let index = index_of(last, items.len())?;
            items[index] = value;
        }
        (Value::Object(fields), last) => {
            fields.insert(last.to_owned(), value);
        }
        _ => return Err(NO_PARENT),
    }
    Ok(())
}

fn remove(object: &mut Value, path: &[String]) -> Result<Value, Problem> {
    match parent(object, path)? {
        (Value::Array(items), last) => {
            let index = index_of(last, items.len())?;
            Ok(items.remove(index))
        }
        (Value::Object(fields), last) => fields
            .remove(last)
            .ok_or("The JSON patch removes a field that the object does not have."),
        _ => Err(NO_PARENT),
    }
}
