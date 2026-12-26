//! `replacements`: copies a value from one object into fields of others.
//!
//! This follows `api/filters/replacement` of kustomize v5.8.1.

use super::super::project::ProjectFiles;
use super::config::{
    Kustomization, ReplacementArgs, ReplacementOptions, ReplacementSource, ReplacementTarget,
    drop_null_fields,
};
use super::field_path::Problem;
use super::files::load_file;
use super::object_path::{Matcher, get, get_mut, split};
use super::report::{Halt, Location, Report};
use super::resource::{
    Identity, Resource, WITHHELD_SECRET_VALUE, holds_secret_value, is_withheld_place,
};
use super::selector::CompiledSelector;
use super::yaml::{
    MAX_DEPTH, depth, go_json, go_json_pretty, parse_documents, plain_scalar, scalar_text, size,
};
use crate::commands::helpers::YamlBudget;
use crate::models::{ManifestDiagnosticCode as Code, ManifestDiagnosticSeverity as Severity};
use serde::Deserialize;
use serde_json::Value;

const DEFAULT_FIELD_PATH: &str = "metadata.name";
/// A wildcard can write a large value many times.
const MAX_WRITTEN_BYTES: usize = 8 * 1024 * 1024;

/// The value to write.
#[derive(Debug, Clone)]
struct Replacement {
    /// What goes into a scalar. The field keeps its own type.
    text: String,
    /// What takes the place of a map or a list.
    value: Value,
    is_secret: bool,
}

impl Replacement {
    fn is_scalar(&self) -> bool {
        !(self.value.is_object() || self.value.is_array())
    }
}

/// Reads the entries of `replacements`, including those kept in their own files.
pub(super) fn load(
    files: &ProjectFiles,
    kustomization: &Kustomization<'_>,
    report: &mut Report,
) -> Vec<(Location, ReplacementArgs)> {
    let mut loaded = Vec::new();
    for (location, args) in kustomization.list::<ReplacementArgs>("replacements", report) {
        if args.path.is_empty() {
            loaded.push((location, args));
            continue;
        }
        if args.source.is_some() || args.source_value.is_some() || !args.targets.is_empty() {
            report.error(
                Code::InvalidKustomization,
                "A replacement has either a path or its own source and targets.",
                &location,
            );
            continue;
        }
        let (path, text) = match load_file(files, &kustomization.dir, &args.path) {
            Ok(file) => file,
            Err(problem) => {
                report.error(problem.code(), problem.message(), &location);
                continue;
            }
        };
        match load_from_file(text, &mut report.budget.yaml) {
            Ok(entries) => loaded.extend(entries.into_iter().map(|(line, entry)| {
                let mut origin = location.origin.clone();
                origin.path.clone_from(&path);
                origin.line = Some(line);
                let place = Location {
                    origin,
                    field_path: None,
                };
                (place, entry)
            })),
            Err((code, message)) => report.error(code, message, &location),
        }
    }
    loaded
}

fn load_from_file(
    text: &str,
    budget: &mut YamlBudget,
) -> Result<Vec<(u32, ReplacementArgs)>, (Code, Problem)> {
    let invalid = |message| (Code::InvalidKustomization, message);
    let mut documents = parse_documents(text, budget).map_err(|failure| match failure.code {
        Code::LimitExceeded => (failure.code, failure.message),
        _ => invalid(failure.message),
    })?;
    if documents.len() != 1 {
        return Err(invalid("A replacement file holds exactly one document."));
    }
    let document = documents.remove(0);
    let mut value = document.value;
    drop_null_fields(&mut value);
    let entries = match value {
        Value::Array(entries) => entries,
        entry => vec![entry],
    };
    entries
        .iter()
        .map(|entry| {
            ReplacementArgs::deserialize(entry)
                .ok()
                .filter(|args| args.path.is_empty())
                .map(|args| (document.line, args))
                .ok_or_else(|| {
                    invalid(
                        "The replacement file has a field or value that kustomize does not accept.",
                    )
                })
        })
        .collect()
}

pub(super) fn apply(
    resources: &mut [Resource],
    args: &ReplacementArgs,
    location: &Location,
    report: &mut Report,
) -> Result<(), Halt> {
    let mut options = args
        .source
        .iter()
        .map(|source| &source.options)
        .chain(args.targets.iter().map(|target| &target.options));
    if options.any(|options| !options.encoding.is_empty()) {
        report.error(
            Code::UnsupportedKustomizeFeature,
            "Kustomize accepts the encoding option but ignores it. Remove it.",
            location,
        );
        return Ok(());
    }
    if args.targets.is_empty() {
        report.error(
            Code::InvalidKustomization,
            "A replacement needs at least one target.",
            location,
        );
        return Ok(());
    }
    let replacement = match (&args.source, &args.source_value) {
        (Some(source), None) => read_source(resources, source),
        (None, Some(text)) => Ok(Replacement {
            text: text.clone(),
            value: plain_scalar(text),
            is_secret: false,
        }),
        _ => Err("A replacement needs either a source or a sourceValue."),
    };
    let replacement = match replacement {
        Ok(replacement) => replacement,
        Err(message) => {
            report.error(Code::PatchFailed, message, location);
            return Ok(());
        }
    };
    for target in &args.targets {
        apply_to_target(resources, target, &replacement, location, report)?;
    }
    Ok(())
}

