//! The one write of a confirmed operation. An answer that got lost is reported, never retried.
use crate::models::{AppError, AppErrorKind, FluxSubmission, is_auth_error, never_sent};
use kube::api::{Api, DynamicObject, Patch, PatchParams};
use serde_json::Value;

pub(super) async fn dry_run(
    api: &Api<DynamicObject>,
    name: &str,
    title: &str,
    patch: &Value,
) -> Result<DynamicObject, AppError> {
    api.patch(
        name,
        &PatchParams::default().dry_run(),
        &Patch::Merge(patch),
    )
    .await
    .map_err(|error| rejected(error, title))
}

pub(super) async fn submit(
    api: &Api<DynamicObject>,
    name: &str,
    title: &str,
    patch: &Value,
) -> Result<FluxSubmission, AppError> {
    match api
        .patch(name, &PatchParams::default(), &Patch::Merge(patch))
        .await
    {
        Ok(_) => Ok(FluxSubmission::Accepted),
        Err(error) if not_stored(&error) => Err(rejected(error, title)),
        Err(_) => Ok(FluxSubmission::Unconfirmed),
    }
}

pub(super) fn changed(title: &str) -> AppError {
    AppError::new(
        format!("{title} changed since the review. Review the operation again."),
        AppErrorKind::Validation,
    )
}

fn rejected(error: kube::Error, title: &str) -> AppError {
    match &error {
        kube::Error::Api(status) if status.code == 409 => changed(title).with_source(error),
        _ => error.into(),
    }
}

/// Whether the error proves that nothing was stored: the API server refused the request, or it
/// was never sent. A 5xx can follow a stored write, and a gateway's JSON can come without a code.
fn not_stored(error: &kube::Error) -> bool {
    match error {
        kube::Error::Api(status) => (400..500).contains(&status.code) && status.code != 408,
        kube::Error::BuildRequest(_) | kube::Error::HttpError(_) => true,
        _ => is_auth_error(error) || never_sent(error),
    }
}
