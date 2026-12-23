//! Read-only trace of Flux image automation and notifications.
//!
//! `image` finds the objects between an image scan and the Pods that run it, `steps` decides how
//! far the selected tag got, and `notification` follows Receivers and Alerts.
mod image;
mod notification;
mod pods;
mod steps;

#[cfg(test)]
mod tests;

use super::object::{FluxObject, Reader, group_of};
use crate::commands::delivery::{identity, read_gap, replaced_gap};
use crate::commands::{BackendCancellationRegistry, ClusterAccess, FiniteRead, diagnostic_field};
use crate::models::{
    AppError, AppErrorKind, DeliveryEvidence, DeliveryGap, DeliveryGapReason, DeliveryIdentity,
    DeliveryObjectRef, DeliveryStatusFact, FluxAutomationSupport, FluxAutomationTarget,
    FluxAutomationTrace, FluxTraceObject, FluxTraceRole,
};
use crate::runtime::State;
use chrono::{SecondsFormat, Utc};
use kube::Client;
use kubecove_kube::commands::flux_catalog::{FLUX_KINDS, notification_text};
use kubecove_kube::commands::helpers::{validate_namespace, validate_path_segment};
use std::collections::BTreeSet;

const IMAGE_GROUP: &str = "image.toolkit.fluxcd.io";
const NOTIFICATION_GROUP: &str = "notification.toolkit.fluxcd.io";

pub async fn get_flux_automation_trace(
    cluster_context: String,
    target: FluxAutomationTarget,
    kubeconfig_env_var: Option<String>,
    request_id: Option<String>,
    cancel_scope: Option<String>,
    cancellations: State<'_, BackendCancellationRegistry>,
) -> Result<FluxAutomationTrace, AppError> {
    validate(&cluster_context, &target)?;
    FiniteRead::new("get_flux_automation_trace")
        .label("context", &cluster_context)
        .label("kind", &target.kind)
        .label("namespace", &target.namespace)
        .label("name", &target.name)
        .cancellable(&cancellations, cancel_scope, request_id)
        .run(
            Box::pin(async move {
                let client = ClusterAccess::resolve(kubeconfig_env_var.as_deref())?
                    .read_client(&cluster_context)
                    .await?;
                trace(&client, &cluster_context, &target).await
            }),
            |trace| {
                vec![
                    diagnostic_field("image_paths", trace.image_paths.len()),
                    diagnostic_field("gaps", trace.gaps.len()),
                ]
            },
        )
        .await
}

fn validate(cluster: &str, target: &FluxAutomationTarget) -> Result<(), AppError> {
    let group = target.api_version.split('/').next().unwrap_or_default();
    if group_of(&target.kind) != Some(group) || ![IMAGE_GROUP, NOTIFICATION_GROUP].contains(&group)
    {
        return Err(AppError::new(
            "unsupported Flux automation kind",
            AppErrorKind::UnsupportedOperation,
        ));
    }
    if cluster.trim().is_empty() {
        return Err(AppError::new(
            "a Flux automation trace requires an exact context",
            AppErrorKind::Validation,
        ));
    }
    validate_path_segment(&target.name, "resource name")?;
    validate_namespace(Some(&target.namespace))
}

/// Whether `KubeCove` knows the fields of `kind` at `api_version`.
fn interprets(kind: &str, api_version: &str) -> bool {
    let version = api_version.rsplit('/').next().unwrap_or_default();
    match kind {
        "Provider" | "Alert" => matches!(version, "v1beta3" | "v1beta2"),
        _ => matches!(version, "v1" | "v1beta2"),
    }
}