fn read_source(resources: &[Resource], source: &ReplacementSource) -> Result<Replacement, Problem> {
    let is_selected = |identity: Identity<'_>| {
        let fits = |wanted: &str, found: &str| wanted.is_empty() || wanted == found;
        fits(&source.group, identity.group())
            && fits(&source.version, identity.version())
            && fits(&source.kind, identity.kind)
            && fits(&source.name, identity.name)
            && fits(&source.namespace, identity.effective_namespace())
    };
    let mut selected = resources
        .iter()
        .filter(|resource| resource.any_identity(is_selected));
    let resource = selected
        .next()
        .ok_or("The source of the replacement matches no object.")?;
    if selected.next().is_some() {
        return Err("The source of the replacement matches more than one object.");
    }

    // Reading skips blank parts, so the check for Secret values must not see them either.
    let path: Vec<String> = split(field_path_or_default(&source.field_path))?
        .iter()
        .map(|part| part.trim().to_owned())
        .filter(|part| !part.is_empty())
        .collect();
    let value = get(&resource.value, &path)?
        .filter(|value| match value {
            Value::Null => false,
            Value::Array(items) => !items.is_empty(),
            Value::Object(fields) => !fields.is_empty(),
            _ => true,
        })
        .ok_or("The source of the replacement does not have this field, or it is empty.")?;
    let is_secret = resource.is_secret() && holds_secret_value(&path);
    let options = &source.options;
    if options.delimiter.is_empty() {
        return Ok(Replacement {
            text: scalar_text(value),
            value: value.clone(),
            is_secret,
        });
    }

    if value.is_object() || value.is_array() {
        return Err("A delimiter only works on text.");
    }
    let whole = scalar_text(value);
    let part = usize::try_from(options.index)
        .ok()
        .and_then(|index| whole.split(options.delimiter.as_str()).nth(index))
        .ok_or("The index of the source is outside the parts of its text.")?;
    let refined = if value.is_string() {
        Value::String(part.to_owned())
    } else {
        plain_scalar(part)
    };
    Ok(Replacement {
        text: part.to_owned(),
        value: refined,
        is_secret,
    })
}

fn field_path_or_default(path: &str) -> &str {
    if path.is_empty() {
        DEFAULT_FIELD_PATH
    } else {
        path
    }
}

fn apply_to_target(
    resources: &mut [Resource],
    target: &ReplacementTarget,
    replacement: &Replacement,
    location: &Location,
    report: &mut Report,
) -> Result<(), Halt> {
    let Some(select) = &target.select else {
        report.error(
            Code::InvalidKustomization,
            "The target of a replacement needs a select.",
            location,
        );
        return Ok(());
    };
    let rejects: Option<Vec<_>> = target.reject.iter().map(CompiledSelector::new).collect();
    let (Some(select), Some(rejects)) = (CompiledSelector::new(select), rejects) else {
        report.error(
            Code::InvalidKustomization,
            "The target of the replacement has an invalid pattern.",
            location,
        );
        return Ok(());
    };
    let paths: Result<Vec<_>, _> = if target.field_paths.is_empty() {
        split(DEFAULT_FIELD_PATH).map(|path| vec![path])
    } else {
        target
            .field_paths
            .iter()
            .map(|path| split(field_path_or_default(path)))
            .collect()
    };
    let paths = match paths {
        Ok(paths) => paths,
        Err(message) => {
            report.error(Code::InvalidKustomization, message, location);
            return Ok(());
        }
    };

    let mut is_used = false;
    for resource in resources {
        report.charge(64, location)?;
        if !select.selects_replacement_target(resource)
            || rejects.iter().any(|reject| reject.rejects(resource))
        {
            continue;
        }
        is_used = true;
        report.charge(size(&resource.value), location)?;
        let mut changed = resource.value.clone();
        let mut hides_value = false;
        let result = paths.iter().try_for_each(|path| {
            if replacement.is_secret && !(resource.is_secret() && is_withheld_place(path)) {
                hides_value = true;
                let marker = Replacement {
                    text: WITHHELD_SECRET_VALUE.to_owned(),
                    value: Value::String(WITHHELD_SECRET_VALUE.to_owned()),
                    is_secret: false,
                };
                write(&mut changed, path, &marker, &target.options)
            } else {
                write(&mut changed, path, replacement, &target.options)
            }
        });
        match result {
            Ok(()) => {
                report.charge(size(&changed), location)?;
                resource.value = changed;
                if hides_value {
                    report.object_error(
                        Code::UnsupportedKustomizeFeature,
                        "The replacement copies a Secret value into this object. KubeCove does \
                         not show it.",
                        location,
                        resource.reference(),
                    );
                }
            }
            Err(message) => {
                report.object_error(Code::PatchFailed, message, location, resource.reference());
            }
        }
    }
    if !is_used {
        report.add(
            Severity::Info,
            Code::PatchFailed,
            "The target of the replacement matches no object, so it changes nothing.",
            location,
            None,
        );
    }
    Ok(())
}

