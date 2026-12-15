use crate::models::{AppError, AppErrorKind};
use kube::api::{DynamicObject, PatchParams};

/// Previews must never persist: every preview request goes to the API server
/// with `dryRun=All`. Centralized here so tests can pin the behavior.
pub(super) fn preview_patch_params() -> PatchParams {
    PatchParams::default().dry_run()
}

pub(super) fn resource_identity(object: &DynamicObject) -> Result<(String, String), AppError> {
    let uid = object
        .metadata
        .uid
        .clone()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| AppError::new("resource UID is missing", AppErrorKind::InvalidResource))?;
    let resource_version = object
        .metadata
        .resource_version
        .clone()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            AppError::new("resourceVersion is missing", AppErrorKind::InvalidResource)
        })?;
    Ok((uid, resource_version))
}

#[cfg(test)]
pub(super) mod tests {
    use crate::commands::FixedClusterAccess;
    use http::{Request, Response, header::CONTENT_TYPE};
    use kube::{Client, client::Body};
    use serde_json::Value;
    use std::sync::Arc;
    pub(crate) type MockHandle = tower_test::mock::Handle<Request<Body>, Response<Body>>;

    /// A session whose requests resolve to a mock cluster, and that cluster's handle.
    pub(crate) fn mock_cluster() -> (Arc<FixedClusterAccess>, MockHandle) {
        let (service, handle) = tower_test::mock::pair::<Request<Body>, Response<Body>>();
        (
            FixedClusterAccess::new(Client::new(service, "default")),
            handle,
        )
    }

    pub(crate) fn json_response(status: u16, value: Value) -> Response<Body> {
        Response::builder()
            .status(status)
            .header(CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::to_vec(&value).unwrap()))
            .unwrap()
    }
}
