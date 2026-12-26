//! One object while it is being rendered, and the identities other objects know it by.

use super::kinds::is_cluster_scoped;
use super::yaml::scalar_text;
use crate::models::{PlanItemOrigin, PlanObjectRef};
use serde_json::{Map, Value};

/// Replaces every Secret value. It is not valid base64 on purpose: the API server refuses it in
/// `data`, so a withheld value can never be applied by mistake.
pub(super) const WITHHELD_SECRET_VALUE: &str = "<redacted>";

const LAST_APPLIED: &str = "kubectl.kubernetes.io/last-applied-configuration";
const NO_NAMESPACE: &str = "_non_namespaceable_";
const DEFAULT_NAMESPACE: &str = "default";

/// Whether the field at `path` of a Secret holds or contains one of its values.
pub(super) fn holds_secret_value(path: &[String]) -> bool {
    match path.first().map(String::as_str) {
        None | Some("data" | "stringData") => true,
        Some("metadata") => match path.get(1).map(String::as_str) {
            None => true,
            Some("annotations") => path.get(2).is_none_or(|key| key == LAST_APPLIED),
            Some(_) => false,
        },
        Some(_) => false,
    }
}

/// Whether a value at `path` of a Secret is withheld again at the end of the render.
pub(super) fn is_withheld_place(path: &[String]) -> bool {
    path.first()
        .is_some_and(|field| matches!(field.as_str(), "data" | "stringData"))
}

/// Group, version and kind to look for. Empty parts match everything.
#[derive(Debug, Clone, Copy)]
pub(super) struct TypePattern<'a> {
    pub group: &'a str,
    pub version: &'a str,
    pub kind: &'a str,
}

/// What kustomize calls a resource ID.
#[derive(Debug, Clone, Copy)]
pub(super) struct Identity<'a> {
    pub api_version: &'a str,
    pub kind: &'a str,
    pub name: &'a str,
    pub namespace: &'a str,
}

impl<'a> Identity<'a> {
    pub(super) fn group(&self) -> &'a str {
        self.api_version
            .split_once('/')
            .map_or("", |(group, _)| group)
    }

    pub(super) fn version(&self) -> &'a str {
        self.api_version
            .split_once('/')
            .map_or(self.api_version, |(_, version)| version)
    }

    pub(super) fn is_cluster_scoped(&self) -> bool {
        is_cluster_scoped(self.api_version, self.kind)
    }

    /// No namespace and `default` are the same place.
    pub(super) fn effective_namespace(&self) -> &'a str {
        if self.is_cluster_scoped() {
            NO_NAMESPACE
        } else if self.namespace.is_empty() {
            DEFAULT_NAMESPACE
        } else {
            self.namespace
        }
    }

    pub(super) fn same_as(&self, other: &Identity<'_>) -> bool {
        self.name == other.name
            && self.kind == other.kind
            && self.api_version == other.api_version
            && self.effective_namespace() == other.effective_namespace()
    }

    pub(super) fn has_type(&self, pattern: TypePattern<'_>) -> bool {
        (pattern.group.is_empty() || pattern.group == self.group())
            && (pattern.version.is_empty() || pattern.version == self.version())
            && (pattern.kind.is_empty() || pattern.kind == self.kind)
    }
}

/// A name the object had before a transformer changed it. References in files still use it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PreviousIdentity {
    kind: String,
    name: String,
    namespace: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Behavior {
    #[default]
    Create,
    Merge,
    Replace,
}

#[derive(Debug, Clone)]
pub(super) struct Resource {
    pub value: Value,
    pub origin: PlanItemOrigin,
    previous: Vec<PreviousIdentity>,
    pub prefixes: Vec<String>,
    pub suffixes: Vec<String>,
    /// The name gets a content hash at the end of the render.
    pub needs_hash: bool,
    pub behavior: Behavior,
    /// Set once and kept, so that a patch of `kind` cannot turn Secret values into plain data.
    is_secret: bool,
}

