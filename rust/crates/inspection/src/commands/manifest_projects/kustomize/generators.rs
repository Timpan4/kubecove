//! `configMapGenerator` and `secretGenerator`, and the content hash in their names.

use super::super::project::ProjectFiles;
use super::config::{GeneratorArgs, GeneratorOptions, Strings};
use super::files::{PathProblem, load_file};
use super::resource::{Behavior, Resource};
use super::yaml::go_json;
use crate::commands::helpers::sha256_hex;
use crate::models::PlanItemOrigin;
use base64::Engine as _;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

const BASE64_LINE: usize = 70;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GeneratorKind {
    ConfigMap,
    Secret,
}

impl GeneratorKind {
    const fn kind(self) -> &'static str {
        match self {
            Self::ConfigMap => "ConfigMap",
            Self::Secret => "Secret",
        }
    }
}

pub(super) enum GeneratorProblem {
    Path(PathProblem),
    /// Never quotes a key or value.
    Invalid(&'static str),
}

/// Returns the object and the bytes it read.
pub(super) fn generate(
    files: &ProjectFiles,
    dir: &str,
    kind: GeneratorKind,
    args: GeneratorArgs,
    shared: &GeneratorOptions,
    origin: PlanItemOrigin,
) -> Result<(Resource, usize), GeneratorProblem> {
    if args.name.is_empty() {
        return Err(GeneratorProblem::Invalid("The generator needs a name."));
    }
    if kind == GeneratorKind::ConfigMap && args.secret_type.is_some() {
        return Err(GeneratorProblem::Invalid("Only a Secret has a type."));
    }
    let pairs = load_pairs(files, dir, &args)?;
    let bytes = pairs
        .iter()
        .map(|(key, value)| key.len() + value.len())
        .sum();
    let options = args.options.with_defaults(shared);

    let mut object = Map::new();
    object.insert("apiVersion".to_owned(), json!("v1"));
    object.insert("kind".to_owned(), json!(kind.kind()));
    let data = |encode: fn(&str) -> String| {
        Value::Object(
            pairs
                .iter()
                .map(|(key, value)| (key.clone(), Value::String(encode(value))))
                .collect(),
        )
    };
    match kind {
        // Project files are text, so `binaryData` never occurs.
        GeneratorKind::ConfigMap if pairs.is_empty() => {}
        GeneratorKind::ConfigMap => {
            object.insert("data".to_owned(), data(str::to_owned));
        }
        GeneratorKind::Secret => {
            object.insert("data".to_owned(), data(encode_base64));
            let secret_type = args
                .secret_type
                .filter(|secret_type| !secret_type.is_empty())
                .unwrap_or_else(|| "Opaque".to_owned());
            object.insert("type".to_owned(), Value::String(secret_type));
        }
    }
    if options.immutable {
        object.insert("immutable".to_owned(), Value::Bool(true));
    }

    let mut resource = Resource::new(Value::Object(object), origin);
    resource.set_name(&args.name);
    resource.set_namespace(&args.namespace);
    for (field, entries) in [
        ("labels", &options.labels),
        ("annotations", &options.annotations),
    ] {
        if !entries.is_empty() {
            resource
                .metadata_mut()
                .insert(field.to_owned(), text_map(entries));
        }
    }
    resource.needs_hash = !options.disable_name_suffix_hash;
    resource.behavior = match args.behavior.as_str() {
        "merge" => Behavior::Merge,
        "replace" => Behavior::Replace,
        _ => Behavior::Create,
    };
    Ok((resource, bytes))
}

fn text_map(entries: &Strings) -> Value {
    Value::Object(
        entries
            .iter()
            .map(|(key, value)| (key.clone(), Value::String(value.clone())))
            .collect(),
    )
}

/// Env files, then literals, then files, in the order kustomize reads them.
fn load_pairs(
    files: &ProjectFiles,
    dir: &str,
    args: &GeneratorArgs,
) -> Result<BTreeMap<String, String>, GeneratorProblem> {
    let mut pairs = BTreeMap::new();
    let mut add = |key: &str, value: &str| {
        if pairs.insert(key.to_owned(), value.to_owned()).is_some() {
            return Err(GeneratorProblem::Invalid(
                "The generator names the same key twice.",
            ));
        }
        Ok(())
    };

    let old_env = Some(&args.env).filter(|path| !path.is_empty());
    for path in args.envs.iter().chain(old_env) {
        let (_, text) = load_file(files, dir, path).map_err(GeneratorProblem::Path)?;
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        for line in text.lines().map(str::trim_start) {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (key, value) = line.split_once('=').unwrap_or((line, ""));
            if !key.is_empty() {
                add(key, value)?;
            }
        }
    }
    for literal in &args.literals {
        match literal.split_once('=') {
            Some((key, value)) if !key.is_empty() => add(key, without_quotes(value))?,
            _ => {
                return Err(GeneratorProblem::Invalid(
                    "A literal must have the form key=value.",
                ));
            }
        }
    }
    for source in &args.files {
        let (key, path) = match source.split_once('=') {
            None => (source.rsplit('/').next().unwrap_or(source), source.as_str()),
            Some((key, path)) if !key.is_empty() && !path.is_empty() && !path.contains('=') => {
                (key, path)
            }
            Some(_) => {
                return Err(GeneratorProblem::Invalid(
                    "A file must have the form path or key=path.",
                ));
            }
        };
        let (_, text) = load_file(files, dir, path).map_err(GeneratorProblem::Path)?;
        add(key, text)?;
    }
    Ok(pairs)
}

fn without_quotes(value: &str) -> &str {
    ['"', '\'']
        .into_iter()
        .find_map(|quote| value.strip_prefix(quote)?.strip_suffix(quote))
        .unwrap_or(value)
}

/// Kustomize breaks long values into lines, and those line breaks count in the name's hash.
fn encode_base64(value: &str) -> String {
    let encoded = base64::engine::general_purpose::STANDARD.encode(value);
    if encoded.len() < BASE64_LINE {
        return encoded;
    }
    let mut lines = String::with_capacity(encoded.len() + encoded.len() / BASE64_LINE + 1);
    for (index, character) in encoded.chars().enumerate() {
        if index > 0 && index % BASE64_LINE == 0 {
            lines.push('\n');
        }
        lines.push(character);
    }
    lines.push('\n');
    lines
}

/// Puts the data of `old` below the generator's own, for `behavior: merge`.
pub(super) fn merge_data(new: &mut Resource, old: &Resource) {
    let Value::Object(root) = &mut new.value else {
        return;
    };
    for field in ["data", "binaryData"] {
        let Some(Value::Object(old)) = old.value.get(field) else {
            continue;
        };
        let mut merged = old.clone();
        if let Some(Value::Object(own)) = root.remove(field) {
            merged.extend(own);
        }
        if !merged.is_empty() {
            root.insert(field.to_owned(), Value::Object(merged));
        }
    }
}

/// The hash kustomize appends to the name of a generated object.
///
/// Source: `api/hasher/hasher.go` of kustomize v5.8.1, which copies `pkg/kubectl/util/hash` of
/// Kubernetes. It is the SHA-256 (not FNV) of a JSON object with the kind, the name and the data,
/// cut to ten hex digits. Digits that could spell a word are swapped. The name is always empty,
/// because kustomize looks it up under the literal key `metadata/name`.
pub(super) fn name_hash(resource: &Resource) -> Option<String> {
    let kind = resource.kind();
    let mut content = Map::new();
    let field = |name: &str| resource.value.get(name).cloned();
    match kind {
        "ConfigMap" => {
            if let Some(binary @ Value::Object(_)) = field("binaryData") {
                content.insert("binaryData".to_owned(), binary);
            }
        }
        "Secret" => {
            content.insert(
                "type".to_owned(),
                field("type").unwrap_or_else(|| json!("")),
            );
            if let Some(text @ Value::Object(_)) = field("stringData") {
                content.insert("stringData".to_owned(), text);
            }
        }
        _ => return None,
    }
    content.insert("kind".to_owned(), json!(kind));
    content.insert("name".to_owned(), json!(""));
    content.insert(
        "data".to_owned(),
        field("data").unwrap_or_else(|| json!("")),
    );

    let digest = sha256_hex(go_json(&Value::Object(content)).as_bytes());
    let hash = digest
        .chars()
        .take(10)
        .map(|digit| match digit {
            '0' => 'g',
            '1' => 'h',
            '3' => 'k',
            'a' => 'm',
            'e' => 't',
            other => other,
        })
        .collect();
    Some(hash)
}
