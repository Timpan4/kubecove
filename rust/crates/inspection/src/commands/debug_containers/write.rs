//! The one write of a confirmed review. An answer that got lost is reported, never retried.
use super::target;
use crate::models::{AppError, AppErrorKind, DebugPodTarget, DebugSubmission};
use k8s_openapi::api::core::v1::Pod;
use kube::api::{Api, Patch, PatchParams};
use kubecove_kube::commands::helpers::write_outcome::not_stored;
use serde_json::Value;

pub(super) async fn dry_run(
    pods: &Api<Pod>,
    target: &DebugPodTarget,
    patch: &Value,
) -> Result<Pod, AppError> {
    pods.patch_ephemeral_containers(
        &target.pod_name,
        &PatchParams::default().dry_run(),
        &Patch::Strategic(patch),
    )
    .await
    .map_err(|error| rejected(error, target))
}

pub(super) async fn submit(
    pods: &Api<Pod>,
    target: &DebugPodTarget,
    patch: &Value,
) -> Result<DebugSubmission, AppError> {
    match pods
        .patch_ephemeral_containers(
            &target.pod_name,
            &PatchParams::default(),
            &Patch::Strategic(patch),
        )
        .await
    {
        Ok(_) => Ok(DebugSubmission::Accepted),
        Err(error) if not_stored(&error) => Err(rejected(error, target)),
        Err(_) => Ok(DebugSubmission::Unconfirmed),
    }
}

pub(super) fn changed(target: &DebugPodTarget) -> AppError {
    AppError::new(
        format!(
            "{} changed since the review. Review the debug container again.",
            target::title(target)
        ),
        AppErrorKind::Validation,
    )
}

/// Permission was just confirmed, so a 403 comes from admission, as Pod Security answers it.
fn rejected(error: kube::Error, target: &DebugPodTarget) -> AppError {
    let refusal = match &error {
        kube::Error::Api(status) if status.code == 409 => changed(target),
        kube::Error::Api(status) if matches!(status.code, 400 | 403 | 422) => AppError::new(
            format!("Admission refused the debug container: {}", status.message),
            AppErrorKind::AdmissionDenied,
        ),
        _ => return error.into(),
    };
    refusal.with_source(error)
}
