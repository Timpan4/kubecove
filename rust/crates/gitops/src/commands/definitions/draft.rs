//! A local draft: parsed, checked for what no controller accepts, and written back as files.
use super::size::Expanded;
use super::{error_at, plan_ref, title};
use crate::models::{
    AppError, AppErrorKind, DefinitionIssue, DeliveryProvider, PlanInputFile, PlanObjectRef,
    YamlEncoding, YamlViewMode,
};
use kube::api::DynamicObject;
use kubecove_kube::commands::address_secrets::{
    HIDDEN, NEW_HIDDEN, hide_addresses, is_plain, is_plain_user,
};
use kubecove_kube::commands::helpers::{
    normalize_k8s_yaml_value, serialize_json_value_document, validate_path_segment,
};
use serde::Deserialize;
use serde::de::DeserializeSeed;
use serde_json::Value;

const MAX_FILES: usize = 20;
const MAX_DEFINITIONS: usize = 20;
const MAX_BYTES: usize = 512 * 1024;
/// Starts an exported live definition that had token material.
const LEFT_OUT: &str = "\
# KubeCove left out each <hidden value>, because it can hold a token.
# Supply it before you use this file, best in a Secret that the definition names in secretRef.
";
const SUPPLY: &str = "KubeCove left out this value, because it can hold a token. Supply it, best in a Secret that secretRef names.";

/// `(group, kind)` with the provider that acts on it. Every other kind is refused.
const KINDS: &[(&str, &str, DeliveryProvider)] = &[
    ("argoproj.io", "Application", DeliveryProvider::Argo),
    ("argoproj.io", "ApplicationSet", DeliveryProvider::Argo),
    ("argoproj.io", "AppProject", DeliveryProvider::Argo),
    (
        "source.toolkit.fluxcd.io",
        "GitRepository",
        DeliveryProvider::Flux,
    ),
    (
        "source.toolkit.fluxcd.io",
        "OCIRepository",
        DeliveryProvider::Flux,
    ),
    (
        "source.toolkit.fluxcd.io",
        "HelmRepository",
        DeliveryProvider::Flux,
    ),
    (
        "source.toolkit.fluxcd.io",
        "HelmChart",
        DeliveryProvider::Flux,
    ),
    ("source.toolkit.fluxcd.io", "Bucket", DeliveryProvider::Flux),
    (
        "kustomize.toolkit.fluxcd.io",
        "Kustomization",
        DeliveryProvider::Flux,
    ),
    (
        "helm.toolkit.fluxcd.io",
        "HelmRelease",
        DeliveryProvider::Flux,
    ),
    (
        "image.toolkit.fluxcd.io",
        "ImageRepository",
        DeliveryProvider::Flux,
    ),
    (
        "image.toolkit.fluxcd.io",
        "ImagePolicy",
        DeliveryProvider::Flux,
    ),
    (
        "image.toolkit.fluxcd.io",
        "ImageUpdateAutomation",
        DeliveryProvider::Flux,
    ),
    (
        "notification.toolkit.fluxcd.io",
        "Alert",
        DeliveryProvider::Flux,
    ),
    (
        "notification.toolkit.fluxcd.io",
        "Provider",
        DeliveryProvider::Flux,
    ),
    (
        "notification.toolkit.fluxcd.io",
        "Receiver",
        DeliveryProvider::Flux,
    ),
];

/// One definition of a draft, without status and server fields.
#[derive(Clone)]
pub(super) struct Draft {
    pub(super) reference: PlanObjectRef,
    pub(super) object: DynamicObject,
    /// The file it was read from. Empty for a live object.
    pub(super) file: String,
}

impl Draft {
    /// Whether its name and namespace are real ones.
    pub(super) fn is_named(&self) -> bool {
        !is_placeholder(&self.reference.name)
            && !self
                .reference
                .namespace
                .as_deref()
                .is_some_and(is_placeholder)
    }
}

pub(super) struct Drafts {
    pub(super) provider: DeliveryProvider,
    pub(super) items: Vec<Draft>,
}

