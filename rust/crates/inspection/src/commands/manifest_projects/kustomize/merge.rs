//! Kustomize's strategic merge.
//!
//! This follows `kyaml/yaml/merge2` and `kyaml/yaml/walk` of kustomize v5.8.1 step by step,
//! because its results differ from `kubectl patch`: patched list entries move to the front, a
//! `$patch: replace` inside a list entry has no effect, and ports without a protocol can lose the
//! patch. `kustomize build` leaves `$retainKeys` and `$setElementOrder` in its output. Here they
//! have their Kubernetes meaning, and the caller reports that difference.

use super::field_path::Problem;
use super::merge_keys::{BY_VALUE, MergeKeys};
use super::yaml::{plain_scalar, scalar_text};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};

const DIRECTIVE: &str = "$patch";
const RETAIN_KEYS: &str = "$retainKeys";
const ELEMENT_ORDER: &str = "$setElementOrder/";
/// Merging a list takes quadratic time.
const MAX_MERGED_ENTRIES: usize = 2_000;

const MIXED_TYPES: Problem = "The patch and the object have different types in the same field.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Directive {
    Merge,
    Replace,
    Delete,
}

/// The value of one field after the merge.
struct Merged {
    value: Value,
    /// It is the object's own entry, changed in place. Otherwise the patch's entry took over.
    in_place: bool,
}

pub(super) struct Merger<'a> {
    keys: MergeKeys<'a>,
    /// The patch used a directive that `kustomize build` would have left in the output.
    pub used_kubectl_directive: bool,
}

impl<'a> Merger<'a> {
    pub(super) fn new(keys: MergeKeys<'a>) -> Self {
        Self {
            keys,
            used_kubectl_directive: false,
        }
    }

    /// `None` when the patch deletes the object.
    pub(super) fn apply(&mut self, object: Value, patch: Value) -> Result<Option<Value>, Problem> {
        let merged = self.merge(Some(object), Some(patch), "")?;
        Ok(merged.map(|merged| merged.value))
    }

    fn merge(
        &mut self,
        dest: Option<Value>,
        patch: Option<Value>,
        location: &str,
    ) -> Result<Option<Merged>, Problem> {
        let shape = [&dest, &patch]
            .into_iter()
            .flatten()
            .find(|value| !value.is_null());
        match shape {
            // A null in the patch removes the field. A null in the object stays.
            None => Ok(match (dest, patch) {
                (Some(value), None) => Some(Merged {
                    value,
                    in_place: true,
                }),
                _ => None,
            }),
            Some(Value::Object(_)) => self.merge_maps(object(dest)?, object(patch)?, location),
            Some(Value::Array(_)) => self.merge_lists(array(dest)?, array(patch)?, location),
            Some(_) => {
                let is_scalar = |value: &Option<Value>| {
                    !matches!(value, Some(Value::Object(_) | Value::Array(_)))
                };
                if !is_scalar(&dest) || !is_scalar(&patch) {
                    return Err(MIXED_TYPES);
                }
                Ok(match patch {
                    Some(Value::Null) => None,
                    Some(value) => Some(Merged {
                        value,
                        in_place: false,
                    }),
                    None => dest.map(|value| Merged {
                        value,
                        in_place: true,
                    }),
                })
            }
        }
    }

