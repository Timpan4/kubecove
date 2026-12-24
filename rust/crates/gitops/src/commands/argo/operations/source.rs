//! What the live Application's spec contributes to a sync. Argo CD's sync request names no source,
//! so the current spec decides what runs.

use crate::models::{AppError, AppErrorKind};
use serde_json::{Value, json};

/// Values a user wrote. An empty one in them can still mean something.
const VERBATIM_FIELDS: [&str; 5] = [
    "commonAnnotations",
    "commonLabels",
    "options",
    "parameters",
    "valuesObject",
];

enum CurrentSources<'a> {
    Single(Value),
    Multiple(&'a [Value]),
}

fn unavailable(message: &str) -> AppError {
    AppError::new(message, AppErrorKind::ArgoOperationUnavailable)
}

fn present<'a>(value: &'a Value, pointer: &str) -> Option<&'a Value> {
    value.pointer(pointer).filter(|value| !value.is_null())
}

/// Picks sources as Argo CD does: a hydrator wins, and even one entry in `sources` is multi-source.
fn current_sources(application: &Value) -> CurrentSources<'_> {
    if let Some(hydrator) = present(application, "/spec/sourceHydrator") {
        let text = |pointer: &str| {
            hydrator
                .pointer(pointer)
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
        };
        return CurrentSources::Single(json!({
            "repoURL": text("/syncSource/repoURL").or_else(|| text("/drySource/repoURL")),
            "path": text("/syncSource/path"),
            "targetRevision": text("/syncSource/targetBranch"),
        }));
    }
    match present(application, "/spec/sources").and_then(Value::as_array) {
        Some(sources) if !sources.is_empty() => CurrentSources::Multiple(sources),
        _ => CurrentSources::Single(
            present(application, "/spec/source")
                .cloned()
                .unwrap_or_default(),
        ),
    }
}

/// The options Argo CD uses for a sync that names none.
pub(super) fn application_sync_options(application: &Value) -> Vec<String> {
    present(application, "/spec/syncPolicy/syncOptions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

/// The Argo CD server copies this into each operation. A direct Application patch has to as well,
/// because the controller reads it only from the operation.
pub(super) fn application_retry(application: &Value) -> Option<Value> {
    present(application, "/spec/syncPolicy/retry").cloned()
}

/// Argo CD ignores a single revision for a multi-source Application and syncs its own targets.
pub(super) fn refuse_ignored_revision(
    application: &Value,
    revision: Option<&str>,
) -> Result<(), AppError> {
    if revision.is_some_and(|revision| !revision.is_empty())
        && matches!(current_sources(application), CurrentSources::Multiple(_))
    {
        return Err(unavailable(
            "Argo CD ignores a single revision for an Application with several sources",
        ));
    }
    Ok(())
}

/// Argo CD records the sources a sync used. Replaying its settings on other sources would be a
/// different sync.
pub(super) fn verify_recorded_sources(application: &Value, sync: &Value) -> Result<(), AppError> {
    let recorded_source = match present(sync, "/source") {
        // A multi-source rollback records an empty source beside its sources.
        Some(source) if source.is_object() => Some(canonical(source)).filter(|v| !is_empty(v)),
        Some(_) => return Err(unavailable("recorded sync source is invalid")),
        None => None,
    };
    let recorded_sources = match present(sync, "/sources") {
        Some(Value::Array(sources)) => sources.as_slice(),
        Some(_) => return Err(unavailable("recorded sync sources are invalid")),
        None => &[],
    };
    let current = current_sources(application);
    let same = match &current {
        CurrentSources::Multiple(current) if !recorded_sources.is_empty() => recorded_sources
            .iter()
            .map(canonical)
            .eq(current.iter().map(canonical)),
        CurrentSources::Single(current) if recorded_sources.is_empty() => recorded_source
            .as_ref()
            .is_none_or(|recorded| *recorded == canonical(current)),
        CurrentSources::Multiple(_) => recorded_source.is_none(),
        CurrentSources::Single(_) => false,
    };
    if !same {
        return Err(unavailable(
            "the Application's source changed since the recorded sync; review a new sync instead",
        ));
    }
    let revisions = match present(sync, "/revisions") {
        Some(Value::Array(revisions)) if revisions.iter().all(Value::is_string) => revisions.len(),
        Some(_) => return Err(unavailable("recorded sync revisions are invalid")),
        None => 0,
    };
    let sources = match current {
        CurrentSources::Multiple(sources) => sources.len(),
        CurrentSources::Single(_) => 0,
    };
    if revisions != 0 && revisions != sources {
        return Err(unavailable(
            "recorded sync revisions do not match the Application's sources",
        ));
    }
    refuse_ignored_revision(application, sync.get("revision").and_then(Value::as_str))
}

/// With automated sync on, the Argo CD server only accepts the revisions the Application follows.
/// A review that says so beats a refusal after confirmation.
pub(super) fn refuse_automated_override(
    application: &Value,
    payload: &Value,
) -> Result<(), AppError> {
    let automated = present(application, "/spec/syncPolicy/automated")
        .is_some_and(|automated| automated.get("enabled") != Some(&Value::Bool(false)));
    if !automated || payload.get("dryRun") == Some(&Value::Bool(true)) {
        return Ok(());
    }
    let overrides = |source: &Value, revision: Option<&Value>| {
        let text = |value: Option<&Value>| {
            value
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
                .map(str::to_owned)
        };
        text(revision).is_some_and(|revision| {
            revision != text(source.get("targetRevision")).unwrap_or_else(|| "HEAD".into())
        })
    };
    let refused = match current_sources(application) {
        CurrentSources::Single(source) => overrides(&source, payload.get("revision")),
        CurrentSources::Multiple(sources) => sources.iter().enumerate().any(|(index, source)| {
            let revisions = payload.get("revisions");
            overrides(source, revisions.and_then(|revisions| revisions.get(index)))
        }),
    };
    if refused {
        return Err(unavailable(
            "with automated sync on, Argo CD only syncs the revision the Application follows; \
             review a new sync instead",
        ));
    }
    Ok(())
}

/// Argo CD leaves empty fields out when it records a source, and a hand-written spec can keep them.
fn canonical(value: &Value) -> Value {
    match value {
        Value::Object(fields) => fields
            .iter()
            .map(|(name, value)| {
                let verbatim = VERBATIM_FIELDS.contains(&name.as_str());
                let value = if verbatim {
                    value.clone()
                } else {
                    canonical(value)
                };
                (name.clone(), value)
            })
            .filter(|(_, value)| !is_empty(value))
            .collect(),
        Value::Array(items) => items.iter().map(canonical).collect(),
        other => other.clone(),
    }
}

fn is_empty(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => true,
        Value::String(text) => text.is_empty(),
        Value::Array(items) => items.is_empty(),
        Value::Object(fields) => fields.is_empty(),
        Value::Bool(true) | Value::Number(_) => false,
    }
}