pub(super) fn provider_of(api_version: &str, kind: &str) -> Option<DeliveryProvider> {
    let group = api_version.split_once('/')?.0;
    KINDS
        .iter()
        .find(|known| known.0 == group && known.1 == kind)
        .map(|known| known.2)
}

pub(super) fn group_of(api_version: &str) -> &str {
    api_version.split_once('/').map_or("", |(group, _)| group)
}

fn invalid(message: impl Into<String>) -> AppError {
    AppError::new(message.into(), AppErrorKind::Validation)
}

/// Sources, projects and other things that definitions need, before what names them.
fn rank(kind: &str) -> u8 {
    match kind {
        "AppProject" | "GitRepository" | "OCIRepository" | "HelmRepository" | "Bucket"
        | "ImageRepository" | "Provider" => 0,
        "HelmChart" | "ImagePolicy" => 1,
        "ImageUpdateAutomation" | "Alert" | "Receiver" => 3,
        _ => 2,
    }
}

pub(super) fn parse(files: &[PlanInputFile]) -> Result<Drafts, AppError> {
    if files.len() > MAX_FILES
        || files.iter().map(|file| file.content.len()).sum::<usize>() > MAX_BYTES
    {
        return Err(invalid(format!(
            "A draft holds at most {MAX_FILES} files and 512 KiB."
        )));
    }
    refuse_expansion(files)?;
    let mut provider = None;
    let mut items: Vec<Draft> = Vec::new();
    for file in files {
        for document in serde_yaml::Deserializer::from_str(&file.content) {
            // The parser's text can quote the document, so only the position is repeated.
            let value = Value::deserialize(document).map_err(|error| {
                let line = error
                    .location()
                    .map_or_else(String::new, |at| format!(" at line {}", at.line()));
                invalid(format!("{} is not valid YAML{line}.", file.path))
            })?;
            if value.is_null() {
                continue;
            }
            let (draft, found) = definition(value, &file.path)?;
            if *provider.get_or_insert(found) != found {
                return Err(invalid(
                    "A draft holds definitions of Argo CD or of Flux, not both.",
                ));
            }
            if items.iter().any(|other| other.reference == draft.reference) {
                return Err(invalid(format!(
                    "The draft defines {} twice.",
                    title(&draft.reference)
                )));
            }
            items.push(draft);
        }
    }
    if items.len() > MAX_DEFINITIONS {
        return Err(invalid(format!(
            "A draft holds at most {MAX_DEFINITIONS} definitions."
        )));
    }
    let provider = provider.ok_or_else(|| invalid("The draft has no definition."))?;
    // The order of the Plan. Equal ranks keep the order of the files.
    items.sort_by_key(|draft| rank(&draft.reference.kind));
    Ok(Drafts { provider, items })
}

/// A few YAML aliases can repeat a long text thousands of times. Without them a draft always fits,
/// because every value and every character counts once.
fn refuse_expansion(files: &[PlanInputFile]) -> Result<(), AppError> {
    let mut left = 2 * MAX_BYTES;
    for file in files {
        for document in serde_yaml::Deserializer::from_str(&file.content) {
            // Any other error comes back with its position when the document is parsed.
            if Expanded(&mut left).deserialize(document).is_err() {
                break;
            }
        }
        if left == 0 {
            return Err(invalid(format!(
                "The YAML aliases in {} make the draft too large.",
                file.path
            )));
        }
    }
    Ok(())
}

