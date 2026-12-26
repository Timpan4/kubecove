//! Updates the fields that name another object of the render after that object was renamed.
//!
//! This follows `api/filters/nameref` of kustomize v5.8.1. A field is only changed when exactly
//! one renamed object fits. When several do, the field stays and the caller reports it.

use super::field_path::{Create, Problem, visit};
use super::resource::{Resource, TypePattern};
use super::yaml::scalar_text;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

struct Referrer {
    pattern: TypePattern<'static>,
    path: &'static str,
}

struct NameReference {
    target: TypePattern<'static>,
    referrers: Vec<Referrer>,
}

static NAME_REFERENCES: LazyLock<Vec<NameReference>> =
    LazyLock::new(|| parse_table(include_str!("name_references.txt")));

fn parse_table(table: &'static str) -> Vec<NameReference> {
    let pattern = |kind: &'static str, group: &'static str, version: &'static str| {
        let part = |text: &'static str| if text == "*" { "" } else { text };
        TypePattern {
            group: part(group),
            version: part(version),
            kind: part(kind),
        }
    };
    let mut references: Vec<NameReference> = Vec::new();
    for line in table.lines().filter(|line| !line.starts_with('#')) {
        let words: Vec<&'static str> = line.split_whitespace().collect();
        match words[..] {
            ["target", kind, group, version] => references.push(NameReference {
                target: pattern(kind, group, version),
                referrers: Vec::new(),
            }),
            [kind, group, version, path] => {
                if let Some(reference) = references.last_mut() {
                    reference.referrers.push(Referrer {
                        pattern: pattern(kind, group, version),
                        path,
                    });
                }
            }
            _ => {}
        }
    }
    references
}

/// What a reference needs to know about an object that can be its target. Names do not change
/// while references are updated.
struct Candidate {
    name: String,
    namespace: String,
    effective_namespace: String,
    original_namespace: String,
    is_cluster_scoped: bool,
    is_service_account: bool,
    /// Group, version and kind of every earlier identity.
    previous_types: Vec<(String, String, String)>,
    prefixes: Vec<String>,
    suffixes: Vec<String>,
}

impl Candidate {
    fn new(resource: &Resource) -> Self {
        let current = resource.current();
        Self {
            name: current.name.to_owned(),
            namespace: current.namespace.to_owned(),
            effective_namespace: current.effective_namespace().to_owned(),
            original_namespace: resource.original().effective_namespace().to_owned(),
            is_cluster_scoped: current.is_cluster_scoped(),
            is_service_account: current.kind == "ServiceAccount",
            previous_types: resource
                .previous()
                .map(|previous| {
                    (
                        previous.group().to_owned(),
                        previous.version().to_owned(),
                        previous.kind.to_owned(),
                    )
                })
                .collect(),
            prefixes: resource.prefixes.clone(),
            suffixes: resource.suffixes.clone(),
        }
    }

    fn had_type(&self, pattern: TypePattern<'_>) -> bool {
        self.previous_types.iter().any(|(group, version, kind)| {
            (pattern.group.is_empty() || pattern.group == group)
                && (pattern.version.is_empty() || pattern.version == version)
                && (pattern.kind.is_empty() || pattern.kind == kind)
        })
    }
}

/// The object whose fields are updated.
struct Context<'a> {
    candidates: &'a [Candidate],
    by_previous_name: &'a HashMap<String, Vec<usize>>,
    effective_namespace: String,
    is_cluster_scoped: bool,
    /// Namespaces of the service accounts a `RoleBinding` names.
    subject_namespaces: HashSet<String>,
    /// Group and kind that `roleRef` asks for.
    role: Option<(String, String)>,
    prefixes: Vec<String>,
    suffixes: Vec<String>,
}

pub(super) struct AmbiguousReference {
    /// Index of the object that holds the reference.
    pub resource: usize,
    pub message: Problem,
}