impl Resource {
    pub(super) fn new(value: Value, origin: PlanItemOrigin) -> Self {
        let mut resource = Self {
            value,
            origin,
            previous: Vec::new(),
            prefixes: Vec::new(),
            suffixes: Vec::new(),
            needs_hash: false,
            behavior: Behavior::Create,
            is_secret: false,
        };
        resource.is_secret = resource.has_secret_type();
        resource
    }

    fn has_secret_type(&self) -> bool {
        self.kind() == "Secret" && self.api_version() == "v1"
    }

    pub(super) fn is_secret(&self) -> bool {
        self.is_secret || self.has_secret_type()
    }

    fn text(&self, pointer: &str) -> &str {
        self.value
            .pointer(pointer)
            .and_then(Value::as_str)
            .unwrap_or("")
    }

    pub(super) fn api_version(&self) -> &str {
        self.text("/apiVersion")
    }

    pub(super) fn kind(&self) -> &str {
        self.text("/kind")
    }

    pub(super) fn name(&self) -> &str {
        self.text("/metadata/name")
    }

    pub(super) fn namespace(&self) -> &str {
        self.text("/metadata/namespace")
    }

    pub(super) fn current(&self) -> Identity<'_> {
        Identity {
            api_version: self.api_version(),
            kind: self.kind(),
            name: self.name(),
            namespace: self.namespace(),
        }
    }

    /// Oldest first. Kustomize pairs an old name and kind with the current `apiVersion`.
    pub(super) fn previous(&self) -> impl Iterator<Item = Identity<'_>> {
        let api_version = self.api_version();
        self.previous.iter().map(move |previous| Identity {
            api_version,
            kind: &previous.kind,
            name: &previous.name,
            namespace: &previous.namespace,
        })
    }

    pub(super) fn original(&self) -> Identity<'_> {
        self.previous().next().unwrap_or_else(|| self.current())
    }

    pub(super) fn any_identity(&self, matches: impl FnMut(Identity<'_>) -> bool) -> bool {
        self.previous()
            .chain(std::iter::once(self.current()))
            .any(matches)
    }

    pub(super) fn remember_identity(&mut self) {
        let current = self.current();
        let previous = PreviousIdentity {
            kind: current.kind.to_owned(),
            name: current.name.to_owned(),
            namespace: current.effective_namespace().to_owned(),
        };
        self.previous.push(previous);
    }

    /// Takes over the place of `old`, which a generator merges into or replaces.
    pub(super) fn inherit(&mut self, old: Self) {
        for field in ["labels", "annotations"] {
            let mut merged = old
                .value
                .pointer(&format!("/metadata/{field}"))
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            if let Some(own) = self.metadata_mut().remove(field)
                && let Value::Object(own) = own
            {
                merged.extend(own);
            }
            if !merged.is_empty() {
                self.metadata_mut()
                    .insert(field.to_owned(), Value::Object(merged));
            }
        }
        self.set_name(old.name());
        self.set_namespace(old.namespace());
        self.needs_hash &= old.needs_hash;
        self.is_secret |= old.is_secret;
        self.behavior = old.behavior;
        self.previous = old.previous;
        self.prefixes = old.prefixes;
        self.suffixes = old.suffixes;
    }

    pub(super) fn metadata_mut(&mut self) -> &mut Map<String, Value> {
        child_object(&mut self.value, "metadata")
    }

    pub(super) fn set_name(&mut self, name: &str) {
        let name = Value::String(name.to_owned());
        self.metadata_mut().insert("name".to_owned(), name);
    }

    /// An empty namespace removes the field.
    pub(super) fn set_namespace(&mut self, namespace: &str) {
        if namespace.is_empty() {
            self.metadata_mut().remove("namespace");
        } else {
            let namespace = Value::String(namespace.to_owned());
            self.metadata_mut()
                .insert("namespace".to_owned(), namespace);
        }
    }

    pub(super) fn reference(&self) -> PlanObjectRef {
        let namespace = self.namespace();
        PlanObjectRef {
            api_version: self.api_version().to_owned(),
            kind: self.kind().to_owned(),
            namespace: (!namespace.is_empty()).then(|| namespace.to_owned()),
            name: self.name().to_owned(),
        }
    }

    /// Annotations are always text in the output, and an empty map is left out.
    pub(super) fn clean_annotations(&mut self) {
        let metadata = self.metadata_mut();
        let is_empty = match metadata.get_mut("annotations") {
            Some(Value::Object(annotations)) => {
                for value in annotations.values_mut() {
                    *value = Value::String(scalar_text(value));
                }
                annotations.is_empty()
            }
            Some(Value::Null) => true,
            _ => false,
        };
        if is_empty {
            metadata.remove("annotations");
        }
    }

    /// Replaces every Secret value. `stringData` moves into `data`, where the API server refuses
    /// the marker. Returns whether something was withheld.
    pub(super) fn withhold_secret_values(&mut self) -> bool {
        if !self.is_secret() {
            return false;
        }
        let marker = || Value::String(WITHHELD_SECRET_VALUE.to_owned());
        let mut withheld = false;
        if let Some(annotation) = self
            .value
            .pointer_mut("/metadata/annotations")
            .and_then(|annotations| annotations.get_mut(LAST_APPLIED))
        {
            *annotation = marker();
            withheld = true;
        }
        let Value::Object(root) = &mut self.value else {
            return withheld;
        };
        let mut keys = Vec::new();
        for field in ["data", "stringData"] {
            match root.get(field) {
                Some(Value::Object(values)) => keys.extend(values.keys().cloned()),
                None | Some(Value::Null) => continue,
                // Not a valid Secret, but it can still hold a value.
                Some(_) => keys.push("invalid".to_owned()),
            }
            if !keys.is_empty() {
                root.remove(field);
            }
        }
        if !keys.is_empty() {
            let values = keys.into_iter().map(|key| (key, marker())).collect();
            root.insert("data".to_owned(), Value::Object(values));
            withheld = true;
        }
        withheld
    }
}