fn write(
    object: &mut Value,
    path: &[String],
    replacement: &Replacement,
    options: &ReplacementOptions,
) -> Result<(), Problem> {
    if path.len() + depth(&replacement.value) > MAX_DEPTH {
        return Err("The replacement nests values too deeply.");
    }
    let like = options.create.then_some(&replacement.value);
    let bytes = size(&replacement.value);
    let mut written = 0;
    let mut check_size = move || {
        written += bytes;
        if written > MAX_WRITTEN_BYTES {
            Err("The replacement writes too much data.")
        } else {
            Ok(())
        }
    };

    if let Some((text, rest)) = text_on_the_way(object, path)? {
        // Kustomize ignores the delimiter here.
        let mut inner = parse_json_text(text)?;
        Matcher::new(like, &mut |value, is_new| {
            check_size()?;
            set(value, is_new, replacement)
        })
        .apply(&mut inner, rest)?;
        let is_pretty = text.contains('\n') && text.contains("  ");
        *text = if is_pretty {
            go_json_pretty(&inner)
        } else {
            go_json(&inner)
        };
        return Ok(());
    }
    Matcher::new(like, &mut |value, is_new| {
        check_size()?;
        if options.delimiter.is_empty() {
            set(value, is_new, replacement)
        } else {
            set_part(value, is_new, replacement, options)
        }
    })
    .apply(object, path)
}

/// Text that the path continues into, with the rest of the path.
fn text_on_the_way<'a, 'p>(
    object: &'a mut Value,
    path: &'p [String],
) -> Result<Option<(&'a mut String, &'p [String])>, Problem> {
    let Some(end) = (1..path.len())
        .find(|end| matches!(get(object, &path[..*end]), Ok(Some(value)) if value.is_string()))
    else {
        return Ok(None);
    };
    let (start, rest) = path.split_at(end);
    Ok(match get_mut(object, start)? {
        Some(Value::String(text)) => Some((text, rest)),
        _ => None,
    })
}

fn parse_json_text(text: &str) -> Result<Value, Problem> {
    if !text.trim_start().starts_with(['{', '[']) {
        return Err("KubeCove can replace a value inside JSON text, but not inside other text.");
    }
    serde_json::from_str(text).map_err(|_| "The text that holds the target is not valid JSON.")
}

/// An existing scalar keeps its type. A new one gets the type that YAML gives the plain text.
fn set(value: &mut Value, is_new: bool, replacement: &Replacement) -> Result<(), Problem> {
    if !replacement.is_scalar() {
        if !is_new && !value.is_object() && !value.is_array() {
            return Err("A map or a list cannot take the place of a single value.");
        }
        *value = replacement.value.clone();
        return Ok(());
    }
    if value.is_object() || value.is_array() {
        *value = replacement.value.clone();
        return Ok(());
    }
    set_text(value, is_new, &replacement.text)
}

fn set_text(value: &mut Value, is_new: bool, text: &str) -> Result<(), Problem> {
    let read = plain_scalar(text);
    let is_accepted = match value {
        _ if is_new => true,
        Value::String(current) => {
            text.clone_into(current);
            return Ok(());
        }
        Value::Number(_) => read.is_number(),
        Value::Bool(_) => read.is_boolean(),
        _ => read.is_null(),
    };
    if !is_accepted {
        return Err("The new value does not fit the type of the field.");
    }
    *value = read;
    Ok(())
}

/// Replaces one part of a text, or adds one before or after it.
fn set_part(
    value: &mut Value,
    is_new: bool,
    replacement: &Replacement,
    options: &ReplacementOptions,
) -> Result<(), Problem> {
    if value.is_object() || value.is_array() || !replacement.is_scalar() {
        return Err("A delimiter only works on text.");
    }
    let current = if is_new {
        String::new()
    } else {
        scalar_text(value)
    };
    let mut parts: Vec<&str> = current.split(options.delimiter.as_str()).collect();
    match usize::try_from(options.index) {
        Err(_) => parts.insert(0, &replacement.text),
        Ok(index) => match parts.get_mut(index) {
            Some(part) => *part = &replacement.text,
            None => parts.push(&replacement.text),
        },
    }
    let text = parts.join(&options.delimiter);
    set_text(value, is_new, &text)
}
