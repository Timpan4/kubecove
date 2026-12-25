//! Reads YAML into JSON values and finds lines. Nothing here quotes file content in a message.

use crate::commands::helpers::{YamlBudget, YamlReadError, parse_yaml};
use crate::models::ManifestDiagnosticCode as Code;
use serde_json::{Map, Number, Value};
use serde_yaml::Value as Yaml;

/// Deeper values could exhaust the stack when they are copied or dropped.
pub(super) const MAX_DEPTH: usize = 160;
const INVALID: &str = "The file is not valid YAML.";
/// Integers above this are not exact as a 64-bit float.
const MAX_EXACT_FLOAT: f64 = 9_007_199_254_740_992.0;

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Document {
    /// The first line with content, from 1.
    pub line: u32,
    pub value: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct YamlFailure {
    pub code: Code,
    pub line: u32,
    pub message: &'static str,
}

/// Every document with content. Empty documents are skipped.
pub(super) fn parse_documents(
    text: &str,
    budget: &mut YamlBudget,
) -> Result<Vec<Document>, YamlFailure> {
    let mut documents = Vec::new();
    for (first_line, chunk) in split_documents(text) {
        let Some(offset) = chunk.lines().position(has_content) else {
            continue;
        };
        let line = first_line + line_number(offset);
        let failure = |message| YamlFailure {
            code: Code::YamlError,
            line,
            message,
        };

        let parsed = parse_yaml(&chunk, budget).map_err(|error| match error {
            YamlReadError::TooLarge => YamlFailure {
                code: Code::LimitExceeded,
                line,
                message: "The YAML expands to more data than KubeCove reads.",
            },
            YamlReadError::Invalid(error) => YamlFailure {
                line: error.location().map_or(line, |location| {
                    first_line + line_number(location.line().saturating_sub(1))
                }),
                ..failure(INVALID)
            },
        })?;
        let [mut yaml] = <[Yaml; 1]>::try_from(parsed).map_err(|_| failure(INVALID))?;
        yaml.apply_merge()
            .map_err(|_| failure("The document has a merge key that cannot be resolved."))?;

        let value = to_json(yaml).map_err(failure)?;
        if value.is_null() {
            continue;
        }
        documents.push(Document { line, value });
    }
    Ok(documents)
}

fn line_number(offset: usize) -> u32 {
    u32::try_from(offset).unwrap_or(u32::MAX)
}

fn has_content(line: &str) -> bool {
    let trimmed = line.trim();
    !(trimmed.is_empty() || trimmed.starts_with('#') || trimmed == "..." || line.starts_with('%'))
}

/// Splits at `---` in the first column, which always ends a document. Each part keeps its line
/// numbers, and content after the marker stays in place.
fn split_documents(text: &str) -> Vec<(u32, String)> {
    let mut parts = Vec::new();
    let mut first_line = 1;
    let mut part = String::new();
    for (index, line) in text.split_inclusive('\n').enumerate() {
        let rest = line.strip_prefix("---");
        match rest {
            Some(rest) if rest.is_empty() || rest.starts_with(char::is_whitespace) => {
                parts.push((first_line, std::mem::take(&mut part)));
                first_line = line_number(index + 1);
                part.push_str("   ");
                part.push_str(rest);
            }
            // A directive belongs to the document after it and is of no use here.
            _ if line.starts_with('%') && part.lines().all(|line| !has_content(line)) => {
                part.push('\n');
            }
            _ => part.push_str(line),
        }
    }
    parts.push((first_line, part));
    parts
}

fn to_json(yaml: Yaml) -> Result<Value, &'static str> {
    Ok(match yaml {
        Yaml::Null => Value::Null,
        Yaml::Bool(value) => Value::Bool(value),
        Yaml::Number(number) => Value::Number(to_number(&number)?),
        Yaml::String(text) => Value::String(text),
        Yaml::Sequence(items) => {
            Value::Array(items.into_iter().map(to_json).collect::<Result<_, _>>()?)
        }
        Yaml::Mapping(entries) => {
            let mut object = Map::new();
            for (key, value) in entries {
                let key = match to_json(key)? {
                    Value::Array(_) | Value::Object(_) => {
                        return Err("The document has a key that is not a scalar.");
                    }
                    scalar => scalar_text(&scalar),
                };
                object.insert(key, to_json(value)?);
            }
            Value::Object(object)
        }
        Yaml::Tagged(_) => return Err("The document has a custom YAML tag."),
    })
}

/// Kustomize writes `1.0` as `1`, so an integral float becomes an integer.
fn to_number(number: &serde_yaml::Number) -> Result<Number, &'static str> {
    if let Some(value) = number.as_u64() {
        return Ok(value.into());
    }
    if let Some(value) = number.as_i64() {
        return Ok(value.into());
    }
    number
        .as_f64()
        .and_then(float_number)
        .ok_or("The document has a number that JSON cannot hold.")
}

fn float_number(value: f64) -> Option<Number> {
    if value.fract() == 0.0 && value.abs() < MAX_EXACT_FLOAT {
        return Some((value as i64).into());
    }
    Number::from_f64(value)
}