pub(super) fn update_references(resources: &mut [Resource]) -> Vec<AmbiguousReference> {
    let candidates: Vec<_> = resources.iter().map(Candidate::new).collect();
    let mut by_previous_name: HashMap<String, Vec<usize>> = HashMap::new();
    for (index, resource) in resources.iter().enumerate() {
        for previous in resource.previous() {
            let indexes = by_previous_name
                .entry(previous.name.to_owned())
                .or_default();
            if indexes.last() != Some(&index) {
                indexes.push(index);
            }
        }
    }
    if by_previous_name.is_empty() {
        return Vec::new();
    }

    let mut problems = Vec::new();
    for (index, resource) in resources.iter_mut().enumerate() {
        let context = Context::new(resource, &candidates, &by_previous_name);
        for reference in NAME_REFERENCES.iter() {
            for referrer in &reference.referrers {
                if !resource.original().has_type(referrer.pattern) {
                    continue;
                }
                let is_role = referrer.path.ends_with("roleRef/name");
                let updated = visit(
                    &mut resource.value,
                    referrer.path,
                    Create::Never,
                    &mut |value| context.update(value, reference.target, is_role),
                );
                if let Err(message) = updated {
                    problems.push(AmbiguousReference {
                        resource: index,
                        message,
                    });
                }
            }
        }
    }
    problems
}

impl<'a> Context<'a> {
    fn new(
        resource: &Resource,
        candidates: &'a [Candidate],
        by_previous_name: &'a HashMap<String, Vec<usize>>,
    ) -> Self {
        let current = resource.current();
        let role_part = |field| {
            resource
                .value
                .get("roleRef")
                .and_then(|role| role.get(field))
                .filter(|value| !value.is_null())
                .map(scalar_text)
        };
        Self {
            candidates,
            by_previous_name,
            effective_namespace: current.effective_namespace().to_owned(),
            is_cluster_scoped: current.is_cluster_scoped(),
            subject_namespaces: subject_namespaces(resource),
            role: role_part("apiGroup").zip(role_part("kind")),
            prefixes: resource.prefixes.clone(),
            suffixes: resource.suffixes.clone(),
        }
    }

    fn update(
        &self,
        value: &mut Value,
        target: TypePattern<'_>,
        is_role: bool,
    ) -> Result<(), Problem> {
        match value {
            Value::Null => Ok(()),
            Value::Array(items) => {
                for item in items {
                    match item {
                        Value::Null => {}
                        Value::Array(_) => {
                            return Err("A list of names holds another list.");
                        }
                        Value::Object(_) => self.update_map(item, target, is_role)?,
                        _ => self.update_scalar(item, target, is_role)?,
                    }
                }
                Ok(())
            }
            Value::Object(_) => self.update_map(value, target, is_role),
            _ => self.update_scalar(value, target, is_role),
        }
    }

    fn update_scalar(
        &self,
        value: &mut Value,
        target: TypePattern<'_>,
        is_role: bool,
    ) -> Result<(), Problem> {
        let old_name = scalar_text(value);
        let fitting = self.fitting(&old_name, target, is_role, |_| true);
        let found = self.choose(fitting, |left, right| left.name == right.name)?;
        if let Some(found) = found
            && found.name != old_name
        {
            *value = Value::String(found.name.clone());
        }
        Ok(())
    }

    /// A map with `name` and, optionally, `namespace`, such as a role binding's subject.
    fn update_map(
        &self,
        value: &mut Value,
        target: TypePattern<'_>,
        is_role: bool,
    ) -> Result<(), Problem> {
        let Value::Object(fields) = value else {
            return Ok(());
        };
        let Some(old_name) = fields.get("name").map(scalar_text) else {
            return Err("A reference to another object has no name.");
        };
        let namespace = fields.get("namespace").map(scalar_text);
        let in_original =
            |candidate: &Candidate, namespace: &str| candidate.original_namespace == namespace;
        let uses_original = namespace.as_deref().is_some_and(|namespace| {
            self.candidates
                .iter()
                .any(|candidate| self.can_reach(candidate) && in_original(candidate, namespace))
        });
        let fitting = self.fitting(&old_name, target, is_role, |candidate| {
            match namespace.as_deref() {
                None => true,
                Some(namespace) if uses_original => in_original(candidate, namespace),
                Some(namespace) => candidate.effective_namespace == namespace,
            }
        });
        let found = self.choose(fitting, |left, right| {
            left.name == right.name && left.namespace == right.namespace
        })?;
        if let Some(found) = found {
            fields.insert("name".to_owned(), Value::String(found.name.clone()));
            if !found.namespace.is_empty() {
                fields.insert(
                    "namespace".to_owned(),
                    Value::String(found.namespace.clone()),
                );
            }
        }
        Ok(())
    }

