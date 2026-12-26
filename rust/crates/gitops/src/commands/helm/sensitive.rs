//! What may leave Rust of Helm values, rendered objects and engine messages (ADR 0050).
//!
//! A value is sensitive when its key names a credential, when it looks like one, or when it ends up
//! in a Secret. The last rule catches a password under a harmless key, because the chart itself
//! treats it as secret. A harmless value inside a Secret is then withheld too.
mod escaped;

use crate::commands::argo::redact_secret_fields;
use crate::models::{HelmValue, HelmValueChange, HelmValueChangeKind, redact_sensitive_detail};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

const HIDDEN: &str = "[REDACTED]";
const QUOTES: [char; 3] = ['\'', '"', '`'];
/// A shorter value matches too much text, so it is only compared as a whole.
const MIN_PART_CHARS: usize = 4;
/// Words of a key, in lowercase and without separators.
const CREDENTIAL_WORDS: [&str; 14] = [
    "password",
    "passwd",
    "passphrase",
    "token",
    "secret",
    "credential",
    "apikey",
    "accesskey",
    "privatekey",
    "encryptionkey",
    "signingkey",
    "connectionstring",
    "dsn",
    "htpasswd",
];

/// The sensitive values of one release, from its values and its Secrets.
#[derive(Default)]
pub(super) struct Sensitive {
    /// Longest first, so that a value inside another one does not leave its rest behind.
    values: Vec<String>,
}

impl Sensitive {
    /// `configs` are user-supplied values, and `objects` every rendered, stored or looked-up object
    /// that is at hand. Give both sides of a change, so that neither leaks through the other.
    pub(super) fn collect<'a>(
        configs: impl IntoIterator<Item = &'a Map<String, Value>>,
        objects: impl IntoIterator<Item = &'a Value>,
    ) -> Self {
        let mut stored = BTreeSet::new();
        for object in objects {
            secret_values(object, &mut stored);
        }
        let mut values = BTreeSet::new();
        for (path, leaf) in configs.into_iter().flat_map(leaves) {
            let text = plain(&leaf);
            let in_secret = stored.iter().any(|secret| {
                *secret == text
                    || (text.chars().count() >= MIN_PART_CHARS && secret.contains(&text))
            });
            if !text.is_empty() && holds_text(&leaf) && (is_sensitive(&path, &text) || in_secret) {
                values.insert(text);
            }
        }
        values.extend(stored.into_iter().filter(|value| !value.is_empty()));
        let mut values: Vec<_> = values.into_iter().collect();
        values.sort_by_key(|value| std::cmp::Reverse(value.len()));
        Self { values }
    }

    /// For engine messages, notices and errors.
    pub(super) fn text(&self, text: &str) -> String {
        let hidden = self.values.iter().fold(text.to_owned(), |text, value| {
            if value.chars().count() < MIN_PART_CHARS {
                let text = QUOTES.iter().fold(text, |text, quote| {
                    text.replace(&format!("{quote}{value}{quote}"), HIDDEN)
                });
                return escaped::hide(text, value, true);
            }
            let text = hide_part(text, value);
            // Go's YAML parser cuts a longer value.
            match value.get(..7).filter(|_| value.len() > 10) {
                Some(start) => text.replace(&format!("{start}..."), HIDDEN),
                None => text,
            }
        });
        redact_sensitive_detail(&hidden)
    }

    /// The object without Secret data, and without sensitive values in any other field.
    pub(super) fn object(&self, object: &Value) -> Value {
        let mut object = object.clone();
        redact_secret_fields(&mut object);
        self.strings(&mut object);
        object
    }

    fn strings(&self, value: &mut Value) {
        match value {
            Value::String(text) => {
                if self.values.iter().any(|value| value == text) {
                    HIDDEN.clone_into(text);
                    return;
                }
                for value in &self.values {
                    if value.chars().count() >= MIN_PART_CHARS {
                        *text = hide_part(std::mem::take(text), value);
                    }
                }
                // A configuration file in a ConfigMap can hold a credential of its own.
                *text = if text.contains("PRIVATE KEY") {
                    HIDDEN.to_owned()
                } else {
                    redact_sensitive_detail(text)
                };
            }
            Value::Number(number) => {
                let number = number.to_string();
                if number.len() >= MIN_PART_CHARS && self.values.contains(&number) {
                    *value = Value::String(HIDDEN.to_owned());
                }
            }
            Value::Array(items) => items.iter_mut().for_each(|item| self.strings(item)),
            Value::Object(fields) => {
                let named = fields
                    .get("name")
                    .and_then(Value::as_str)
                    .is_some_and(names_credential);
                for (key, field) in fields {
                    // An environment variable names its credential beside the value.
                    let credential = names_credential(key) || (named && key == "value");
                    match field {
                        Value::String(_) | Value::Number(_) if credential => {
                            *field = Value::String(HIDDEN.to_owned());
                        }
                        _ => self.strings(field),
                    }
                }
            }
            _ => {}
        }
    }

    pub(super) fn list(&self, config: &Map<String, Value>) -> Vec<HelmValue> {
        leaves(config)
            .into_iter()
            .map(|(path, leaf)| {
                let redacted = self.hides(&path, &leaf);
                HelmValue {
                    path,
                    value: (!redacted).then(|| plain(&leaf)),
                    redacted,
                }
            })
            .collect()
    }

    pub(super) fn changes(
        &self,
        before: &Map<String, Value>,
        after: &Map<String, Value>,
    ) -> Vec<HelmValueChange> {
        let mut paths: BTreeMap<String, (Option<Value>, Option<Value>)> = BTreeMap::new();
        for (path, leaf) in leaves(before) {
            paths.entry(path).or_default().0 = Some(leaf);
        }
        for (path, leaf) in leaves(after) {
            paths.entry(path).or_default().1 = Some(leaf);
        }
        paths
            .into_iter()
            .filter(|(_, (before, after))| before != after)
            .map(|(path, (before, after))| {
                let redacted = [&before, &after]
                    .into_iter()
                    .flatten()
                    .any(|leaf| self.hides(&path, leaf));
                let shown = |leaf: &Option<Value>| leaf.as_ref().filter(|_| !redacted).map(plain);
                HelmValueChange {
                    change: match (&before, &after) {
                        (None, _) => HelmValueChangeKind::Added,
                        (_, None) => HelmValueChangeKind::Removed,
                        _ => HelmValueChangeKind::Changed,
                    },
                    before: shown(&before),
                    after: shown(&after),
                    redacted,
                    path,
                }
            })
            .collect()
    }

    fn hides(&self, path: &str, leaf: &Value) -> bool {
        let text = plain(leaf);
        holds_text(leaf)
            && !text.is_empty()
            && (is_sensitive(path, &text)
                || self.values.iter().any(|value| {
                    *value == text
                        || (value.chars().count() >= MIN_PART_CHARS
                            && text.contains(value.as_str()))
                }))
    }
}

