//! The dotted paths of `replacements`, such as `spec.containers.[name=web].image`.
//!
//! Reading follows `PathGetter` and writing follows `PathMatcher` in `kyaml/yaml` of kustomize
//! v5.8.1. They differ on purpose: only a target can use `*`, and it reads `[name=web]` as a
//! regular expression.

use super::field_path::{Problem, split_path};
use super::selector::compile;
use super::yaml::{MAX_DEPTH, plain_scalar, scalar_text};
use serde_json::{Map, Value};

const NOT_A_LIST: Problem = "The field path looks for a list entry in a field that is not a list.";
const NOT_A_MAP: Problem = "The field path goes through a field that is not a map.";
const BAD_ENTRY: Problem = "A list entry in a field path must have the form [field=value].";

/// Splits at dots. A part in brackets keeps its dots.
pub(super) fn split(path: &str) -> Result<Vec<String>, Problem> {
    let mut parts = Vec::new();
    let mut pieces = split_path(path, '.').into_iter();
    while let Some(piece) = pieces.next() {
        if !piece.starts_with('[') || piece.ends_with(']') {
            parts.push(piece);
            continue;
        }
        let mut bracketed = piece;
        for next in pieces.by_ref() {
            bracketed.push('.');
            bracketed.push_str(&next);
            if next.ends_with(']') {
                break;
            }
        }
        parts.push(if bracketed.contains('=') {
            bracketed
        } else {
            bracketed.trim_matches(['[', ']']).to_owned()
        });
    }
    if parts.len() > MAX_DEPTH / 2 {
        return Err("The field path has too many parts.");
    }
    Ok(parts)
}

fn entry_index(part: &str) -> Option<usize> {
    part.parse().ok()
}

fn is_entry(part: &str) -> bool {
    part.starts_with('[') && part.ends_with(']')
}

fn entry_term(part: &str) -> Result<(&str, &str), Problem> {
    part.strip_prefix('[')
        .and_then(|part| part.strip_suffix(']'))
        .and_then(|part| part.split_once('='))
        .ok_or(BAD_ENTRY)
}

enum Step<'p> {
    Field(&'p str),
    Entry(usize),
}

fn step<'p>(value: &Value, part: &'p str) -> Result<Option<Step<'p>>, Problem> {
    let items = || value.as_array().ok_or(NOT_A_LIST);
    if let Some(index) = entry_index(part) {
        return Ok((index < items()?.len()).then_some(Step::Entry(index)));
    }
    if part == "-" {
        return Ok(items()?.len().checked_sub(1).map(Step::Entry));
    }
    if part == "*" {
        return Err("The field path of a source cannot use *.");
    }
    if is_entry(part) {
        let (name, wanted) = entry_term(part)?;
        let is_wanted = |entry: &Value| {
            let field = if name.is_empty() {
                Some(entry)
            } else {
                entry.get(name)
            };
            field.is_some_and(|field| scalar_text(field) == wanted)
        };
        return Ok(items()?.iter().position(is_wanted).map(Step::Entry));
    }
    match value {
        Value::Null => Ok(None),
        Value::Object(fields) => Ok(fields.contains_key(part).then_some(Step::Field(part))),
        _ => Err(NOT_A_MAP),
    }
}

/// The value at `parts`, if there is one.
pub(super) fn get<'a>(
    mut value: &'a Value,
    parts: &[String],
) -> Result<Option<&'a Value>, Problem> {
    for part in clean(parts) {
        let next = match step(value, part)? {
            Some(Step::Field(field)) => value.get(field),
            Some(Step::Entry(index)) => value.get(index),
            None => None,
        };
        match next {
            Some(next) => value = next,
            None => return Ok(None),
        }
    }
    Ok(Some(value))
}

pub(super) fn get_mut<'a>(
    mut value: &'a mut Value,
    parts: &[String],
) -> Result<Option<&'a mut Value>, Problem> {
    for part in clean(parts) {
        let next = match step(value, part)? {
            Some(Step::Field(field)) => value.get_mut(field),
            Some(Step::Entry(index)) => value.get_mut(index),
            None => None,
        };
        match next {
            Some(next) => value = next,
            None => return Ok(None),
        }
    }
    Ok(Some(value))
}

fn clean(parts: &[String]) -> impl Iterator<Item = &str> {
    parts
        .iter()
        .map(|part| part.trim())
        .filter(|part| !part.is_empty())
}

/// Gets a value to change, and whether it was just created and has no type of its own yet.
pub(super) type Setter<'a> = dyn FnMut(&mut Value, bool) -> Result<(), Problem> + 'a;

