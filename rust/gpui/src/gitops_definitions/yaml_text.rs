//! Changes one key of a YAML text and leaves every other byte alone, so comments, quotes and
//! layout stay as the user wrote them. It edits by lines, then reads the result again: a change
//! that did anything else than asked is refused.

use serde_json::{Map, Value};
use std::ops::Range;

pub(super) type Path<'a> = &'a [&'a str];

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Unreadable {
    Empty,
    SeveralDocuments,
    /// The line of the mistake, when the parser names one.
    Invalid(Option<usize>),
}

/// The one mapping in `text`.
pub(super) fn parse(text: &str) -> Result<Value, Unreadable> {
    let mut content = text
        .lines()
        .filter(|line| !line.trim().is_empty() && !line.trim_start().starts_with('#'));
    if content.next().is_none() {
        return Err(Unreadable::Empty);
    }
    // The first separator only opens the document. One inside a block scalar is indented.
    if content.any(|line| {
        line.strip_prefix("---")
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
    }) {
        return Err(Unreadable::SeveralDocuments);
    }
    match serde_yaml::from_str::<Value>(text) {
        Ok(value) if value.is_object() => Ok(value),
        Ok(_) => Err(Unreadable::Empty),
        Err(error) => Err(Unreadable::Invalid(
            error.location().map(|location| location.line()),
        )),
    }
}

pub(super) fn get<'a>(value: &'a Value, path: Path) -> Option<&'a Value> {
    path.iter().try_fold(value, |value, key| value.get(key))
}

/// Writes `value` at `path` and adds the parents it needs. `None` when the text cannot be changed
/// that way, for example inside `{ }` or behind an anchor.
pub(super) fn set(text: &str, path: Path, value: &Value) -> Option<String> {
    let mut expected = parse(text).ok()?;
    let mut node = &mut expected;
    for key in path {
        if node.is_null() {
            *node = Value::Object(Map::new());
        }
        node = node
            .as_object_mut()?
            .entry((*key).to_owned())
            .or_insert(Value::Null);
    }
    *node = value.clone();
    let changed = write(text, path, &scalar(value)?)?;
    (parse(&changed).ok()? == expected).then_some(changed)
}

/// Removes `path`, and each parent below the second level that only held it: an empty reference
/// such as `secretRef: {}` is not valid.
pub(super) fn remove(text: &str, path: Path) -> Option<String> {
    let mut expected = parse(text).ok()?;
    if get(&expected, path).is_none() {
        return Some(text.to_owned());
    }
    let mut path = path;
    while path.len() > 2 && get(&expected, &path[..path.len() - 1])?.as_object()?.len() == 1 {
        path = &path[..path.len() - 1];
    }
    let (key, parents) = path.split_last()?;
    parents
        .iter()
        .try_fold(&mut expected, |node, key| node.get_mut(key))?
        .as_object_mut()?
        .shift_remove(*key);

    let lines = lines(text);
    let mut within = document(text, &lines);
    for parent in parents {
        within = entry(text, &lines, within, parent)?.block;
    }
    let entry = entry(text, &lines, within, key)?;
    let start = lines[entry.line].start;
    let end = lines[entry.block.end - 1].end;
    let changed = format!("{}{}", &text[..start], &text[end..]);
    (parse(&changed).ok()? == expected).then_some(changed)
}

/// `value` as it stands on one line.
fn scalar(value: &Value) -> Option<String> {
    if value.as_object().is_some_and(Map::is_empty) {
        return Some("{}".to_owned());
    }
    let text = serde_yaml::to_string(value).ok()?;
    let text = text.trim_end();
    (!text.contains('\n')).then(|| text.to_owned())
}

struct Line {
    start: usize,
    /// After the line break.
    end: usize,
    indent: usize,
    /// Neither blank nor only a comment.
    content: bool,
    item: bool,
}

struct Entry {
    line: usize,
    indent: usize,
    /// The bytes after the colon, without the spaces around them and without a comment.
    value: Range<usize>,
    /// The lines below the key that belong to it.
    block: Range<usize>,
}

fn lines(text: &str) -> Vec<Line> {
    let mut start = 0;
    text.split_inclusive('\n')
        .map(|line| {
            let body = line.trim_start_matches(' ');
            let trimmed = body.trim();
            let found = Line {
                start,
                end: start + line.len(),
                indent: line.len() - body.len(),
                content: !trimmed.is_empty() && !trimmed.starts_with('#'),
                item: trimmed == "-" || trimmed.starts_with("- "),
            };
            start = found.end;
            found
        })
        .collect()
}