    fn can_reach(&self, candidate: &Candidate) -> bool {
        self.is_cluster_scoped
            || candidate.is_cluster_scoped
            || candidate.effective_namespace == self.effective_namespace
            || self.subject_namespaces.contains(&candidate.namespace)
    }

    fn fitting(
        &self,
        old_name: &str,
        target: TypePattern<'_>,
        is_role: bool,
        in_namespace: impl Fn(&Candidate) -> bool,
    ) -> Vec<&'a Candidate> {
        let role = self
            .role
            .as_ref()
            .filter(|_| is_role)
            .map(|(group, kind)| TypePattern {
                group,
                version: "",
                kind,
            });
        let Some(indexes) = self.by_previous_name.get(old_name) else {
            return Vec::new();
        };
        let candidates: &'a [Candidate] = self.candidates;
        indexes
            .iter()
            .map(|index| &candidates[*index])
            .filter(|candidate| {
                self.can_reach(candidate)
                    && in_namespace(candidate)
                    && candidate.had_type(target)
                    && role.is_none_or(|role| candidate.had_type(role))
                    // A binding can name a service account of another namespace.
                    && (self.is_cluster_scoped
                        || candidate.is_cluster_scoped
                        || candidate.is_service_account
                        || candidate.effective_namespace == self.effective_namespace)
            })
            .collect()
    }

    /// Narrows several candidates by the overlay they come from.
    fn choose(
        &self,
        mut fitting: Vec<&'a Candidate>,
        same: impl Fn(&Candidate, &Candidate) -> bool,
    ) -> Result<Option<&'a Candidate>, Problem> {
        if fitting.len() == 1 {
            return Ok(fitting.pop());
        }
        fitting.retain(|candidate| {
            let either_empty =
                |left: &[String], right: &[String]| left.is_empty() || right.is_empty();
            (either_empty(&candidate.prefixes, &self.prefixes)
                || same_ending(&candidate.prefixes, &self.prefixes))
                && (either_empty(&candidate.suffixes, &self.suffixes)
                    || same_ending(&candidate.suffixes, &self.suffixes))
        });
        if fitting.len() > 1 {
            fitting.retain(|candidate| {
                same_ending(&candidate.prefixes, &self.prefixes)
                    && same_ending(&candidate.suffixes, &self.suffixes)
            });
        }
        let Some((first, others)) = fitting.split_first() else {
            return Ok(None);
        };
        if others.iter().all(|other| same(first, other)) {
            return Ok(Some(*first));
        }
        Err("A name in this object fits several renamed objects. The reference was not changed.")
    }
}

/// `SameEndingSubSlice` in kustomize: the shorter list ends the longer one.
fn same_ending(left: &[String], right: &[String]) -> bool {
    if left.is_empty() || right.is_empty() {
        return left.len() == right.len();
    }
    left.ends_with(right) || right.ends_with(left)
}

fn subject_namespaces(resource: &Resource) -> HashSet<String> {
    if resource.kind() != "RoleBinding" {
        return HashSet::new();
    }
    let subjects = resource.value.get("subjects").and_then(Value::as_array);
    subjects
        .into_iter()
        .flatten()
        .filter(|subject| subject.get("kind").and_then(Value::as_str) == Some("ServiceAccount"))
        .filter_map(|subject| subject.get("namespace").and_then(Value::as_str))
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::NAME_REFERENCES;

    #[test]
    fn the_whole_reference_table_is_read() {
        let referrers: usize = NAME_REFERENCES
            .iter()
            .map(|reference| reference.referrers.len())
            .sum();
        assert_eq!((NAME_REFERENCES.len(), referrers), (16, 167));
    }
}