/// The text of a scalar as YAML holds it. Lists and maps have none.
pub(super) fn scalar_text(value: &Value) -> String {
    match value {
        Value::Null => "null".into(),
        Value::Bool(value) => value.to_string(),
        Value::Number(value) => value.to_string(),
        Value::String(value) => value.clone(),
        Value::Array(_) | Value::Object(_) => String::new(),
    }
}

/// How YAML reads `text` without quotes.
pub(super) fn plain_scalar(text: &str) -> Value {
    match text {
        "~" | "null" | "Null" | "NULL" => return Value::Null,
        "true" | "True" | "TRUE" => return Value::Bool(true),
        "false" | "False" | "FALSE" => return Value::Bool(false),
        _ => {}
    }
    plain_number(text).map_or_else(|| Value::String(text.to_owned()), Value::Number)
}

fn plain_number(text: &str) -> Option<Number> {
    let digits = text.strip_prefix(['-', '+']).unwrap_or(text);
    if digits.is_empty()
        || !digits.starts_with(|first: char| first.is_ascii_digit() || first == '.')
    {
        return None;
    }
    if digits.bytes().all(|byte| byte.is_ascii_digit()) {
        if digits.len() > 1 && digits.starts_with('0') {
            return None;
        }
        let unsigned = text.strip_prefix('+').unwrap_or(text);
        return unsigned
            .parse::<i64>()
            .map(Number::from)
            .or_else(|_| unsigned.parse::<u64>().map(Number::from))
            .ok();
    }
    let is_float = digits
        .bytes()
        .all(|byte| byte.is_ascii_digit() || matches!(byte, b'.' | b'e' | b'E' | b'+' | b'-'))
        && digits.bytes().any(|byte| byte.is_ascii_digit());
    if !is_float {
        return None;
    }
    text.parse::<f64>().ok().and_then(float_number)
}

/// Levels of nesting. A scalar has one.
pub(super) fn depth(value: &Value) -> usize {
    1 + match value {
        Value::Array(items) => items.iter().map(depth).max().unwrap_or(0),
        Value::Object(fields) => fields.values().map(depth).max().unwrap_or(0),
        _ => 0,
    }
}

/// Roughly the bytes a copy costs.
pub(super) fn size(value: &Value) -> usize {
    match value {
        Value::Null | Value::Bool(_) | Value::Number(_) => 16,
        Value::String(text) => 16 + text.len(),
        Value::Array(items) => 16 + items.iter().map(size).sum::<usize>(),
        Value::Object(fields) => {
            16 + fields
                .iter()
                .map(|(key, value)| key.len() + size(value))
                .sum::<usize>()
        }
    }
}

/// JSON the way Go's `encoding/json` writes it: sorted keys and HTML characters escaped.
pub(super) fn go_json(value: &Value) -> String {
    escape_html(&sorted(value).to_string())
}

/// Like `go_json`, indented by two spaces.
pub(super) fn go_json_pretty(value: &Value) -> String {
    escape_html(&format!("{:#}", sorted(value)))
}

/// `serde_json` can keep insertion order, depending on the features of the whole build.
fn sorted(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(sorted).collect()),
        Value::Object(fields) => {
            let mut entries: Vec<_> = fields.iter().collect();
            entries.sort_unstable_by_key(|(key, _)| *key);
            Value::Object(
                entries
                    .into_iter()
                    .map(|(key, value)| (key.clone(), sorted(value)))
                    .collect(),
            )
        }
        scalar => scalar.clone(),
    }
}

/// These characters only occur inside strings, so replacing them in the text is safe.
fn escape_html(json: &str) -> String {
    let mut escaped = String::with_capacity(json.len());
    for character in json.chars() {
        match character {
            '<' => escaped.push_str("\\u003c"),
            '>' => escaped.push_str("\\u003e"),
            '&' => escaped.push_str("\\u0026"),
            '\u{2028}' => escaped.push_str("\\u2028"),
            '\u{2029}' => escaped.push_str("\\u2029"),
            other => escaped.push(other),
        }
    }
    escaped
}

/// The line of a top-level field.
pub(super) fn field_line(text: &str, field: &str) -> Option<u32> {
    text.lines()
        .position(|line| {
            let line = line.trim_start_matches('\u{feff}');
            [
                field.to_owned(),
                format!("\"{field}\""),
                format!("'{field}'"),
            ]
            .iter()
            .any(|name| {
                line.strip_prefix(name.as_str())
                    .is_some_and(|rest| rest.trim_start().starts_with(':'))
            })
        })
        .map(|index| line_number(index + 1))
}

/// The line of one entry in a top-level list. Falls back to the field for flow style.
pub(super) fn item_line(text: &str, field: &str, index: usize) -> Option<u32> {
    let start = field_line(text, field)?;
    let mut item_indent = None;
    let mut seen = 0;
    for (offset, line) in text.lines().enumerate().skip(start as usize) {
        let content = line.trim_start();
        if content.is_empty() || content.starts_with('#') {
            continue;
        }
        let indent = line.len() - content.len();
        let is_item = content == "-" || content.starts_with("- ");
        let expected = *item_indent.get_or_insert(indent);
        if indent < expected || (indent == expected && !is_item) {
            break;
        }
        if indent == expected {
            if seen == index {
                return Some(line_number(offset + 1));
            }
            seen += 1;
        }
    }
    Some(start)
}
