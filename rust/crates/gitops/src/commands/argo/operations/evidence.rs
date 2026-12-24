//! What the live Application records about its operations. A review reads it to show the user what
//! they act on, and execution reads it again to refuse when it changed.

use super::super::transport::safe_message;
use super::resolve::recorded_retry;
use crate::commands::delivery::redact::without_credentials;
use crate::models::{
    AppError, AppErrorKind, ArgoActiveOperation, ArgoOperationRequest, ArgoRecordedSync,
    ArgoRecordedSyncResource,
};
use serde_json::Value;

fn unavailable(message: &str) -> AppError {
    AppError::new(message, AppErrorKind::ArgoOperationUnavailable)
}

fn text(value: &Value, pointer: &str) -> Option<String> {
    value
        .pointer(pointer)
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn flag(value: &Value, pointer: &str) -> bool {
    value.pointer(pointer).and_then(Value::as_bool) == Some(true)
}

fn items<'a>(value: &'a Value, pointer: &str) -> impl Iterator<Item = &'a Value> {
    value
        .pointer(pointer)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
}

fn operation_state(application: &Value) -> Option<&Value> {
    application
        .pointer("/status/operationState")
        .filter(|state| !state.is_null())
}

fn operation_requested(application: &Value) -> bool {
    application
        .get("operation")
        .is_some_and(|operation| !operation.is_null())
}

/// Argo CD runs one operation at a time. A second one would be refused, or mixed into the first
/// when it is patched into the Application.
pub(super) fn ensure_no_operation(application: &Value) -> Result<(), AppError> {
    let phase = operation_state(application).and_then(|state| text(state, "/phase"));
    if operation_requested(application)
        || matches!(phase.as_deref(), Some("Running" | "Terminating"))
    {
        return Err(unavailable(
            "an Argo CD operation is still in progress; wait for it to finish",
        ));
    }
    Ok(())
}

/// Argo CD forces a sync only through its strategy. It ignores `Force=true` among the options.
fn forced_by_strategy(sync: &Value) -> bool {
    ["/syncStrategy", "/strategy"].iter().any(|strategy| {
        flag(sync, &format!("{strategy}/apply/force"))
            || flag(sync, &format!("{strategy}/hook/force"))
    })
}

/// Argo CD runs no hooks for the apply strategy, nor for a sync of selected resources.
fn skips_hooks(sync: &Value) -> bool {
    ["/syncStrategy/apply", "/strategy/apply"]
        .iter()
        .any(|apply| sync.pointer(apply).is_some_and(|apply| !apply.is_null()))
        || items(sync, "/resources").next().is_some()
}

fn initiated_by(state: &Value) -> Option<String> {
    text(state, "/operation/initiatedBy/username").or_else(|| {
        flag(state, "/operation/initiatedBy/automated").then(|| "automated sync".to_owned())
    })
}

/// The operation Argo CD is running now. Argo CD terminates whichever one that is, so a review has
/// to name it.
pub(super) fn active_operation(application: &Value) -> Result<ArgoActiveOperation, AppError> {
    let state = operation_state(application);
    let phase = state.and_then(|state| text(state, "/phase"));
    if phase.as_deref() == Some("Terminating") {
        return Err(unavailable(
            "Argo CD is already terminating the running operation",
        ));
    }
    if let (Some(state), Some(phase)) = (state, phase.filter(|phase| phase == "Running")) {
        return Ok(ArgoActiveOperation {
            started_at: text(state, "/startedAt").ok_or_else(|| {
                unavailable("Argo CD does not report when the running operation started")
            })?,
            phase,
            revision: text(state, "/syncResult/revision")
                .or_else(|| text(state, "/operation/sync/revision")),
            initiated_by: initiated_by(state),
        });
    }
    Err(unavailable(if operation_requested(application) {
        "Argo CD has not started the requested operation yet"
    } else {
        "no Argo CD operation is running"
    }))
}

pub(super) fn verify_active_operation(
    application: &Value,
    request: &ArgoOperationRequest,
) -> Result<(), AppError> {
    let active = active_operation(application)?;
    if request.expected_operation_started_at.as_deref() != Some(active.started_at.as_str()) {
        return Err(unavailable(
            "another Argo CD operation replaced the one you reviewed",
        ));
    }
    Ok(())
}

/// The last recorded sync: its settings to show, and the raw operation to replay.
pub(super) fn recorded_sync(application: &Value) -> Result<(ArgoRecordedSync, &Value), AppError> {
    let missing = || unavailable("no recorded sync operation to retry");
    let state = operation_state(application).ok_or_else(missing)?;
    let sync = state
        .pointer("/operation/sync")
        .filter(|sync| !sync.is_null())
        .ok_or_else(missing)?;
    let started_at = text(state, "/startedAt").ok_or_else(missing)?;
    let phase = text(state, "/phase").ok_or_else(missing)?;
    ensure_no_operation(application)?;
    let sync_options: Vec<String> = items(sync, "/syncOptions")
        .chain(items(sync, "/syncOptions/items"))
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    let recorded = ArgoRecordedSync {
        started_at,
        phase,
        message: text(state, "/message")
            .map(|message| safe_message(&without_credentials(&message))),
        initiated_by: initiated_by(state),
        revision: text(sync, "/revision"),
        revisions: items(sync, "/revisions")
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        prune: flag(sync, "/prune"),
        dry_run: flag(sync, "/dryRun"),
        force: forced_by_strategy(sync),
        skips_hooks: skips_hooks(sync),
        sync_options,
        resources: items(sync, "/resources")
            .map(|resource| ArgoRecordedSyncResource {
                group: text(resource, "/group"),
                kind: text(resource, "/kind"),
                namespace: text(resource, "/namespace"),
                name: text(resource, "/name"),
            })
            .collect(),
    };
    Ok((recorded, sync))
}

pub(super) fn verify_recorded_sync(
    application: &Value,
    request: &ArgoOperationRequest,
) -> Result<(), AppError> {
    let (recorded, sync) = recorded_sync(application)?;
    if request.expected_operation_started_at.as_deref() != Some(recorded.started_at.as_str())
        || recorded_retry(request, application, sync)?.sync_payload != request.sync_payload
    {
        return Err(unavailable(
            "the recorded sync changed since operation review",
        ));
    }
    Ok(())
}
