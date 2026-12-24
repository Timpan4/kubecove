//! Read-only evidence of what one reviewed delivery operation did.
//!
//! Argo CD and Flux share these two reads: a snapshot before the write, and a report that
//! compares the live objects with it. Neither submits, repeats or cancels an operation.
//!
//! `controller` and `workloads` read. The other modules only judge what was read, so each rule has a test without a cluster.
mod argo;
mod controller;
mod flux;
mod judge;
mod reviewed;
mod revision;
mod stages;
mod workloads;

#[cfg(test)]
mod tests;

use crate::commands::delivery::argo::GROUP as ARGO_GROUP;
use crate::commands::delivery::flux::object::{group_of, title};
use crate::commands::{BackendCancellationRegistry, ClusterAccess, FiniteRead, diagnostic_field};
use crate::models::{
    AppError, AppErrorKind, DeliveryGap, DeliveryGapReason, DeliveryObjectRef, RecoveryAction,
    RecoveryReport, RecoveryRequest, RecoverySnapshot, RecoveryStage, RecoveryStageKind,
    RecoveryStageState, RecoveryTarget, RecoveryVerdict,
};
use crate::runtime::State;
use chrono::{DateTime, FixedOffset, SecondsFormat, TimeDelta, Utc};
use kube::Client;
use kubecove_kube::commands::helpers::{validate_namespace, validate_path_segment};
use stages::{Basis, after, conclude, stage};
use workloads::{Observations, Query};

pub async fn get_recovery_snapshot(
    cluster_context: String,
    target: RecoveryTarget,
    workload: Option<DeliveryObjectRef>,
    kubeconfig_env_var: Option<String>,
    request_id: Option<String>,
    cancel_scope: Option<String>,
    cancellations: State<'_, BackendCancellationRegistry>,
) -> Result<RecoverySnapshot, AppError> {
    validate_target(&cluster_context, &target)?;
    validate_workload(&cluster_context, workload.as_ref())?;
    FiniteRead::new("get_recovery_snapshot")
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
                snapshot(&client, &cluster_context, &target, workload.as_ref()).await
            }),
            |snapshot| vec![diagnostic_field("workloads", snapshot.workloads.len())],
        )
        .await
}

pub async fn get_recovery_report(
    cluster_context: String,
    request: RecoveryRequest,
    kubeconfig_env_var: Option<String>,
    request_id: Option<String>,
    cancel_scope: Option<String>,
    cancellations: State<'_, BackendCancellationRegistry>,
) -> Result<RecoveryReport, AppError> {
    validate_request(&cluster_context, &request)?;
    FiniteRead::new("get_recovery_report")
        .label("context", &cluster_context)
        .label("kind", &request.target.kind)
        .label("namespace", &request.target.namespace)
        .label("name", &request.target.name)
        .cancellable(&cancellations, cancel_scope, request_id)
        .run(
            Box::pin(async move {
                let client = ClusterAccess::resolve(kubeconfig_env_var.as_deref())?
                    .read_client(&cluster_context)
                    .await?;
                report(&client, &cluster_context, &request).await
            }),
            |report| vec![diagnostic_field("workloads", report.workloads.len())],
        )
        .await
}

/// The kinds with a guarded operation. Image automation is not one: its reconcile can write to Git.
fn group_for(kind: &str) -> Option<&'static str> {
    match kind {
        "Application" => Some(ARGO_GROUP),
        "Kustomization" | "HelmRelease" | "GitRepository" | "OCIRepository" | "HelmRepository"
        | "HelmChart" | "Bucket" => group_of(kind),
        _ => None,
    }
}

fn validate_target(cluster: &str, target: &RecoveryTarget) -> Result<(), AppError> {
    if cluster.trim().is_empty() || target.uid.trim().is_empty() {
        return Err(AppError::new(
            "recovery evidence requires an exact context and object UID",
            AppErrorKind::Validation,
        ));
    }
    // The kind alone does not name an API: another group can have an Application too.
    let group = target.api_version.split_once('/').map(|(group, _)| group);
    if group.is_none() || group != group_for(&target.kind) {
        return Err(AppError::new(
            "unsupported kind or API version for recovery evidence",
            AppErrorKind::UnsupportedOperation,
        ));
    }
    validate_path_segment(&target.name, "resource name")?;
    validate_namespace(Some(&target.namespace))
}

fn validate_workload(cluster: &str, workload: Option<&DeliveryObjectRef>) -> Result<(), AppError> {
    if workload.is_some_and(|workload| workload.cluster != cluster) {
        return Err(AppError::new(
            "the workload to recover belongs to another context",
            AppErrorKind::Validation,
        ));
    }
    Ok(())
}

