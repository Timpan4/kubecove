//! The part of `JSONPath` that `additionalPrinterColumns` use: dotted fields,
//! quoted keys, array indexes and an equality filter such as
//! `.status.conditions[?(@.type=="Ready")].status`. Anything else does not
//! parse, so its column stays empty instead of showing a guess.

use serde_json::Value;

const MAX_PATH_BYTES: usize = 512;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Step {
    Field(String),
    /// A negative index counts from the end.
    Index(i64),
    /// Array items whose text at `path` equals `value`.
    Matching {
        path: Vec<String>,
        value: String,
    },
}

/// The steps of `path`, or `None` when it uses more than the supported subset.
pub(super) fn parse(path: &str) -> Option<Vec<Step>> {
    let path = path.trim();
    if path.is_empty() || path.len() > MAX_PATH_BYTES {
        return None;
    }

    let mut steps = Vec::new();
    let mut rest = path;
    while !rest.is_empty() {
        if let Some(field) = rest.strip_prefix('.') {
            let name;
            (name, rest) = field_name(field)?;
            steps.push(Step::Field(name));
            continue;
        }
        let bracketed = rest.strip_prefix('[')?;
        if let Some(key) = bracketed.strip_prefix('\'') {
            let keys;
            (keys, rest) = key.split_once("']")?;
            steps.extend(key_path(keys)?);
        } else {
            let step;
            (step, rest) = bracket(bracketed)?;
            steps.push(step);
        }
    }

    Some(steps)
}

/// The value at `steps`. A filter takes the first item where the rest of the
/// path leads to a value, as the API server's own table does.
pub(super) fn find<'a>(value: &'a Value, steps: &[Step]) -> Option<&'a Value> {
    let Some((step, rest)) = steps.split_first() else {
        return (!value.is_null()).then_some(value);
    };

    match step {
        Step::Field(name) => find(value.as_object()?.get(name)?, rest),
        Step::Index(index) => {
            let items = value.as_array()?;
            let index = if *index < 0 {
                items
                    .len()
                    .checked_sub(usize::try_from(index.unsigned_abs()).ok()?)?
            } else {
                usize::try_from(*index).ok()?
            };
            find(items.get(index)?, rest)
        }
        Step::Matching {
            path,
            value: wanted,
        } => value
            .as_array()?
            .iter()
            .filter(|item| {
                path.iter()
                    .try_fold(*item, |value, name| value.as_object()?.get(name))
                    .and_then(Value::as_str)
                    == Some(wanted)
            })
            .find_map(|item| find(item, rest)),
    }
}

/// A field name up to the next step. A backslash keeps the character after it,
/// as in `.metadata.labels.example\.com/tier`.
fn field_name(text: &str) -> Option<(String, &str)> {
    let mut name = String::new();
    let mut characters = text.char_indices();
    let mut end = text.len();
    while let Some((index, character)) = characters.next() {
        match character {
            '\\' => name.push(characters.next()?.1),
            '.' | '[' | '=' | ' ' => {
                end = index;
                break;
            }
            '*' | '$' | '@' | '?' | '{' | '}' | '(' | ')' | ']' | ',' | '\'' | '"' => return None,
            _ if character.is_whitespace() => return None,
            _ => name.push(character),
        }
    }

    (!name.is_empty()).then(|| (name, &text[end..]))
}

/// The fields of a single-quoted key. The API server reads `['a.b']` like `.a.b`, so only a
/// backslash keeps a dot, as in `.metadata.labels['example\.com/tier']`.
fn key_path(key: &str) -> Option<Vec<Step>> {
    let (name, mut rest) = field_name(key)?;
    let mut steps = vec![Step::Field(name)];
    while !rest.is_empty() {
        let name;
        (name, rest) = field_name(rest.strip_prefix('.')?)?;
        steps.push(Step::Field(name));
    }
    Some(steps)
}

/// The step after an opening bracket, and the text after its closing one.
fn bracket(text: &str) -> Option<(Step, &str)> {
    if let Some(filter) = text.strip_prefix("?(") {
        let mut rest = filter.trim_start().strip_prefix('@')?;
        let mut path = Vec::new();
        while let Some(field) = rest.strip_prefix('.') {
            let name;
            (name, rest) = field_name(field)?;
            path.push(name);
        }
        let literal = rest.trim_start().strip_prefix("==")?.trim_start();
        let (value, rest) = quoted(literal)?;
        let rest = rest.trim_start().strip_prefix(")]")?;
        return (!path.is_empty()).then_some((Step::Matching { path, value }, rest));
    }
    if text.starts_with('"') {
        let (name, rest) = quoted(text)?;
        return (!name.is_empty()).then_some((Step::Field(name), rest.strip_prefix(']')?));
    }

    let (index, rest) = text.split_once(']')?;
    Some((Step::Index(index.trim().parse().ok()?), rest))
}

/// A quoted text without escapes, and what follows it.
fn quoted(text: &str) -> Option<(String, &str)> {
    let quote = text.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
    let (value, rest) = text[1..].split_once(quote)?;
    (!value.contains('\\')).then(|| (value.to_owned(), rest))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn read(value: &Value, path: &str) -> Option<Value> {
        find(value, &parse(path)?).cloned()
    }

    // Failure modes: a quoted or escaped key splits at its dots; a filter reads
    // another condition, or stops at a match that lacks the field; an index past
    // the end wraps or panics; null shows as a value.
    #[test]
    fn supported_paths_read_only_the_named_value() {
        let object = json!({
            "spec": {"a.b": "quoted", "a": {"b": "nested"}, "names": ["first", "last"], "none": null},
            "status": {"conditions": [
                {"type": "Issuing", "status": "False"},
                {"type": "Ready"},
                {"type": "Ready", "status": "True"}
            ]}
        });
        for (path, expected) in [
            (".spec['a.b']", Some("nested")),
            (r".spec['a\.b']", Some("quoted")),
            (".spec['names'][0]", Some("first")),
            (r#".spec["a.b"]"#, Some("quoted")),
            (r".spec.a\.b", Some("quoted")),
            (".spec.names[0]", Some("first")),
            (".spec.names[-1]", Some("last")),
            (".spec.names[2]", None),
            (".spec.names[-3]", None),
            (".spec.names.first", None),
            (".spec.none", None),
            (".spec.missing.deeper", None),
            (
                r#".status.conditions[?(@.type=="Ready")].status"#,
                Some("True"),
            ),
            (
                ".status.conditions[?( @.type == 'Issuing' )].status",
                Some("False"),
            ),
            (".status.conditions[?(@.type=='Absent')].status", None),
        ] {
            assert!(parse(path).is_some(), "{path}");
            assert_eq!(read(&object, path), expected.map(Value::from), "{path}");
        }
    }

    #[test]
    fn anything_beyond_the_subset_does_not_parse() {
        let long = format!(".{}", "a".repeat(MAX_PATH_BYTES));
        for path in [
            "",
            ".",
            "spec.name",
            "..name",
            ".spec..name",
            ".spec.*",
            ".spec.names[*]",
            ".spec.names[0:1]",
            ".spec.names[0,1]",
            ".spec['a','b']",
            ".spec['a.']",
            ".spec['']",
            ".spec.names[",
            ".spec['open",
            "{.spec.name}",
            ".spec.name other",
            ".items[?(@.type!='Ready')].status",
            ".items[?(@.count>1)].status",
            ".items[?(@.type=='a' && @.b=='c')].status",
            ".items[?(@=='a')]",
            ".items[?(@.type==Ready)].status",
            long.as_str(),
        ] {
            assert_eq!(parse(path), None, "{path}");
        }
    }
}
