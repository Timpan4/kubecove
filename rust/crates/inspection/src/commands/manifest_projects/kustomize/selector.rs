//! Chooses the objects a patch or replacement applies to.

use super::config::Selector;
use super::resource::{Identity, Resource};
use super::yaml::scalar_text;
use regex::{Regex, RegexBuilder};
use serde_json::Value;

const MAX_PATTERN_BYTES: usize = 4096;
const MAX_COMPILED_BYTES: usize = 1 << 20;

/// `None` when the pattern is invalid or too large.
pub(super) fn compile(pattern: &str) -> Option<Regex> {
    if pattern.len() > MAX_PATTERN_BYTES {
        return None;
    }
    RegexBuilder::new(pattern)
        .size_limit(MAX_COMPILED_BYTES)
        .build()
        .ok()
}

/// A whole-text pattern. An empty one matches everything.
#[derive(Debug)]
struct Pattern(Option<Regex>);

impl Pattern {
    fn new(pattern: &str) -> Option<Self> {
        if pattern.is_empty() {
            return Some(Self(None));
        }
        compile(&format!("^(?:{pattern})$")).map(|regex| Self(Some(regex)))
    }

    fn matches(&self, text: &str) -> bool {
        self.0.as_ref().is_none_or(|regex| regex.is_match(text))
    }
}

#[derive(Debug)]
pub(super) struct CompiledSelector {
    group: Pattern,
    version: Pattern,
    kind: Pattern,
    name: Pattern,
    namespace: Pattern,
    labels: Vec<Requirement>,
    annotations: Vec<Requirement>,
    /// It names a type, a name or a namespace.
    has_identity: bool,
}

impl CompiledSelector {
    /// `None` when a pattern or label selector cannot be read.
    pub(super) fn new(selector: &Selector) -> Option<Self> {
        let identity = [
            &selector.group,
            &selector.version,
            &selector.kind,
            &selector.name,
            &selector.namespace,
        ];
        Some(Self {
            group: Pattern::new(&selector.group)?,
            version: Pattern::new(&selector.version)?,
            kind: Pattern::new(&selector.kind)?,
            name: Pattern::new(&selector.name)?,
            namespace: Pattern::new(&selector.namespace)?,
            labels: parse_requirements(&selector.label_selector)?,
            annotations: parse_requirements(&selector.annotation_selector)?,
            has_identity: identity.iter().any(|part| !part.is_empty()),
        })
    }

    fn matches_type(&self, identity: Identity<'_>) -> bool {
        self.group.matches(identity.group())
            && self.version.matches(identity.version())
            && self.kind.matches(identity.kind)
    }

    fn matches_metadata(&self, resource: &Resource) -> bool {
        let map = |pointer| resource.value.pointer(pointer);
        requirements_hold(&self.labels, map("/metadata/labels"))
            && requirements_hold(&self.annotations, map("/metadata/annotations"))
    }

    /// The rules of a patch target: the first or the current name counts, and the current type.
    pub(super) fn selects_patch_target(&self, resource: &Resource) -> bool {
        let current = resource.current();
        let original = resource.original();
        (self.namespace.matches(original.effective_namespace())
            || self.namespace.matches(current.effective_namespace()))
            && (self.name.matches(original.name) || self.name.matches(current.name))
            && self.matches_type(current)
            && self.matches_metadata(resource)
    }

    fn matches_identity(&self, identity: Identity<'_>) -> bool {
        self.matches_type(identity)
            && self.name.matches(identity.name)
            && self.namespace.matches(identity.namespace)
    }

    /// The rules of a replacement target: any name the object ever had counts.
    pub(super) fn selects_replacement_target(&self, resource: &Resource) -> bool {
        self.matches_metadata(resource)
            && resource.any_identity(|identity| self.matches_identity(identity))
    }

    /// Like kustomize, a reject entry matches by its labels or by its identity, not by both.
    pub(super) fn rejects(&self, resource: &Resource) -> bool {
        let by_metadata = !(self.labels.is_empty() && self.annotations.is_empty())
            && self.matches_metadata(resource);
        let by_identity =
            self.has_identity && resource.any_identity(|identity| self.matches_identity(identity));
        by_metadata || by_identity
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Requirement {
    In(String, Vec<String>),
    /// Also holds when the key is missing.
    NotIn(String, Vec<String>),
    Exists(String),
    Missing(String),
}

fn requirements_hold(requirements: &[Requirement], map: Option<&Value>) -> bool {
    let value = |key: &str| map.and_then(|map| map.get(key)).map(scalar_text);
    requirements.iter().all(|requirement| match requirement {
        Requirement::In(key, values) => value(key).is_some_and(|value| values.contains(&value)),
        Requirement::NotIn(key, values) => value(key).is_none_or(|value| !values.contains(&value)),
        Requirement::Exists(key) => value(key).is_some(),
        Requirement::Missing(key) => value(key).is_none(),
    })
}

/// The label selector syntax of kubectl, without `<` and `>`.
fn parse_requirements(selector: &str) -> Option<Vec<Requirement>> {
    let mut requirements = Vec::new();
    let mut depth = 0_u32;
    let mut start = 0;
    let mut parts = Vec::new();
    for (index, character) in selector.char_indices() {
        match character {
            '(' => depth += 1,
            ')' => depth = depth.checked_sub(1)?,
            ',' if depth == 0 => {
                parts.push(&selector[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    if depth != 0 {
        return None;
    }
    parts.push(&selector[start..]);
    if parts.len() == 1 && parts[0].trim().is_empty() {
        return Some(requirements);
    }
    for part in parts {
        requirements.push(parse_requirement(part.trim())?);
    }
    Some(requirements)
}

fn parse_requirement(part: &str) -> Option<Requirement> {
    let key = |text: &str| {
        let text = text.trim();
        let is_key = !text.is_empty()
            && text.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'/')
            });
        is_key.then(|| text.to_owned())
    };
    if let Some(open) = part.find('(') {
        let list = part[open + 1..].strip_suffix(')')?;
        let values = list
            .split(',')
            .map(|value| value.trim().to_owned())
            .collect();
        let head = part[..open].trim_end();
        // `notin` ends in `in`, so it goes first.
        if let Some(name) = head.strip_suffix(" notin") {
            return Some(Requirement::NotIn(key(name)?, values));
        }
        let name = head.strip_suffix(" in")?;
        return Some(Requirement::In(key(name)?, values));
    }
    if let Some((name, value)) = part.split_once("!=") {
        return Some(Requirement::NotIn(
            key(name)?,
            vec![value.trim().to_owned()],
        ));
    }
    if let Some((name, value)) = part.split_once('=') {
        let value = value.strip_prefix('=').unwrap_or(value).trim();
        return Some(Requirement::In(key(name)?, vec![value.to_owned()]));
    }
    match part.strip_prefix('!') {
        Some(name) => key(name).map(Requirement::Missing),
        None => key(part).map(Requirement::Exists),
    }
}