/// The lines of the document without the separator above it.
fn document(text: &str, lines: &[Line]) -> Range<usize> {
    let first = lines
        .iter()
        .position(|line| line.content)
        .unwrap_or(lines.len());
    let separator = lines
        .get(first)
        .is_some_and(|line| text[line.start..line.end].trim_end() == "---");
    first + usize::from(separator)..lines.len()
}

/// `key` directly in the mapping that fills `within`.
fn entry(text: &str, lines: &[Line], within: Range<usize>, key: &str) -> Option<Entry> {
    let indent = lines[within.clone()]
        .iter()
        .find(|line| line.content)?
        .indent;
    let (line, after) = within.clone().find_map(|index| {
        let line = &lines[index];
        if !line.content || line.indent != indent {
            return None;
        }
        let body = &text[line.start + indent..line.end];
        let rest = body.strip_prefix(key)?.strip_prefix(':')?;
        (rest.is_empty() || rest.starts_with([' ', '\r', '\n']))
            .then_some((index, line.end - rest.len()))
    })?;
    // A list may stand at the indent of its key. Comments after the last line stay outside.
    let mut end = line + 1;
    for (index, next) in lines.iter().enumerate().take(within.end).skip(line + 1) {
        if !next.content {
            continue;
        }
        if next.indent < indent || (next.indent == indent && !next.item) {
            break;
        }
        end = index + 1;
    }
    Some(Entry {
        line,
        indent,
        value: value_range(text, after..lines[line].end)?,
        block: line + 1..end,
    })
}

/// The value in what follows a colon. `None` when a quoted value goes on in the next line.
fn value_range(text: &str, rest: Range<usize>) -> Option<Range<usize>> {
    let body = &text[rest.clone()];
    let start = rest.start + (body.len() - body.trim_start().len());
    // All blank: the value is empty and starts right after the colon.
    if body.trim().is_empty() {
        return Some(rest.start..rest.start);
    }
    let value = &text[start..rest.end];
    let length = match value.as_bytes()[0] {
        b'#' => return Some(rest.start..rest.start),
        quote @ (b'"' | b'\'') => quoted(value, quote)?,
        _ => value
            .find(" #")
            .map_or(value, |comment| &value[..comment])
            .trim_end()
            .len(),
    };
    Some(start..start + length)
}

/// The length of the quoted text at the start of `value`, with both quotes.
fn quoted(value: &str, quote: u8) -> Option<usize> {
    let bytes = value.as_bytes();
    let mut index = 1;
    while let Some(byte) = bytes.get(index) {
        match *byte {
            b'\\' if quote == b'"' => index += 1,
            byte if byte == quote => {
                if quote == b'\'' && bytes.get(index + 1) == Some(&quote) {
                    index += 1;
                } else {
                    return Some(index + 1);
                }
            }
            _ => {}
        }
        index += 1;
    }
    None
}

fn write(text: &str, path: Path, value: &str) -> Option<String> {
    let lines = lines(text);
    let mut within = document(text, &lines);
    let mut level = 0;
    for (depth, key) in path.iter().enumerate() {
        let last = depth + 1 == path.len();
        let Some(entry) = entry(text, &lines, within.clone(), key) else {
            // The mapping has no such key yet. It goes below the last line of the mapping.
            let below = within
                .clone()
                .rev()
                .find(|index| lines[*index].content)
                .map_or(within.start, |index| index + 1);
            let level = lines[within]
                .iter()
                .find(|line| line.content)
                .map_or(level, |line| line.indent);
            return insert(text, &lines, below, level, &path[depth..], value);
        };
        let inline = &text[entry.value.clone()];
        if last {
            if !entry.block.is_empty() {
                return None;
            }
            let space = if inline.is_empty() { " " } else { "" };
            return Some(splice(text, entry.value, &format!("{space}{value}")));
        }
        level = entry.indent + 2;
        if !inline.is_empty() {
            // `{}` is the only inline mapping that can take a key on a line of its own.
            if inline != "{}" || !entry.block.is_empty() {
                return None;
            }
            let from = text[..entry.value.start].trim_end().len();
            let opened = splice(text, from..entry.value.end, "");
            return write(&opened, path, value);
        }
        if entry.block.is_empty() {
            return insert(
                text,
                &lines,
                entry.line + 1,
                level,
                &path[depth + 1..],
                value,
            );
        }
        within = entry.block;
    }
    None
}

fn splice(text: &str, range: Range<usize>, with: &str) -> String {
    format!("{}{with}{}", &text[..range.start], &text[range.end..])
}