/// Calls the setter for every value at a path.
pub(super) struct Matcher<'a> {
    /// The empty value to create at the end of a missing path. `None` creates nothing.
    creates: Option<Value>,
    set: &'a mut Setter<'a>,
    found: usize,
}

impl<'a> Matcher<'a> {
    /// `like` is the new value when missing fields are to be created.
    pub(super) fn new(like: Option<&Value>, set: &'a mut Setter<'a>) -> Self {
        let creates = like.map(|value| match value {
            Value::Array(_) => Value::Array(Vec::new()),
            Value::Object(_) => Value::Object(Map::new()),
            _ => Value::Null,
        });
        Self {
            creates,
            set,
            found: 0,
        }
    }

    pub(super) fn apply(mut self, value: &mut Value, parts: &[String]) -> Result<(), Problem> {
        self.walk(value, parts, false)?;
        if self.found == 0 {
            return Err("The target does not have the field that the replacement writes to.");
        }
        Ok(())
    }

    fn walk(&mut self, value: &mut Value, parts: &[String], is_new: bool) -> Result<(), Problem> {
        let Some((part, rest)) = parts.split_first() else {
            self.found += 1;
            return (self.set)(value, is_new);
        };
        if let Some(index) = entry_index(part) {
            let items = value.as_array_mut().ok_or(NOT_A_LIST)?;
            let is_new = index == items.len() && self.creates.is_some();
            if is_new {
                items.push(self.empty_parent(rest));
            }
            let item = items
                .get_mut(index)
                .ok_or("The field path uses a list index that does not exist.")?;
            return self.walk(item, rest, is_new);
        }
        if is_entry(part) {
            return self.walk_entries(value, part, rest);
        }
        if part == "*" {
            for item in value.as_array_mut().ok_or(NOT_A_LIST)? {
                self.walk(item, rest, false)?;
            }
            return Ok(());
        }
        self.walk_field(value, part, rest)
    }

    fn walk_field(
        &mut self,
        value: &mut Value,
        name: &str,
        rest: &[String],
    ) -> Result<(), Problem> {
        if name.is_empty() {
            return Err("The field path has an empty part.");
        }
        let fields = match value {
            Value::Object(fields) => fields,
            Value::Null if self.creates.is_none() => return Ok(()),
            _ => return Err(NOT_A_MAP),
        };
        let is_new = !fields.contains_key(name);
        if is_new {
            if self.creates.is_none() {
                return Ok(());
            }
            fields.insert(name.to_owned(), self.empty_parent(rest));
        }
        let Some(field) = fields.get_mut(name) else {
            return Ok(());
        };
        if !rest.is_empty() && !matches!(field, Value::Null | Value::Object(_) | Value::Array(_)) {
            // Kustomize changes a copy of the text here and then drops it.
            return Err("Kustomize cannot write into text behind a pattern or a wildcard.");
        }
        self.walk(field, rest, is_new)
    }

    /// `[name=web]`, or `[=text]` for a list of scalars.
    fn walk_entries(
        &mut self,
        value: &mut Value,
        part: &str,
        rest: &[String],
    ) -> Result<(), Problem> {
        let (name, pattern) = entry_term(part)?;
        let wanted = compile(pattern).ok_or("The field path has an invalid pattern.")?;
        let is_scalar_list = name.is_empty();
        if is_scalar_list && !rest.is_empty() {
            return Err("A [=value] entry must be the end of a field path.");
        }
        let items = value.as_array_mut().ok_or(NOT_A_LIST)?;
        let found_before = self.found;
        for item in items.iter_mut() {
            let field = if is_scalar_list {
                Some(&*item)
            } else {
                item.get(name)
            };
            if field.is_some_and(|field| wanted.is_match(&scalar_text(field))) {
                self.walk(item, rest, false)?;
            }
        }
        if self.found > found_before || self.creates.is_none() {
            return Ok(());
        }

        let text = plain_scalar(pattern);
        let mut item = if is_scalar_list {
            text
        } else {
            Value::Object(Map::from_iter([(name.to_owned(), text)]))
        };
        self.walk(&mut item, rest, is_scalar_list)?;
        items.push(item);
        Ok(())
    }

    /// What the rest of the path needs to continue.
    fn empty_parent(&self, rest: &[String]) -> Value {
        match rest.first() {
            None => self.creates.clone().unwrap_or(Value::Null),
            Some(next) if is_entry(next) || entry_index(next).is_some() => Value::Array(Vec::new()),
            Some(_) => Value::Object(Map::new()),
        }
    }
}