fn validate_request(cluster: &str, request: &RecoveryRequest) -> Result<(), AppError> {
    use RecoveryAction as Action;

    validate_target(cluster, &request.target)?;
    validate_workload(cluster, request.workload.as_ref())?;
    let invalid = |message: &str| Err(AppError::new(message, AppErrorKind::Validation));
    let controller = &request.snapshot.controller;
    if controller.uid.as_deref() != Some(request.target.uid.as_str())
        || controller.cluster != cluster
    {
        return invalid("the recovery snapshot is of another object");
    }
    let kind = request.target.kind.as_str();
    let supported = match request.action {
        Action::ArgoSync
        | Action::ArgoRetry
        | Action::ArgoRollback
        | Action::ArgoTerminate
        | Action::ArgoResourceAction => kind == "Application",
        Action::FluxReconcile | Action::FluxSuspend | Action::FluxResume => kind != "Application",
    };
    if !supported {
        return invalid("the recovery action does not apply to this kind");
    }
    if request
        .reviewed_sync
        .as_ref()
        .is_some_and(|sync| !sync.is_object())
    {
        return invalid("the reviewed sync is not an object");
    }
    if request.action == Action::FluxReconcile
        && request
            .request_token
            .as_deref()
            .is_none_or(|token| token.trim().is_empty())
    {
        return invalid("recovery evidence of a Flux request requires its token");
    }
    Ok(())
}

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// The earliest time that something from after `since` can carry, with room for two clocks.
fn earliest_after(since: &str) -> Option<DateTime<FixedOffset>> {
    DateTime::parse_from_rfc3339(since)
        .ok()?
        .checked_sub_signed(TimeDelta::minutes(2))
}

async fn snapshot(
    client: &Client,
    cluster: &str,
    target: &RecoveryTarget,
    workload: Option<&DeliveryObjectRef>,
) -> Result<RecoverySnapshot, AppError> {
    let read_at = now();
    let controller = match controller::read(client, cluster, target).await? {
        Ok(controller) => controller,
        // Without the controller there is no baseline, and a report would have nothing to compare.
        Err(gap) => return Err(unreadable(gap)),
    };
    let managed = controller.managed();
    let found = workloads::read(&Query {
        client,
        cluster,
        controller: target,
        managed: &managed,
        named: workload,
        before: None,
    })
    .await?;
    Ok(RecoverySnapshot {
        workloads: found.items.iter().map(workloads::Observed::mark).collect(),
        gaps: found.gaps,
        ..controller.snapshot(read_at)
    })
}

fn unreadable(gap: DeliveryGap) -> AppError {
    let kind = match gap.reason {
        DeliveryGapReason::Denied => AppErrorKind::Forbidden,
        DeliveryGapReason::Missing => AppErrorKind::NotFound,
        _ => AppErrorKind::Cluster,
    };
    AppError::new(gap.message, kind)
}

async fn report(
    client: &Client,
    cluster: &str,
    request: &RecoveryRequest,
) -> Result<RecoveryReport, AppError> {
    let read_at = now();
    let controller = match controller::read(client, cluster, &request.target).await? {
        Ok(controller) => controller,
        Err(gap) => return Ok(unread(read_at, cluster, request, gap)),
    };
    let operation = controller.operation(request);
    let named = request.workload.as_ref();
    let mut found = Observations::default();
    let workload = if matches!(operation.basis, Basis::Change { .. }) && named.is_none() {
        stage(
            RecoveryStageKind::Workload,
            RecoveryStageState::Unknown,
            "The request names no workload, so the effect of the action cannot be observed.",
            Vec::new(),
        )
    } else {
        // A workload that the operation does not aim at is not worth reading.
        if !matches!(operation.basis, Basis::NoWorkload(_)) {
            let mut managed = controller.managed();
            if named.is_none() {
                controller.keep_covered(&mut managed);
            }
            found = workloads::read(&Query {
                client,
                cluster,
                controller: &request.target,
                managed: &managed,
                named,
                before: Some(request),
            })
            .await?;
            controller.mark_untouched(request, &mut found.items);
        }
        let who = title(controller.object());
        judge::judge(&operation.basis, &who, named.is_none(), &found)
    };
    let stages = vec![
        operation.accepted,
        operation.acknowledged,
        operation.finished,
        operation.revision,
        workload,
    ];
    let (verdict, summary) = conclude(&stages);
    Ok(RecoveryReport {
        read_at,
        controller: controller.object().clone(),
        verdict,
        summary,
        stages,
        workloads: found.items.into_iter().map(|item| item.workload).collect(),
        gaps: found.gaps,
    })
}

/// A report about a controller object that is gone, replaced or unreadable.
fn unread(
    read_at: String,
    cluster: &str,
    request: &RecoveryRequest,
    gap: DeliveryGap,
) -> RecoveryReport {
    let accepted = stage(
        RecoveryStageKind::Accepted,
        RecoveryStageState::Unknown,
        gap.message.clone(),
        Vec::new(),
    );
    let rest: Vec<RecoveryStage> = [
        RecoveryStageKind::Acknowledged,
        RecoveryStageKind::Finished,
        RecoveryStageKind::Revision,
        RecoveryStageKind::Workload,
    ]
    .into_iter()
    .map(|kind| after(&accepted, kind))
    .collect();
    RecoveryReport {
        read_at,
        controller: controller::reference(cluster, &request.target),
        verdict: RecoveryVerdict::Unknown,
        summary: gap.message.clone(),
        stages: std::iter::once(accepted).chain(rest).collect(),
        workloads: Vec::new(),
        gaps: vec![gap],
    }
}