/// Adds `path` as nested keys before line `at`.
fn insert(
    text: &str,
    lines: &[Line],
    at: usize,
    level: usize,
    path: Path,
    value: &str,
) -> Option<String> {
    let offset = lines.get(at).map_or(text.len(), |line| line.start);
    let mut added = String::new();
    if offset > 0 && !text[..offset].ends_with('\n') {
        added.push('\n');
    }
    let (last, parents) = path.split_last()?;
    for (depth, key) in parents.iter().enumerate() {
        added.push_str(&" ".repeat(level + depth * 2));
        added.push_str(key);
        added.push_str(":\n");
    }
    let indent = " ".repeat(level + parents.len() * 2);
    added.extend([indent.as_str(), last, ": ", value, "\n"]);
    Some(splice(text, offset..offset, &added))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const TEXT: &str = r#"# The platform team owns this.
apiVersion: argoproj.io/v1alpha1
kind: Application
metadata:
  name: shop # Keep the name.
spec:
  source:
    repoURL: "https://git.example.test/a#b.git"
    targetRevision: main   # Moves with a release.
  ignore:
  - name: targetRevision
  syncPolicy: {}
  notes: |
    targetRevision: not a key
"#;

    // Failure modes: a comment or another key is lost, a key with the same name is changed, and
    // a key is written where YAML reads it as something else.

    #[test]
    fn a_changed_value_leaves_the_rest_of_the_text_alone() {
        let path = ["spec", "source", "targetRevision"];
        let changed = set(TEXT, &path, &json!("release")).unwrap();
        assert_eq!(
            changed,
            TEXT.replace("main   #", "release   #"),
            "only the value may change"
        );
        let path = ["spec", "source", "repoURL"];
        let changed = set(TEXT, &path, &json!("https://git.example.test/c.git")).unwrap();
        assert_eq!(
            get(&parse(&changed).unwrap(), &path),
            Some(&json!("https://git.example.test/c.git"))
        );
    }

    #[test]
    fn text_that_yaml_reads_as_another_type_stays_text() {
        let path = ["spec", "source", "targetRevision"];
        for value in ["1.10", "true", "null", "{{tenant}}", "a: b", "# c", ""] {
            let changed = set(TEXT, &path, &json!(value)).unwrap();
            assert_eq!(
                get(&parse(&changed).unwrap(), &path),
                Some(&json!(value)),
                "{changed}"
            );
        }
    }

    #[test]
    fn a_missing_key_comes_with_its_parents() {
        let path = ["spec", "destination", "namespace"];
        let changed = set(TEXT, &path, &json!("shop")).unwrap();
        assert!(changed.ends_with("  destination:\n    namespace: shop\n"));

        let path = ["spec", "syncPolicy", "automated", "prune"];
        let changed = set(TEXT, &path, &json!(true)).unwrap();
        assert!(
            changed.contains("  syncPolicy:\n    automated:\n      prune: true\n  notes: |\n"),
            "{changed}"
        );
        assert_eq!(
            set("spec:\n  a: 1", &["spec", "b"], &json!("x")).as_deref(),
            Some("spec:\n  a: 1\n  b: x\n")
        );
    }

    #[test]
    fn an_unusual_text_is_refused_and_not_guessed() {
        let path = ["spec", "source", "path"];
        assert_eq!(set("spec: {source: {path: a}}\n", &path, &json!("b")), None);
        assert_eq!(
            set(
                "spec:\n  source:\n    path:\n      a: 1\n",
                &path,
                &json!("b")
            ),
            None
        );
        assert_eq!(
            set(
                "spec:\n  source:\n    path: a\n      b\n",
                &path,
                &json!("c")
            ),
            None,
            "a value that goes on in the next line"
        );
        assert_eq!(
            parse("a: 1\n---\nb: 2\n"),
            Err(Unreadable::SeveralDocuments)
        );
        assert!(parse("---\na: 1\n").is_ok());
        assert_eq!(parse("# nothing\n"), Err(Unreadable::Empty));
    }

    #[test]
    fn a_removed_key_takes_its_empty_reference_with_it() {
        let text = "spec:\n  url: a\n  secretRef:\n    name: git\n  # Next.\n  interval: 1m\n";
        let changed = remove(text, &["spec", "secretRef", "name"]).unwrap();
        assert_eq!(changed, "spec:\n  url: a\n  # Next.\n  interval: 1m\n");
        assert_eq!(
            remove(text, &["spec", "path"]).as_deref(),
            Some(text),
            "a key that is not there"
        );
    }
}