async fn trace(
    client: &Client,
    cluster: &str,
    target: &FluxAutomationTarget,
) -> Result<FluxAutomationTrace, AppError> {
    let mut trace = FluxAutomationTrace {
        cluster: cluster.to_string(),
        read_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
        object: DeliveryObjectRef {
            cluster: cluster.to_string(),
            api_version: Some(target.api_version.clone()),
            kind: target.kind.clone(),
            namespace: Some(target.namespace.clone()),
            name: target.name.clone(),
            uid: target.uid.clone(),
        },
        identity: DeliveryIdentity::Unreadable,
        support: FluxAutomationSupport::Unavailable,
        image_paths: Vec::new(),
        notification: Vec::new(),
        notes: Vec::new(),
        gaps: Vec::new(),
    };
    let images = group_of(&target.kind) == Some(IMAGE_GROUP);
    // A Receiver or an Alert can name any Flux kind.
    let groups: BTreeSet<&str> = if images {
        BTreeSet::from([IMAGE_GROUP, "source.toolkit.fluxcd.io"])
    } else {
        FLUX_KINDS.iter().map(|(group, ..)| *group).collect()
    };
    let groups: Vec<&str> = groups.into_iter().collect();
    let reader = match Reader::discover_groups(client, cluster, &groups).await {
        Ok(reader) => reader,
        Err(error) => {
            trace.gaps.push(read_gap(error, trace.object.clone())?);
            return Ok(trace);
        }
    };
    let reference = reader.reference(&target.kind, &target.namespace, &target.name);
    match &reference.api_version {
        Some(version) if interprets(&target.kind, version) => {
            trace.support = FluxAutomationSupport::Supported;
        }
        Some(version) => {
            trace.support = FluxAutomationSupport::UnknownVersion;
            trace.object.api_version = Some(version.clone());
            return Ok(trace);
        }
        None if reader.hides(&target.kind) => {
            trace.gaps.push(unread(
                DeliveryGapReason::Unavailable,
                format!("API discovery is unavailable for {}.", target.kind),
                &trace.object,
            ));
            return Ok(trace);
        }
        None => {
            trace.support = FluxAutomationSupport::NotInstalled;
            return Ok(trace);
        }
    }
    let opened = match reader.get(&reference).await? {
        Ok(object) => object,
        Err(gap) => {
            if gap.reason == DeliveryGapReason::Missing {
                trace.identity = DeliveryIdentity::Missing;
            }
            trace.gaps.push(gap);
            return Ok(trace);
        }
    };
    trace.identity = identity(target.uid.as_deref(), opened.reference.uid.as_deref());
    trace.object = opened.reference.clone();
    if trace.identity == DeliveryIdentity::Replaced {
        trace.gaps.push(replaced_gap(&opened.reference));
        return Ok(trace);
    }
    if images {
        image::follow(client, &reader, opened, &mut trace).await?;
    } else {
        notification::follow(&reader, opened, &mut trace).await?;
    }
    Ok(trace)
}

fn unread(
    reason: DeliveryGapReason,
    message: impl Into<String>,
    object: &DeliveryObjectRef,
) -> DeliveryGap {
    DeliveryGap {
        reason,
        message: message.into(),
        object: Some(object.clone()),
    }
}

fn fact(label: &str, value: impl Into<String>, evidence: DeliveryEvidence) -> DeliveryStatusFact {
    DeliveryStatusFact {
        label: label.to_string(),
        value: value.into(),
        message: None,
        evidence,
    }
}

/// The holds and conditions every Flux object reports.
fn state_facts(object: &FluxObject) -> Vec<DeliveryStatusFact> {
    let mut facts = Vec::new();
    if object.suspended() {
        facts.push(fact(
            "Suspended",
            "Yes",
            object.declared(object.suspended_by()),
        ));
    }
    for kind in ["Ready", "Stalled"] {
        let Some(condition) = object.condition(kind) else {
            continue;
        };
        let mut text = condition.text();
        if !condition.current {
            text.push_str(" (reported for an older spec)");
        }
        let kind_name = &object.reference.kind;
        text = notification_text(group_of(kind_name).unwrap_or_default(), kind_name, text);
        facts.push(DeliveryStatusFact {
            label: kind.to_string(),
            value: condition.status.to_string(),
            message: Some(text).filter(|text| !text.is_empty()),
            evidence: condition.evidence(),
        });
    }
    if !facts.iter().any(|fact| fact.label == "Ready") {
        facts.push(fact(
            "Ready",
            "Not reported",
            object.reported("status.conditions"),
        ));
    }
    facts
}

fn traced(
    role: FluxTraceRole,
    object: &FluxObject,
    mut facts: Vec<DeliveryStatusFact>,
) -> FluxTraceObject {
    facts.extend(state_facts(object));
    FluxTraceObject {
        role,
        object: object.reference.clone(),
        facts,
    }
}

/// Whether the controller refused a reference to another namespace.
fn refused(object: &FluxObject) -> bool {
    ["Ready", "Stalled"].into_iter().any(|kind| {
        object
            .condition(kind)
            // One from an older spec can name another reference.
            .is_some_and(|condition| condition.current && condition.reason == "AccessDenied")
    })
}
