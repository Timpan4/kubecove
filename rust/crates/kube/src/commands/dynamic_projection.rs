use crate::commands::flux_catalog::without_notification_secrets;
use crate::commands::helpers::{
    argo_app_name, extract_git_ops_owner, extract_helm_release, extract_owner_ref,
    extract_owner_ref_summary, k8s_creation_timestamp_to_rfc3339, k8s_timestamp_to_datetime,
    legacy_resource_health, resource_age_at,
};
use crate::commands::printer_columns::PrinterDefinitions;
use crate::models::{
    AppError, AppErrorKind, DiscoveredResourceKind, HealthAssessment, HealthAssessmentEvidence,
    HealthAssessmentInput, HealthAssessmentSource, HealthAssessmentState, ResourceFields,
    ResourceSummary, argo_health_assessment, condition_evidence, evaluate_health,
};
use chrono::{DateTime, Utc};
use kube::api::{ApiResource, DynamicObject};
use serde_json::Value;
use std::sync::Arc;

pub fn api_resource_from_discovered(
    resource_kind: &DiscoveredResourceKind,
) -> Result<ApiResource, AppError> {
    if resource_kind.version.trim().is_empty()
        || resource_kind.kind.trim().is_empty()
        || resource_kind.plural.trim().is_empty()
    {
        return Err(AppError::new(
            "invalid discovered resource kind",
            AppErrorKind::Cluster,
        ));
    }

    let resource = ApiResource {
        group: resource_kind.group.clone(),
        version: resource_kind.version.clone(),
        api_version: resource_kind.api_version.clone(),
        kind: resource_kind.kind.clone(),
        plural: resource_kind.plural.clone(),
    };
    crate::commands::helpers::validate_api_resource(&resource)?;
    Ok(resource)
}

pub fn dynamic_status_from_data(data: &Value) -> Option<String> {
    let status = data.get("status")?;
    if let Some(phase) = status.get("phase").and_then(Value::as_str) {
        return Some(phase.to_string());
    }

    let conditions = status.get("conditions").and_then(Value::as_array)?;
    if let Some(condition) = conditions.iter().find(|condition| {
        condition
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|condition_type| condition_type == "Ready")
    }) {
        let condition_status = condition.get("status").and_then(Value::as_str)?;
        return Some(format!("Ready: {condition_status}"));
    }

    conditions.first().and_then(|condition| {
        let condition_type = condition.get("type").and_then(Value::as_str)?;
        let condition_status = condition.get("status").and_then(Value::as_str)?;
        Some(format!("{condition_type}: {condition_status}"))
    })
}

pub fn dynamic_resource_summary(
    cluster_context: &str,
    resource_kind: &DiscoveredResourceKind,
    object: &DynamicObject,
) -> ResourceSummary {
    dynamic_resource_summary_at(cluster_context, resource_kind, object, Utc::now())
}

/// `dynamic_resource_summary` with the cells of the columns its version declares.
pub fn dynamic_resource_row(
    cluster_context: &str,
    resource_kind: &DiscoveredResourceKind,
    object: &DynamicObject,
    printer: Option<&PrinterDefinitions>,
) -> ResourceSummary {
    let now = Utc::now();
    let mut row = dynamic_resource_summary_at(cluster_context, resource_kind, object, now);
    if let Some(printer) = printer {
        let data =
            without_notification_secrets(&resource_kind.group, &resource_kind.kind, &object.data);
        row.printer = Some(Arc::new(printer.cells(&object.metadata, &data, now)));
    }
    row
}