/// The object at `field`, created when it is missing or not an object.
fn child_object<'a>(value: &'a mut Value, field: &str) -> &'a mut Map<String, Value> {
    object_mut(object_mut(value).entry(field).or_insert(Value::Null))
}

fn object_mut(value: &mut Value) -> &mut Map<String, Value> {
    if !value.is_object() {
        *value = Value::Object(Map::new());
    }
    match value {
        Value::Object(fields) => fields,
        _ => unreachable!("the value was just made an object"),
    }
}

/// YAML 1.1 reads an unquoted `0644` as octal, and kustomize passes it on as that number. The
/// parser here follows YAML 1.2 and returns text, which the API server would refuse.
pub(super) fn read_octal_modes(value: &mut Value) {
    fn walk(value: &mut Value) {
        match value {
            Value::Array(items) => items.iter_mut().for_each(walk),
            Value::Object(fields) => {
                let is_key_projection = fields.contains_key("path");
                for (key, value) in fields.iter_mut() {
                    let is_mode = key == "defaultMode" || (key == "mode" && is_key_projection);
                    match value {
                        Value::String(text) if is_mode => {
                            if let Some(mode) = octal(text) {
                                *value = Value::Number(mode.into());
                            }
                        }
                        _ => walk(value),
                    }
                }
            }
            _ => {}
        }
    }
    if let Value::Object(root) = value {
        root.iter_mut()
            .filter(|(field, _)| !matches!(field.as_str(), "data" | "stringData" | "metadata"))
            .for_each(|(_, value)| walk(value));
    }
}

fn octal(text: &str) -> Option<u32> {
    let is_octal = text.len() > 1
        && text.starts_with('0')
        && text.bytes().all(|byte| matches!(byte, b'0'..=b'7'));
    is_octal
        .then(|| u32::from_str_radix(text, 8).ok())
        .flatten()
}