fn definition(mut value: Value, path: &str) -> Result<(Draft, DeliveryProvider), AppError> {
    let field = |pointer: &str| {
        value
            .pointer(pointer)
            .and_then(Value::as_str)
            .filter(|text| !text.trim().is_empty())
            .map(str::to_owned)
    };
    let (Some(api_version), Some(kind)) = (field("/apiVersion"), field("/kind")) else {
        return Err(invalid(format!(
            "A document in {path} has no apiVersion or kind."
        )));
    };
    let Some(provider) = provider_of(&api_version, &kind) else {
        return Err(invalid(format!(
            "{path} holds a {kind} of {api_version}. A draft holds only Argo CD or Flux definitions."
        )));
    };
    let (Some(name), Some(namespace)) = (field("/metadata/name"), field("/metadata/namespace"))
    else {
        return Err(invalid(format!(
            "The {kind} in {path} needs metadata.name and metadata.namespace."
        )));
    };
    // A placeholder is reported with its field instead.
    for text in [&name, &namespace] {
        if !is_placeholder(text) {
            validate_path_segment(text, "resource name")?;
        }
    }
    normalize_k8s_yaml_value(&mut value, YamlViewMode::ApplyClean);
    if let Some(root) = value.as_object_mut() {
        root.remove("status");
    }
    let object: DynamicObject = serde_json::from_value(value)
        .map_err(|_| invalid(format!("The {kind} in {path} has unusable metadata.")))?;
    Ok((
        Draft {
            reference: PlanObjectRef {
                api_version,
                kind,
                namespace: Some(namespace),
                name,
            },
            object,
            file: path.to_owned(),
        },
        provider,
    ))
}

fn is_left_out(text: &str) -> bool {
    text.contains(HIDDEN) || text.contains(NEW_HIDDEN)
}

fn is_placeholder(text: &str) -> bool {
    text.split_once('<')
        .and_then(|(_, rest)| rest.split_once('>'))
        .is_some_and(|(name, _)| {
            !name.is_empty()
                && name
                    .chars()
                    .all(|character| character.is_ascii_alphabetic() || character == ' ')
        })
}

/// Placeholders and inline credentials. Both rule out a direct change.
pub(super) fn issues(drafts: &[Draft]) -> Vec<DefinitionIssue> {
    let mut issues = Vec::new();
    for draft in drafts {
        let mut add = |field: &str, message: &str| {
            issues.push(error_at(&draft.reference, field, message.to_owned()));
        };
        for (field, text) in [
            ("metadata.name", draft.object.metadata.name.as_deref()),
            (
                "metadata.namespace",
                draft.object.metadata.namespace.as_deref(),
            ),
        ] {
            if text.is_some_and(is_placeholder) {
                add(field, "Replace the placeholder.");
            }
        }
        for (key, text) in draft.object.metadata.annotations.iter().flatten() {
            if is_left_out(text) {
                add(&format!("metadata.annotations.{key}"), SUPPLY);
            }
        }
        // The controller runs it as soon as it is stored, before anyone reviewed a sync.
        if draft.reference.kind == "Application"
            && draft
                .object
                .data
                .get("operation")
                .is_some_and(|operation| !operation.is_null())
        {
            add(
                "operation",
                "A draft does not start a sync. Remove operation, and sync the Application afterwards.",
            );
        }
        walk(&draft.object.data, "", &mut |field, text| {
            if is_left_out(text) {
                add(field, SUPPLY);
            } else if is_placeholder(text) {
                add(field, "Replace the placeholder.");
            } else if holds_credentials(text) || is_address(field) && has_private_query(text) {
                add(
                    field,
                    "This address holds credentials. Reference an existing repository Secret instead.",
                );
            }
        });
    }
    issues
}

/// Whether a field is the address of a repository, chart or bucket. A Helm value or a substitution
/// with such a name is not, and neither is a pattern in `sourceRepos`.
fn is_address(field: &str) -> bool {
    let inside = |part: &str| field.split('.').any(|name| name == part);
    matches!(field, "spec.url" | "spec.endpoint")
        || field.ends_with(".repoURL")
            && !["values", "valuesObject", "substitute"]
                .into_iter()
                .any(inside)
}

/// Whether an address has a query or fragment that can hold a token.
fn has_private_query(address: &str) -> bool {
    address
        .find(['?', '#'])
        .is_some_and(|at| !is_plain(&address[at..]))
}

/// Whether a URL in `text` has a user with a password, or a token in its user part.
fn holds_credentials(text: &str) -> bool {
    text.match_indices("://").any(|(at, _)| {
        let authority = text[at + 3..]
            .split(|character: char| {
                character.is_whitespace() || matches!(character, '/' | '?' | '#')
            })
            .next()
            .unwrap_or_default();
        authority
            .rsplit_once('@')
            .is_some_and(|(user, _)| !user.is_empty() && !is_plain_user(&text[..at + 3], user))
    })
}