    fn merge_maps(
        &mut self,
        dest: Field<Map<String, Value>>,
        patch: Field<Map<String, Value>>,
        location: &str,
    ) -> Result<Option<Merged>, Problem> {
        let mut patch = match patch {
            Field::Set(patch) => Some(patch),
            Field::Null => return Ok(None),
            Field::Missing => None,
        };
        let directives = match &mut patch {
            Some(patch) => self.take_kubectl_directives(patch)?,
            None => KubectlDirectives::default(),
        };
        let directive = match &mut patch {
            Some(patch) => take_map_directive(patch)?,
            None => Directive::Merge,
        };
        if directive == Directive::Delete {
            return Ok(None);
        }

        let original = match dest {
            Field::Set(dest) => Some(dest),
            Field::Null | Field::Missing => None,
        };
        let (mut dest, in_place) = match original {
            Some(dest) if directive == Directive::Merge => (dest, true),
            // Merging the patch with itself removes its nulls and its nested directives.
            _ => (patch.clone().unwrap_or_default(), false),
        };
        if let Some(keep) = &directives.retain_keys
            && in_place
        {
            dest.retain(|key, _| keep.contains(key));
        }

        let mut names: Vec<String> = dest.keys().cloned().collect();
        if let Some(patch) = &patch {
            names.extend(patch.keys().filter(|key| !dest.contains_key(*key)).cloned());
        }
        names.sort_unstable();
        for name in names {
            let child_path = if location.is_empty() {
                name.clone()
            } else {
                format!("{location}/{name}")
            };
            let current = dest.get_mut(&name).map(Value::take);
            let change = patch.as_mut().and_then(|patch| patch.remove(&name));
            let order = directives.element_order.get(&name);
            let before = order.map(|_| current.clone().unwrap_or(Value::Null));
            match self.merge(current, change, &child_path)? {
                Some(mut merged) => {
                    if let (Some(order), Some(before)) = (order, before) {
                        self.set_element_order(&mut merged.value, &before, order, &child_path);
                    }
                    dest.insert(name, merged.value);
                }
                None => {
                    dest.remove(&name);
                }
            }
        }
        Ok(Some(Merged {
            value: Value::Object(dest),
            in_place,
        }))
    }

    fn merge_lists(
        &mut self,
        dest: Field<Vec<Value>>,
        patch: Field<Vec<Value>>,
        location: &str,
    ) -> Result<Option<Merged>, Problem> {
        let mut patch = match patch {
            Field::Set(patch) => Some(patch),
            Field::Null => return Ok(None),
            Field::Missing => None,
        };
        let Some(keys) = self.keys.of(location) else {
            // Not merged by key: the patch's list wins as a whole.
            let in_place = patch.is_none();
            let value = match (patch, dest) {
                (Some(patch), _) => patch,
                (None, Field::Set(dest)) => dest,
                (None, Field::Null | Field::Missing) => return Ok(None),
            };
            return Ok(Some(Merged {
                value: Value::Array(value),
                in_place,
            }));
        };

        let (dest, in_place) = match dest {
            Field::Null | Field::Missing => (patch.clone().unwrap_or_default(), false),
            Field::Set(dest) => match &mut patch {
                None => (dest, true),
                Some(patch) => match take_list_directive(patch)? {
                    Directive::Delete => return Ok(None),
                    Directive::Replace => (patch.clone(), false),
                    Directive::Merge => (dest, true),
                },
            },
        };
        if dest.len() + patch.as_ref().map_or(0, Vec::len) > MAX_MERGED_ENTRIES {
            return Err("The patch merges a list with too many entries.");
        }
        let value = self.merge_entries(dest, patch.as_deref(), keys, location)?;
        Ok(Some(Merged {
            value: Value::Array(value),
            in_place,
        }))
    }