/// Hides `value` wherever `text` has it, as it is or escaped.
fn hide_part(text: String, value: &str) -> String {
    let text = if text.contains(value) {
        text.replace(value, HIDDEN)
    } else {
        text
    };
    escaped::hide(text, value, false)
}

/// True for a string or a number. A boolean, a null and an empty collection hold no secret.
fn holds_text(leaf: &Value) -> bool {
    matches!(leaf, Value::String(_) | Value::Number(_))
}

fn plain(leaf: &Value) -> String {
    match leaf {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// Each value that is not a filled map or list, with its path. A dot inside a key is escaped.
fn leaves(config: &Map<String, Value>) -> Vec<(String, Value)> {
    fn walk(path: String, value: &Value, found: &mut Vec<(String, Value)>) {
        match value {
            Value::Object(fields) if !fields.is_empty() => {
                for (key, field) in fields {
                    let key = key.replace('.', "\\.");
                    let path = if path.is_empty() {
                        key
                    } else {
                        format!("{path}.{key}")
                    };
                    walk(path, field, found);
                }
            }
            Value::Array(items) if !items.is_empty() => {
                for (index, item) in items.iter().enumerate() {
                    walk(format!("{path}[{index}]"), item, found);
                }
            }
            leaf => found.push((path, leaf.clone())),
        }
    }
    let mut found = Vec::new();
    for (key, value) in config {
        walk(key.replace('.', "\\."), value, &mut found);
    }
    found
}

fn is_sensitive(path: &str, text: &str) -> bool {
    path.split(['.', '[']).any(names_credential) || looks_like_credential(text)
}

fn names_credential(key: &str) -> bool {
    let key: String = key
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|character| character.to_ascii_lowercase())
        .collect();
    // These name a Secret or its key and hold no credential themselves.
    let names_object = key.starts_with("existing")
        || ["name", "ref", "enabled", "path"]
            .iter()
            .any(|end| key.ends_with(end));
    !names_object && CREDENTIAL_WORDS.iter().any(|word| key.contains(word))
}

fn looks_like_credential(text: &str) -> bool {
    text.contains("-----BEGIN")
        || text.contains("PRIVATE KEY")
        || text
            .split_once("://")
            .and_then(|(_, rest)| rest.split(['/', '?', '#']).next())
            .is_some_and(|authority| authority.contains('@'))
        || redact_sensitive_detail(text) != text
}

/// The data of a Secret, or of every Secret in a list, in plain text.
fn secret_values(object: &Value, found: &mut BTreeSet<String>) {
    if let Some(items) = object.get("items").and_then(Value::as_array) {
        for item in items {
            secret_values(item, found);
        }
    }
    if object.get("kind").and_then(Value::as_str) != Some("Secret") {
        return;
    }
    let entries = |field: &str| {
        object
            .get(field)
            .and_then(Value::as_object)
            .into_iter()
            .flat_map(|data| data.values())
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    found.extend(entries("stringData"));
    for encoded in entries("data") {
        if let Some(text) = STANDARD
            .decode(encoded.trim())
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok())
        {
            found.insert(text);
        }
        found.insert(encoded);
    }
}

#[cfg(test)]
#[path = "sensitive_tests.rs"]
mod tests;
