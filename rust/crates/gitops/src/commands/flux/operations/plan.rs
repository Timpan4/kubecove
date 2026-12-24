//! What each operation writes, when it is refused, and what a server dry run has to confirm.
use super::target::Live;
use crate::models::{
    AppError, AppErrorKind, FluxFieldChange, FluxOperationKind, RecoveryAction, YamlViewMode,
};
use chrono::{SecondsFormat, Utc};
use kube::api::DynamicObject;
use kubecove_kube::commands::helpers::normalize_k8s_yaml_value;
use serde_json::{Map, Value, json};

pub(super) const REQUESTED_AT: &str = "reconcile.fluxcd.io/requestedAt";
/// Fields named when admission also changes something else.
const MAX_NAMED: usize = 5;

/// Every operation, in display order.
pub(super) const OPERATIONS: [FluxOperationKind; 3] = [
    FluxOperationKind::Reconcile,
    FluxOperationKind::Suspend,
    FluxOperationKind::Resume,
];

/// Why the object's own state rules the operation out.
pub(super) fn blocked(operation: FluxOperationKind, live: &Live) -> Option<String> {
    let title = &live.title;
    if live.object.metadata.deletion_timestamp.is_some() {
        return Some(format!("{title} is being deleted."));
    }
    if live.kind == "HelmRepository" && live.text("/spec/type") == Some("oci") {
        return Some(
            "An OCI HelmRepository holds only settings. Flux does not reconcile it.".into(),
        );
    }
    match (operation, live.suspended()) {
        (FluxOperationKind::Suspend, true) => Some(format!("{title} is already suspended.")),
        (FluxOperationKind::Resume, false) => Some(format!("{title} is not suspended.")),
        // Flux records the token of a suspended object as handled without doing the work.
        (FluxOperationKind::Reconcile, true) => Some(format!(
            "{title} is suspended, so a reconcile request does nothing. Resume it first."
        )),
        _ => None,
    }
}

pub(super) fn action(operation: FluxOperationKind) -> RecoveryAction {
    match operation {
        FluxOperationKind::Reconcile => RecoveryAction::FluxReconcile,
        FluxOperationKind::Suspend => RecoveryAction::FluxSuspend,
        FluxOperationKind::Resume => RecoveryAction::FluxResume,
    }
}

pub(super) fn effect(operation: FluxOperationKind, live: &Live) -> String {
    let title = &live.title;
    match (operation, live.applies()) {
        (FluxOperationKind::Reconcile, true) => format!(
            "Ask Flux to reconcile {title} now, with the artifact its source already has. The source is not fetched again."
        ),
        (FluxOperationKind::Reconcile, false) => format!(
            "Ask Flux to fetch {title} now. Objects that use it reconcile when a new artifact is found."
        ),
        (FluxOperationKind::Suspend, true) => format!(
            "Stop Flux from reconciling {title} until it is resumed. What it already applied keeps running."
        ),
        (FluxOperationKind::Suspend, false) => format!(
            "Stop Flux from fetching {title} until it is resumed. Objects that use it keep the last artifact."
        ),
        (FluxOperationKind::Resume, true) => {
            format!("Let Flux reconcile {title} again, and ask it to start now.")
        }
        (FluxOperationKind::Resume, false) => {
            format!("Let Flux fetch {title} again, and ask it to start now.")
        }
    }
}

pub(super) struct Plan {
    /// The merge patch, with the reviewed UID and resourceVersion as preconditions.
    pub(super) patch: Value,
    pub(super) token: Option<String>,
    suspend: Option<bool>,
    annotations: Vec<&'static str>,
}