fn walk(value: &Value, field: &str, visit: &mut dyn FnMut(&str, &str)) {
    match value {
        Value::String(text) => visit(field, text),
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                walk(item, &format!("{field}[{index}]"), visit);
            }
        }
        Value::Object(fields) => {
            for (key, item) in fields {
                let field = if field.is_empty() {
                    key.clone()
                } else {
                    format!("{field}.{key}")
                };
                walk(item, &field, visit);
            }
        }
        _ => {}
    }
}

/// The object as a user edits it: no status, server fields, managed fields or pending operation.
pub(super) fn clean(object: &DynamicObject) -> Result<Value, AppError> {
    let mut value = serde_json::to_value(object)
        .map_err(|error| AppError::new(error.to_string(), AppErrorKind::Serialization))?;
    normalize_k8s_yaml_value(&mut value, YamlViewMode::ApplyClean);
    if let Some(root) = value.as_object_mut() {
        root.remove("status");
        root.remove("operation");
    }
    if let Some(annotations) = value
        .pointer_mut("/metadata/annotations")
        .and_then(Value::as_object_mut)
    {
        // kubectl's copy of the whole previous document.
        annotations.remove("kubectl.kubernetes.io/last-applied-configuration");
        if annotations.is_empty()
            && let Some(metadata) = value
                .pointer_mut("/metadata")
                .and_then(Value::as_object_mut)
        {
            metadata.remove("annotations");
        }
    }
    Ok(value)
}

/// YAML to show. Token material in addresses is hidden, and marked when `before` does not have it.
pub(super) fn shown(value: &Value, before: Option<&Value>) -> Result<String, AppError> {
    let mut shown = value.clone();
    hide_addresses(kind_of(value), &mut shown, before);
    serialize_json_value_document(&shown, YamlEncoding::Yaml)
}

fn kind_of(value: &Value) -> &str {
    value
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// A live definition as the start of a draft. The user supplies again what is hidden in it.
pub(super) fn export_live(object: &DynamicObject) -> Result<Vec<PlanInputFile>, AppError> {
    let before = clean(object)?;
    let mut after = before.clone();
    hide_addresses(kind_of(&before), &mut after, None);
    let hidden = after != before;
    let object = serde_json::from_value(after)
        .map_err(|error| AppError::new(error.to_string(), AppErrorKind::Serialization))?;
    let mut files = export(&[Draft {
        reference: plan_ref(&object),
        object,
        file: String::new(),
    }])?;
    for file in files.iter_mut().filter(|_| hidden) {
        file.content.insert_str(0, LEFT_OUT);
    }
    Ok(files)
}

/// One file per definition, named `<kind>-<name>.yaml`. A second one with that name also names its
/// namespace.
pub(super) fn export(drafts: &[Draft]) -> Result<Vec<PlanInputFile>, AppError> {
    let mut files: Vec<PlanInputFile> = Vec::with_capacity(drafts.len());
    for draft in drafts {
        let PlanObjectRef {
            kind,
            name,
            namespace,
            ..
        } = &draft.reference;
        let kind = kind.to_lowercase();
        // A placeholder is not a file name on every platform.
        let name: String = name
            .chars()
            .map(|character| match character {
                'a'..='z' | 'A'..='Z' | '0'..='9' | '-' | '.' => character,
                _ => '-',
            })
            .collect();
        let mut path = format!("{kind}-{name}.yaml");
        if files.iter().any(|file| file.path == path) {
            path = format!(
                "{kind}-{}-{name}.yaml",
                namespace.as_deref().unwrap_or("cluster")
            );
        }
        files.push(PlanInputFile {
            path,
            content: serialize_json_value_document(&clean(&draft.object)?, YamlEncoding::Yaml)?,
        });
    }
    Ok(files)
}

/// A live object as the only definition of a draft.
pub(super) fn from_live(object: &DynamicObject) -> Draft {
    Draft {
        reference: plan_ref(object),
        object: object.clone(),
        file: String::new(),
    }
}