    /// `setAssociativeSequenceElements` in kustomize.
    fn merge_entries(
        &mut self,
        mut dest: Vec<Value>,
        patch: Option<&[Value]>,
        keys: &'static [&'static str],
        location: &str,
    ) -> Result<Vec<Value>, Problem> {
        let mut identities = entry_identities(patch, &dest, keys);
        if identities.is_empty() {
            return Ok(dest);
        }
        if keys.len() > 1 {
            combine_partial_identities(&mut identities);
        }

        let used_keys = keys_in_use(&identities, keys);
        let entry_path = format!("{location}[]");
        let mut merged_entries = Vec::new();
        for identity in &identities {
            let used_values = values_in_use(identity, keys, &used_keys);
            let (find_keys, find_values) = search_terms(&used_keys, &used_values);
            let index = find_entry(&dest, &find_keys, &find_values);
            let current = index.map(|index| dest[index].clone());
            let change = patch
                .and_then(|patch| find_entry(patch, &find_keys, &find_values).map(|i| &patch[i]))
                .cloned();

            let merged = self
                .merge(current, change, &entry_path)?
                .filter(|merged| !is_null_or_empty_map(&merged.value));
            let Some(mut merged) = merged else {
                set_entry(&mut dest, None, &used_keys, &used_values)?;
                continue;
            };
            if let Value::Object(fields) = &mut merged.value {
                for (key, value) in used_keys.iter().zip(&used_values) {
                    if !value.is_empty() && !fields.contains_key(*key) {
                        fields.insert((*key).to_owned(), plain_scalar(value));
                    }
                }
            }
            if let Some(index) = index
                && merged.in_place
            {
                dest[index] = merged.value.clone();
            }
            set_entry(
                &mut merged_entries,
                Some(merged.value),
                &used_keys,
                &used_values,
            )?;
        }
        append_entries(&mut merged_entries, dest, &used_keys)?;
        Ok(merged_entries)
    }

    fn take_kubectl_directives(
        &mut self,
        patch: &mut Map<String, Value>,
    ) -> Result<KubectlDirectives, Problem> {
        let mut directives = KubectlDirectives::default();
        let names: Vec<String> = patch
            .keys()
            .filter(|key| *key == RETAIN_KEYS || key.starts_with(ELEMENT_ORDER))
            .cloned()
            .collect();
        for name in names {
            self.used_kubectl_directive = true;
            let Some(Value::Array(items)) = patch.remove(&name) else {
                return Err("A $retainKeys or $setElementOrder directive must be a list.");
            };
            if let Some(field) = name.strip_prefix(ELEMENT_ORDER) {
                directives.element_order.insert(field.to_owned(), items);
            } else {
                directives.retain_keys = Some(items.iter().map(scalar_text).collect());
            }
        }
        if patch
            .keys()
            .any(|key| key.starts_with("$deleteFromPrimitiveList/"))
        {
            return Err("KubeCove does not support the $deleteFromPrimitiveList directive.");
        }
        Ok(directives)
    }

    /// Entries in `order` follow it. The others keep their place among the object's entries.
    fn set_element_order(
        &self,
        value: &mut Value,
        before: &Value,
        order: &[Value],
        location: &str,
    ) {
        let (Value::Array(entries), Some(keys)) = (value, self.keys.of(location)) else {
            return;
        };
        let key = keys[0];
        let name = |entry: &Value| entry_value(entry, key);
        let positions = |entries: &[Value]| {
            let mut positions = HashMap::new();
            for (index, entry) in entries.iter().enumerate() {
                positions.entry(name(entry)).or_insert(index);
            }
            positions
        };
        let wanted = positions(order);
        let original = positions(before.as_array().map_or(&[][..], Vec::as_slice));

        let (mut listed, mut others): (Vec<Value>, Vec<Value>) = std::mem::take(entries)
            .into_iter()
            .partition(|entry| wanted.contains_key(&name(entry)));
        listed.sort_by_key(|entry| wanted.get(&name(entry)).copied());
        others.sort_by_key(|entry| original.get(&name(entry)).copied().unwrap_or(usize::MAX));

        let mut others = others.into_iter().peekable();
        for entry in listed {
            if let Some(position) = original.get(&name(&entry)) {
                while let Some(other) = others.next_if(|other| {
                    original
                        .get(&name(other))
                        .is_some_and(|other| other < position)
                }) {
                    entries.push(other);
                }
            }
            entries.push(entry);
        }
        entries.extend(others);
    }
}

#[derive(Default)]
struct KubectlDirectives {
    retain_keys: Option<HashSet<String>>,
    element_order: HashMap<String, Vec<Value>>,
}

enum Field<T> {
    Missing,
    Null,
    Set(T),
}

