//! The transformers that write one value to fixed fields: namespace, name prefix and suffix,
//! labels, annotations, replicas and images.

use super::config::{ImageArgs, LabelArgs, ReplicaArgs, Strings};
use super::field_path::{Create, Problem, visit};
use super::field_specs::{
    ANNOTATION_FIELDS, FieldSpec, IMAGE_FIELDS, NAMESPACE_FIELDS, REPLICA_FIELDS,
    SELECTOR_LABEL_FIELDS, TEMPLATE_LABEL_FIELDS,
};
use super::resource::{Resource, TypePattern};
use super::selector::compile;
use super::yaml::scalar_text;
use regex::Regex;
use serde_json::Value;

const NOT_A_MAP: Problem = "Labels and annotations must be a map.";

impl FieldSpec {
    fn applies_to(&self, resource: &Resource) -> bool {
        resource.current().has_type(TypePattern {
            group: self.group,
            version: self.version,
            kind: self.kind,
        })
    }
}

fn create(spec: &FieldSpec, kind: Create) -> Create {
    if spec.create { kind } else { Create::Never }
}

pub(super) fn set_namespace(resource: &mut Resource, namespace: &str) -> Result<(), Problem> {
    resource.remember_identity();
    if !resource.current().is_cluster_scoped() {
        resource.set_namespace(namespace);
    }
    let mut set = |value: &mut Value| {
        if value.is_object() || value.is_array() {
            return Err("A namespace field must be text.");
        }
        *value = Value::String(namespace.to_owned());
        Ok(())
    };
    if matches!(resource.kind(), "RoleBinding" | "ClusterRoleBinding")
        && let Some(Value::Array(subjects)) = resource.value.get_mut("subjects")
    {
        // Kustomize only moves the default service account. Other subjects follow a renamed or
        // moved ServiceAccount of the same render.
        for subject in subjects {
            if subject.get("name").and_then(Value::as_str) == Some("default")
                && let Value::Object(subject) = subject
            {
                set(subject.entry("namespace").or_insert(Value::Null))?;
            }
        }
    }
    for spec in NAMESPACE_FIELDS {
        // Only a core Namespace is renamed.
        let is_name = spec.path == "metadata/name";
        if spec.applies_to(resource) && !(is_name && resource.api_version() != "v1") {
            let creates = create(spec, Create::Scalar);
            visit(&mut resource.value, spec.path, creates, &mut set)?;
        }
    }
    Ok(())
}

/// Cluster-wide names that other systems depend on are never renamed.
fn keeps_name(resource: &Resource) -> bool {
    let original = resource.original();
    matches!(original.kind, "CustomResourceDefinition" | "Namespace")
        || (original.kind == "APIService" && original.group() == "apiregistration.k8s.io")
}

pub(super) fn add_name_prefix(resource: &mut Resource, prefix: &str) {
    if prefix.is_empty() || keeps_name(resource) {
        return;
    }
    resource.prefixes.push(prefix.to_owned());
    resource.remember_identity();
    let name = format!("{prefix}{}", resource.name());
    resource.set_name(&name);
}

pub(super) fn add_name_suffix(resource: &mut Resource, suffix: &str) {
    if suffix.is_empty() || keeps_name(resource) {
        return;
    }
    resource.suffixes.push(suffix.to_owned());
    resource.remember_identity();
    let name = format!("{}{suffix}", resource.name());
    resource.set_name(&name);
}

fn set_entries(
    resource: &mut Resource,
    specs: &[FieldSpec],
    entries: &Strings,
) -> Result<(), Problem> {
    for spec in specs {
        if spec.applies_to(resource) {
            let creates = create(spec, Create::Map);
            set_entries_at(&mut resource.value, spec.path, creates, entries)?;
        }
    }
    Ok(())
}

fn set_entries_at(
    value: &mut Value,
    path: &str,
    create: Create,
    entries: &Strings,
) -> Result<(), Problem> {
    visit(value, path, create, &mut |value| {
        let Value::Object(fields) = value else {
            return if value.is_null() {
                Ok(())
            } else {
                Err(NOT_A_MAP)
            };
        };
        for (key, text) in entries {
            fields.insert(key.clone(), Value::String(text.clone()));
        }
        Ok(())
    })
}

pub(super) fn set_labels(resource: &mut Resource, labels: &LabelArgs) -> Result<(), Problem> {
    if labels.pairs.is_empty() {
        return Ok(());
    }
    for spec in &labels.fields {
        let applies = resource.current().has_type(TypePattern {
            group: &spec.group,
            version: &spec.version,
            kind: &spec.kind,
        });
        if applies {
            let creates = if spec.create {
                Create::Map
            } else {
                Create::Never
            };
            set_entries_at(&mut resource.value, &spec.path, creates, &labels.pairs)?;
        }
    }
    if labels.include_selectors {
        return set_common_labels(resource, &labels.pairs);
    }
    if labels.include_templates {
        return set_entries(resource, TEMPLATE_LABEL_FIELDS, &labels.pairs);
    }
    set_entries_at(
        &mut resource.value,
        "metadata/labels",
        Create::Map,
        &labels.pairs,
    )
}

