//! One server-reported action on one managed resource. The server's current definition decides what
//! can run and which parameters it takes.

use super::super::connected::{ConnectedArgo, api_get};
use super::payload::resource_action_path;
use crate::models::{AppError, AppErrorKind, ArgoOperationRequest};
use serde_json::{Map, Value, json};

/// The action as Argo CD defines it now, and the exact parameters to send.
#[derive(Debug, PartialEq)]
pub(super) struct ResolvedResourceAction {
    pub(super) definition: Value,
    pub(super) parameters: Option<Value>,
}

fn unavailable(message: impl Into<String>) -> AppError {
    AppError::new(message, AppErrorKind::ArgoOperationUnavailable)
}

pub(super) async fn read_resource_action(
    connection: &ConnectedArgo,
    request: &ArgoOperationRequest,
) -> Result<ResolvedResourceAction, AppError> {
    resolve_resource_action(
        &api_get(connection, &resource_action_path(request)).await?,
        request,
    )
}

/// Refuses an action that Argo CD withdrew, disabled or redefined after the review.
pub(super) async fn verify_resource_action(
    connection: &ConnectedArgo,
    request: &ArgoOperationRequest,
    reviewed: Option<&Value>,
) -> Result<(), AppError> {
    let current = read_resource_action(connection, request).await?;
    if reviewed != Some(&current.definition) {
        return Err(unavailable(
            "resource action changed since operation review",
        ));
    }
    Ok(())
}

pub(super) fn resolve_resource_action(
    actions: &Value,
    request: &ArgoOperationRequest,
) -> Result<ResolvedResourceAction, AppError> {
    let action = request.resource_action.as_deref();
    let Some(reported) = actions
        .get("actions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|item| item.get("name").and_then(Value::as_str) == action || item.as_str() == action)
    else {
        return Err(unavailable("resource action is not reported by Argo CD"));
    };
    if reported.get("disabled").and_then(Value::as_bool) == Some(true) {
        return Err(unavailable("resource action is disabled by Argo CD"));
    }
    let definitions = reported
        .get("params")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    Ok(ResolvedResourceAction {
        // The icon is decoration. A change to it is not a change to the action.
        definition: json!({
            "name": action,
            "displayName": reported.get("displayName"),
            "params": definitions,
        }),
        parameters: resolve_parameters(definitions, request.resource_action_parameters.as_ref())?,
    })
}

fn resolve_parameters(
    definitions: &[Value],
    submitted: Option<&Value>,
) -> Result<Option<Value>, AppError> {
    let none = Map::new();
    let submitted = match submitted {
        None | Some(Value::Null) => &none,
        Some(Value::Object(values)) => values,
        Some(_) => {
            return Err(unavailable(
                "resource action parameters must be string values",
            ));
        }
    };
    let named = |name: &str| {
        definitions
            .iter()
            .any(|definition| definition.get("name").and_then(Value::as_str) == Some(name))
    };
    if submitted.keys().any(|name| !named(name)) {
        return Err(unavailable(
            "resource action parameter is not reported by Argo CD",
        ));
    }
    let mut resolved = Map::new();
    for definition in definitions {
        let Some(name) = definition.get("name").and_then(Value::as_str) else {
            return Err(unavailable("resource action parameter has no name"));
        };
        let default = definition
            .get("default")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty());
        let value = match submitted.get(name) {
            None | Some(Value::Null) => default,
            Some(Value::String(value)) => Some(value.as_str()).filter(|value| !value.is_empty()),
            Some(_) => {
                return Err(unavailable(
                    "resource action parameters must be string values",
                ));
            }
        };
        let Some(value) = value else {
            // Argo CD has no optional marker, so only an explicit one lets a value be left out.
            if definition.get("required").and_then(Value::as_bool) == Some(false) {
                continue;
            }
            return Err(unavailable("required resource action parameters missing"));
        };
        if !matches_type(definition.get("type").and_then(Value::as_str), value) {
            return Err(unavailable(format!(
                "resource action parameter {name} does not match its reported type"
            )));
        }
        resolved.insert(name.to_owned(), Value::String(value.to_owned()));
    }
    Ok((!resolved.is_empty()).then_some(Value::Object(resolved)))
}

/// Argo CD passes values as text. An unknown type stays the server's to check.
fn matches_type(kind: Option<&str>, value: &str) -> bool {
    match kind.map(str::to_ascii_lowercase).as_deref() {
        Some("int" | "integer") => value.parse::<i64>().is_ok(),
        Some("number" | "float") => value.parse::<f64>().is_ok_and(f64::is_finite),
        Some("bool" | "boolean") => matches!(value, "true" | "false"),
        _ => true,
    }
}