fn object(value: Option<Value>) -> Result<Field<Map<String, Value>>, Problem> {
    match value {
        None => Ok(Field::Missing),
        Some(Value::Null) => Ok(Field::Null),
        Some(Value::Object(fields)) => Ok(Field::Set(fields)),
        Some(_) => Err(MIXED_TYPES),
    }
}

fn array(value: Option<Value>) -> Result<Field<Vec<Value>>, Problem> {
    match value {
        None => Ok(Field::Missing),
        Some(Value::Null) => Ok(Field::Null),
        Some(Value::Array(items)) => Ok(Field::Set(items)),
        Some(_) => Err(MIXED_TYPES),
    }
}

fn directive(value: &Value) -> Result<Directive, Problem> {
    match value.as_str() {
        Some("merge") => Ok(Directive::Merge),
        Some("replace") => Ok(Directive::Replace),
        Some("delete") => Ok(Directive::Delete),
        _ => Err("A $patch directive must be merge, replace or delete."),
    }
}

fn take_map_directive(patch: &mut Map<String, Value>) -> Result<Directive, Problem> {
    patch
        .remove(DIRECTIVE)
        .map_or(Ok(Directive::Merge), |value| directive(&value))
}

/// Only an entry that holds nothing but `$patch` speaks for the list.
fn take_list_directive(patch: &mut Vec<Value>) -> Result<Directive, Problem> {
    let entry = patch
        .iter()
        .filter_map(Value::as_object)
        .find(|entry| entry.contains_key(DIRECTIVE));
    let Some(entry) = entry.filter(|entry| entry.len() == 1) else {
        return Ok(Directive::Merge);
    };
    let value = entry[DIRECTIVE].clone();
    let found = directive(&value)?;
    patch.retain(|entry| entry.get(DIRECTIVE) != Some(&value));
    Ok(found)
}

fn is_null_or_empty_map(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Object(fields) => fields.is_empty(),
        _ => false,
    }
}

/// The text of an entry's merge key, or of the entry itself for `BY_VALUE`. Empty when absent.
fn entry_value(entry: &Value, key: &str) -> String {
    if key.is_empty() {
        return scalar_text(entry);
    }
    match entry.get(key) {
        None | Some(Value::Null) => String::new(),
        Some(value) => scalar_text(value),
    }
}

/// The distinct key values, those of the patch first.
fn entry_identities(patch: Option<&[Value]>, dest: &[Value], keys: &[&str]) -> Vec<Vec<String>> {
    let mut seen = HashSet::new();
    patch
        .unwrap_or_default()
        .iter()
        .chain(dest)
        .map(|entry| {
            keys.iter()
                .map(|key| entry_value(entry, key))
                .collect::<Vec<_>>()
        })
        .filter(|identity| seen.insert(identity.clone()))
        .collect()
}

/// An entry without a protocol and one with it are the same when their ports are.
fn combine_partial_identities(identities: &mut [Vec<String>]) {
    for left in 0..identities.len() {
        let current = identities[left].clone();
        for right in 0..identities.len() {
            if let Some(combined) = combine(&current, &identities[right]) {
                identities[left].clone_from(&combined);
                identities[right] = combined;
            }
        }
    }
}

fn combine(left: &[String], right: &[String]) -> Option<Vec<String>> {
    let mut has_common_value = false;
    let mut combined = Vec::with_capacity(left.len());
    for (left, right) in left.iter().zip(right) {
        if left == right {
            has_common_value = true;
        } else if !left.is_empty() && !right.is_empty() {
            return None;
        }
        combined.push(if left.is_empty() { right } else { left }.clone());
    }
    has_common_value.then_some(combined)
}

