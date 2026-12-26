//! How the cluster serves an object.
use super::objects::group_of;
use crate::commands::builtin_kinds::builtin_kind;
use crate::commands::helpers::validate_path_segment;
use crate::models::PlanObjectRef;
use kube::api::{Api, ApiResource, DynamicObject};
use kube::core::GroupVersionKind;
use kube::discovery::{Scope, pinned_kind};
use kube::{Client, Error};

pub(in crate::commands) struct ServedKind {
    pub resource: ApiResource,
    pub namespaced: bool,
}

/// `Ok(None)` when the cluster does not serve this exact version and kind.
pub(in crate::commands) async fn served_kind(
    client: &Client,
    object: &PlanObjectRef,
) -> Result<Option<ServedKind>, Error> {
    if let Some(known) =
        builtin_kind(&object.kind).filter(|known| known.api_version() == object.api_version)
    {
        return Ok(Some(ServedKind {
            resource: known.api_resource(),
            namespaced: known.namespaced,
        }));
    }
    let group = group_of(&object.api_version);
    let version = object
        .api_version
        .split_once('/')
        .map_or(object.api_version.as_str(), |(_, version)| version);
    // Both end up in a request path, and they come from a file.
    if !group.is_empty() && validate_path_segment(group, "group").is_err()
        || validate_path_segment(version, "version").is_err()
    {
        return Ok(None);
    }
    let gvk = GroupVersionKind::gvk(group, version, &object.kind);
    match pinned_kind(client, &gvk).await {
        Ok((resource, capabilities)) => Ok(Some(ServedKind {
            resource,
            namespaced: capabilities.scope == Scope::Namespaced,
        })),
        Err(Error::Discovery(_)) => Ok(None),
        Err(Error::Api(status)) if status.code == 404 => Ok(None),
        Err(error) => Err(error),
    }
}

impl ServedKind {
    /// `None` when the kind needs a namespace and none is known.
    pub(in crate::commands) fn api(
        &self,
        client: Client,
        namespace: Option<&str>,
    ) -> Option<Api<DynamicObject>> {
        if self.namespaced {
            Some(Api::namespaced_with(client, namespace?, &self.resource))
        } else {
            Some(Api::all_with(client, &self.resource))
        }
    }
}