pub(super) fn set_common_labels(resource: &mut Resource, labels: &Strings) -> Result<(), Problem> {
    if labels.is_empty() {
        return Ok(());
    }
    set_entries(resource, SELECTOR_LABEL_FIELDS, labels)?;
    set_entries(resource, TEMPLATE_LABEL_FIELDS, labels)
}

pub(super) fn set_common_annotations(
    resource: &mut Resource,
    annotations: &Strings,
) -> Result<(), Problem> {
    if annotations.is_empty() {
        return Ok(());
    }
    set_entries(resource, ANNOTATION_FIELDS, annotations)
}

/// Returns whether any object has the name and a kind with replicas.
pub(super) fn set_replicas(
    resources: &mut [Resource],
    replicas: &ReplicaArgs,
) -> Result<bool, Problem> {
    let mut found = false;
    for resource in resources {
        for spec in REPLICA_FIELDS {
            let pattern = TypePattern {
                group: spec.group,
                version: spec.version,
                kind: spec.kind,
            };
            if !resource.any_identity(|identity| {
                identity.name == replicas.name && identity.has_type(pattern)
            }) {
                continue;
            }
            found = true;
            if spec.applies_to(resource) {
                visit(
                    &mut resource.value,
                    spec.path,
                    Create::Scalar,
                    &mut |value| {
                        *value = Value::Number(replicas.count.into());
                        Ok(())
                    },
                )?;
            }
        }
    }
    Ok(found)
}

/// One entry of `images`, ready to apply.
pub(super) struct ImageChange<'a> {
    args: &'a ImageArgs,
    pattern: Regex,
}

impl<'a> ImageChange<'a> {
    /// `None` when the name is not a valid pattern. Kustomize reads it as a regular expression.
    pub(super) fn new(args: &'a ImageArgs) -> Option<Self> {
        let pattern = compile(&format!(
            "^{}(:[a-zA-Z0-9_.{{}}-]*)?(@sha256:[a-zA-Z0-9_.{{}}-]*)?$",
            args.name
        ))?;
        Some(Self { args, pattern })
    }

    /// Kustomize goes over the same fields twice, which shows with `tagSuffix`.
    pub(super) fn apply(&self, resource: &mut Resource) -> Result<(), Problem> {
        if resource.kind() == "CustomResourceDefinition" {
            return Ok(());
        }
        self.apply_to_containers(&mut resource.value);
        for spec in IMAGE_FIELDS {
            visit(
                &mut resource.value,
                spec.path,
                Create::Never,
                &mut |value| {
                    self.apply_to_image(value);
                    Ok(())
                },
            )?;
        }
        Ok(())
    }

    /// Containers count wherever they are, also inside custom resources.
    fn apply_to_containers(&self, value: &mut Value) {
        match value {
            Value::Array(items) => {
                for item in items {
                    self.apply_to_containers(item);
                }
            }
            Value::Object(fields) => {
                for (key, value) in fields.iter_mut() {
                    self.apply_to_containers(value);
                    if matches!(key.as_str(), "containers" | "initContainers")
                        && let Value::Array(containers) = value
                    {
                        for container in containers {
                            if let Some(image) = container.get_mut("image") {
                                self.apply_to_image(image);
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn apply_to_image(&self, value: &mut Value) {
        if value.is_object() || value.is_array() || value.is_null() {
            return;
        }
        let image = scalar_text(value);
        if !self.pattern.is_match(&image) {
            return;
        }
        let (name, mut tag, mut digest) = split_image(&image);
        let args = self.args;
        let name = if args.new_name.is_empty() {
            name
        } else {
            args.new_name.as_str()
        };
        let suffixed;
        if !args.new_tag.is_empty() || !args.digest.is_empty() {
            (tag, digest) = (args.new_tag.as_str(), args.digest.as_str());
        } else if !args.tag_suffix.is_empty() {
            suffixed = format!("{tag}{}", args.tag_suffix);
            (tag, digest) = (suffixed.as_str(), "");
        }

        let mut changed = name.to_owned();
        if !tag.is_empty() {
            changed.push(':');
            changed.push_str(tag);
        }
        if !digest.is_empty() {
            changed.push('@');
            changed.push_str(digest);
        }
        *value = Value::String(changed);
    }
}

/// Name, tag and digest. A colon before the first slash belongs to the registry's port.
fn split_image(image: &str) -> (&str, &str, &str) {
    let (rest, digest) = image.split_once('@').unwrap_or((image, ""));
    let path_start = rest.find('/').unwrap_or(0);
    match rest[path_start..].find(':') {
        Some(offset) => {
            let colon = path_start + offset;
            (&rest[..colon], &rest[colon + 1..], digest)
        }
        None => (rest, "", digest),
    }
}

#[cfg(test)]
mod tests {
    use super::split_image;

    #[test]
    fn splits_registry_ports_tags_and_digests() {
        assert_eq!(split_image("nginx"), ("nginx", "", ""));
        assert_eq!(split_image("nginx:1.2"), ("nginx", "1.2", ""));
        assert_eq!(split_image("reg.io:5000/a/b"), ("reg.io:5000/a/b", "", ""));
        assert_eq!(
            split_image("reg.io:5000/a/b:1@sha256:ff"),
            ("reg.io:5000/a/b", "1", "sha256:ff")
        );
    }
}