/// The keys that at least one entry has. All of them when no entry has any.
fn keys_in_use(identities: &[Vec<String>], keys: &[&'static str]) -> Vec<&'static str> {
    let used: Vec<_> = keys
        .iter()
        .enumerate()
        .filter(|(index, _)| identities.iter().any(|values| !values[*index].is_empty()))
        .map(|(_, key)| *key)
        .collect();
    if used.is_empty() { keys.to_vec() } else { used }
}

fn values_in_use(identity: &[String], keys: &[&str], used: &[&str]) -> Vec<String> {
    keys.iter()
        .zip(identity)
        .filter(|(key, _)| used.contains(*key))
        .map(|(_, value)| value.clone())
        .collect()
}

/// Leaves out the keys this entry does not have, unless it has none at all.
fn search_terms<'a>(
    keys: &[&'static str],
    values: &'a [String],
) -> (Vec<&'static str>, Vec<&'a str>) {
    let has_value = values.iter().any(|value| !value.is_empty());
    keys.iter()
        .zip(values)
        .filter(|(_, value)| !has_value || !value.is_empty())
        .map(|(key, value)| (*key, value.as_str()))
        .unzip()
}

/// An empty wanted value matches every entry that has the key.
fn field_matches(entry: &Value, key: &str, wanted: &str) -> bool {
    if key.is_empty() {
        return scalar_text(entry) == wanted;
    }
    entry
        .get(key)
        .is_some_and(|value| wanted.is_empty() || scalar_text(value) == wanted)
}

fn find_entry(entries: &[Value], keys: &[&str], values: &[&str]) -> Option<usize> {
    entries.iter().position(|entry| {
        keys.iter()
            .zip(values)
            .all(|(key, value)| field_matches(entry, key, value))
    })
}

/// `ElementSetter` in kustomize: replaces or, without an `entry`, removes what matches. It adds
/// the entry when nothing matched. `values` can be shorter than `keys`, and the missing ones then
/// count as matched. It is never empty.
fn set_entry(
    entries: &mut Vec<Value>,
    entry: Option<Value>,
    keys: &[&str],
    values: &[String],
) -> Result<(), Problem> {
    let needs_map = !keys[0].is_empty() && values.first().is_some_and(|value| !value.is_empty());
    let mut kept = Vec::with_capacity(entries.len() + 1);
    let mut replaced = false;
    for current in entries.drain(..) {
        if is_null_or_empty_map(&current) {
            continue;
        }
        if !current.is_object() {
            if needs_map {
                kept.push(current);
                continue;
            }
            if !keys[0].is_empty() {
                return Err("A list that merges by key has an entry that is not a map.");
            }
        }
        let matches = keys
            .iter()
            .zip(values)
            .all(|(key, value)| field_matches(&current, key, value));
        if !matches {
            kept.push(current);
        } else if let Some(entry) = &entry {
            replaced = true;
            kept.push(entry.clone());
        }
    }
    if let Some(entry) = entry
        && !replaced
        && !entry.is_null()
    {
        kept.push(entry);
    }
    *entries = kept;
    Ok(())
}

/// `appendListNode` in kustomize: puts the object's own entries behind those of the patch.
fn append_entries(
    merged: &mut Vec<Value>,
    dest: Vec<Value>,
    keys: &[&'static str],
) -> Result<(), Problem> {
    for entry in dest {
        if keys == BY_VALUE {
            let value = scalar_text(&entry);
            set_entry(merged, Some(entry), keys, &[value])?;
            continue;
        }
        let Value::Object(fields) = &entry else {
            return Err("A list that merges by key has an entry that is not a map.");
        };
        let mut values = Vec::with_capacity(keys.len());
        for key in keys {
            match fields.get(*key) {
                Some(value) => values.push(scalar_text(value)),
                None => merged.push(entry.clone()),
            }
        }
        if values.is_empty() {
            return Err(
                "A list entry has no merge key. Kustomize would drop the entries before it.",
            );
        }
        if keys.len() > 1 {
            set_entry(merged, None, keys, &values)?;
        }
        set_entry(merged, Some(entry), keys, &values)?;
    }
    Ok(())
}