pub fn dynamic_resource_summary_at(
    cluster_context: &str,
    resource_kind: &DiscoveredResourceKind,
    object: &DynamicObject,
    now: DateTime<Utc>,
) -> ResourceSummary {
    let git_ops_owner = extract_git_ops_owner(&object.metadata);
    let argo_app = argo_app_name(git_ops_owner.as_ref());
    // The health evidence keeps condition messages.
    let data =
        without_notification_secrets(&resource_kind.group, &resource_kind.kind, &object.data);
    let health_assessment = if is_argo_application(resource_kind) {
        argo_application_health_assessment(&data)
    } else {
        dynamic_health_assessment(&data)
    };

    ResourceSummary::from(ResourceFields {
        kind: resource_kind.kind.clone(),
        cluster: cluster_context.to_string(),
        name: object.metadata.name.clone().unwrap_or_default(),
        namespace: object.metadata.namespace.clone(),
        age: object
            .metadata
            .creation_timestamp
            .as_ref()
            .map(|time| k8s_timestamp_to_datetime(&time.0).unwrap_or(now))
            .map_or_else(|| "unknown".to_string(), |time| resource_age_at(time, now)),
        api_version: Some(resource_kind.api_version.clone()),
        group: Some(resource_kind.group.clone()),
        version: Some(resource_kind.version.clone()),
        plural: Some(resource_kind.plural.clone()),
        namespaced: Some(resource_kind.namespaced),
        dynamic: Some(true),
        health: legacy_resource_health(health_assessment.state),
        health_assessment,
        created_at: k8s_creation_timestamp_to_rfc3339(&object.metadata.creation_timestamp),
        status: dynamic_status_from_data(&data),
        ready: None,
        restarts: None,
        owner_ref: extract_owner_ref(&object.metadata),
        uid: object.metadata.uid.clone(),
        controller_owner: extract_owner_ref_summary(&object.metadata).map(Arc::new),
        argo_app,
        helm_release: extract_helm_release(&object.metadata),
        git_ops_owner,
        git_ops_ownership_partial: false,
        printer: None,
    })
}

#[cfg(feature = "bench-support")]
pub fn dynamic_resource_summaries_at(
    cluster_context: &str,
    resource_kind: &DiscoveredResourceKind,
    objects: &[DynamicObject],
    now: DateTime<Utc>,
) -> Vec<ResourceSummary> {
    objects
        .iter()
        .map(|object| dynamic_resource_summary_at(cluster_context, resource_kind, object, now))
        .collect()
}

fn is_argo_application(resource_kind: &DiscoveredResourceKind) -> bool {
    resource_kind.group == "argoproj.io" && resource_kind.kind == "Application"
}

fn argo_application_health_assessment(data: &Value) -> HealthAssessment {
    argo_health_assessment(
        data.pointer("/status/health/status")
            .and_then(Value::as_str),
        data.pointer("/status/sync/status").and_then(Value::as_str),
    )
}

fn dynamic_health_assessment(data: &Value) -> HealthAssessment {
    let conditions = data.pointer("/status/conditions").and_then(Value::as_array);
    let evidence: Vec<HealthAssessmentEvidence> = conditions
        .into_iter()
        .flatten()
        .filter_map(|condition| {
            let kind = condition.get("type")?.as_str()?;
            let status = condition.get("status")?.as_str()?;
            let state = match (kind, status) {
                ("Stalled", "True") | ("Ready" | "Healthy", "False") => {
                    HealthAssessmentState::Degraded
                }
                ("Reconciling", "True") => HealthAssessmentState::NeedsAttention,
                ("Ready" | "Healthy", "True") | ("Reconciling", "False") => {
                    HealthAssessmentState::Healthy
                }
                _ => HealthAssessmentState::Unknown,
            };
            matches!(kind, "Ready" | "Healthy" | "Reconciling" | "Stalled").then(|| {
                HealthAssessmentEvidence {
                    source: HealthAssessmentSource::Kubernetes,
                    raw: condition_evidence(condition),
                    state: Some(state),
                    current: true,
                    reason: format!("Kubernetes {kind} condition is {status}"),
                }
            })
        })
        .collect();
    evaluate_health(HealthAssessmentInput {
        recognized_semantics: !evidence.is_empty(),
        provider_available: true,
        evidence,
    })
}
