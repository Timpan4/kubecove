//! A digest of user-supplied values that tells two reviews apart and does not help to guess a value.
use crate::commands::helpers::session_scope::SessionScope;
use crate::models::{AppError, AppErrorKind, HelmOperationTarget};
use ring::hmac;
use serde_json::{Map, Value};
use std::{fmt::Write as _, sync::Arc, sync::OnceLock};

/// The key never leaves the process, and the session is part of the message, so two sessions with the
/// same values get different digests.
pub(super) fn of_values(
    target: &HelmOperationTarget,
    config: &Map<String, Value>,
) -> Result<String, AppError> {
    static KEY: OnceLock<hmac::Key> = OnceLock::new();
    let key = if let Some(key) = KEY.get() {
        key
    } else {
        let mut bytes = [0_u8; 32];
        getrandom::fill(&mut bytes).map_err(|_| {
            AppError::new("The system gave no random numbers.", AppErrorKind::Internal)
        })?;
        KEY.get_or_init(|| hmac::Key::new(hmac::HMAC_SHA256, &bytes))
    };
    let session = Arc::as_ptr(&SessionScope::current_or_process()).addr();
    let message = serde_json::json!([
        session,
        target.cluster_context,
        target.namespace,
        target.name,
        sorted(&Value::Object(config.clone())),
    ]);
    let tag = hmac::sign(key, message.to_string().as_bytes());
    Ok(tag.as_ref().iter().fold(String::new(), |mut hex, byte| {
        let _ = write!(hex, "{byte:02x}");
        hex
    }))
}

/// The order of keys has no meaning.
fn sorted(value: &Value) -> Value {
    match value {
        Value::Object(fields) => {
            let mut fields: Vec<_> = fields.iter().collect();
            fields.sort_by_key(|(key, _)| *key);
            Value::Object(
                fields
                    .into_iter()
                    .map(|(key, value)| (key.clone(), sorted(value)))
                    .collect(),
            )
        }
        Value::Array(items) => Value::Array(items.iter().map(sorted).collect()),
        value => value.clone(),
    }
}