impl Plan {
    pub(super) fn new(operation: FluxOperationKind, live: &Live, uid: &str) -> Self {
        let suspend = match operation {
            FluxOperationKind::Suspend => Some(true),
            FluxOperationKind::Resume => Some(false),
            FluxOperationKind::Reconcile => None,
        };
        let mut annotations = Vec::new();
        if operation != FluxOperationKind::Suspend {
            annotations.push(REQUESTED_AT);
        }
        let token = (!annotations.is_empty())
            .then(|| Utc::now().to_rfc3339_opts(SecondsFormat::Nanos, true));

        let mut patch = json!({
            "metadata": { "uid": uid, "resourceVersion": live.resource_version }
        });
        if let Some(token) = &token {
            let written: Map<_, _> = annotations
                .iter()
                .map(|key| ((*key).to_string(), json!(token)))
                .collect();
            patch["metadata"]["annotations"] = Value::Object(written);
        }
        if let Some(suspend) = suspend {
            patch["spec"] = json!({ "suspend": suspend });
        }
        Self {
            patch,
            token,
            suspend,
            annotations,
        }
    }

    /// The written fields. Fails when the dry run shows that the cluster would store other values.
    pub(super) fn changes(
        &self,
        live: &Live,
        after: &DynamicObject,
    ) -> Result<Vec<FluxFieldChange>, AppError> {
        let mut changes = Vec::new();
        if let Some(suspend) = self.suspend {
            let stored = crate::commands::json::at(&after.data, "/spec/suspend");
            if stored != Some(&Value::Bool(suspend)) {
                return Err(not_kept("spec.suspend"));
            }
            changes.push(FluxFieldChange {
                field: "spec.suspend".into(),
                before: live.at("/spec/suspend").map(Value::to_string),
                after: stored.map(Value::to_string),
            });
        }
        for key in &self.annotations {
            let field = format!("metadata.annotations[\"{key}\"]");
            let stored = after
                .metadata
                .annotations
                .as_ref()
                .and_then(|annotations| annotations.get(*key));
            if stored != self.token.as_ref() {
                return Err(not_kept(&field));
            }
            changes.push(FluxFieldChange {
                field,
                before: live.annotation(key).map(str::to_string),
                after: stored.cloned(),
            });
        }
        Ok(changes)
    }

    /// Fields the dry run changed besides the patch, such as those set by an admission webhook.
    pub(super) fn side_effects(
        &self,
        live: &Live,
        reviewed_after: &Value,
    ) -> Result<Vec<String>, AppError> {
        let mut expected = value(&live.object)?;
        merge(&mut expected, &self.patch);
        normalize_k8s_yaml_value(&mut expected, YamlViewMode::ApplyClean);
        let mut fields = Vec::new();
        differences(&expected, reviewed_after, String::new(), &mut fields);
        Ok(fields)
    }
}

/// What the dry run returned, without the fields that change by themselves.
pub(super) fn reviewed_value(object: &DynamicObject) -> Result<Value, AppError> {
    let mut value = value(object)?;
    normalize_k8s_yaml_value(&mut value, YamlViewMode::ApplyClean);
    Ok(value)
}

fn value(object: &DynamicObject) -> Result<Value, AppError> {
    kubecove_kube::commands::helpers::resource_json_value(object)
}

fn not_kept(field: &str) -> AppError {
    AppError::new(
        format!("The cluster does not keep the value this operation writes to {field}."),
        AppErrorKind::AdmissionDenied,
    )
}

/// Applies a merge patch without `null` values, which no operation writes.
fn merge(target: &mut Value, patch: &Value) {
    match (target, patch) {
        (Value::Object(target), Value::Object(patch)) => {
            for (key, value) in patch {
                merge(target.entry(key.clone()).or_insert(Value::Null), value);
            }
        }
        (target, patch) => *target = patch.clone(),
    }
}

fn differences(expected: &Value, found: &Value, path: String, fields: &mut Vec<String>) {
    if fields.len() == MAX_NAMED || expected == found {
        return;
    }
    let (Value::Object(expected), Value::Object(found)) = (expected, found) else {
        fields.push(path);
        return;
    };
    let mut keys: Vec<_> = expected.keys().chain(found.keys()).collect();
    keys.sort_unstable();
    keys.dedup();
    for key in keys {
        let path = if path.is_empty() {
            key.clone()
        } else {
            format!("{path}.{key}")
        };
        differences(
            expected.get(key).unwrap_or(&Value::Null),
            found.get(key).unwrap_or(&Value::Null),
            path,
            fields,
        );
    }
}
