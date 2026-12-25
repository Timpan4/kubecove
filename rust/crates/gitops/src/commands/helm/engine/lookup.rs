//! Reads what a template asks for with `lookup`, with the user's own permissions.
use super::protocol::{LookupAnswer, LookupKey};
use crate::models::{AppError, AppErrorKind};
use futures_util::{StreamExt as _, io::AsyncReadExt as _, stream};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::APIResourceList;
use kube::{
    Client,
    api::{GetParams, ListParams},
    core::{DynamicObject, GroupVersionKind, Request, Resource as _},
    discovery::{self, Scope},
};
use serde_json::Value;
use std::sync::atomic::{AtomicUsize, Ordering};

/// What the lookups of one render may still read. Each answer stays in memory until the end.
pub(super) struct Budget {
    limit: usize,
    used: AtomicUsize,
}

impl Default for Budget {
    fn default() -> Self {
        Self::of(16 * 1024 * 1024)
    }
}

impl Budget {
    pub(super) fn of(bytes: usize) -> Self {
        Self {
            limit: bytes,
            used: AtomicUsize::new(0),
        }
    }

    fn take(&self, bytes: usize) -> Result<(), AppError> {
        if self.used.fetch_add(bytes, Ordering::Relaxed) + bytes <= self.limit {
            return Ok(());
        }
        Err(AppError::new(
            "Together the templates read more than 16 MiB from the cluster.",
            AppErrorKind::Validation,
        ))
    }
}

pub(super) async fn answer(
    client: &Client,
    budget: &Budget,
    key: LookupKey,
) -> Result<LookupAnswer, AppError> {
    let what = if key.name.is_empty() {
        format!("{} list", key.kind)
    } else if key.namespace.is_empty() {
        format!("{} {}", key.kind, key.name)
    } else {
        format!("{} {}/{}", key.kind, key.namespace, key.name)
    };
    // An empty answer instead of an error would render something else than Helm does.
    let object = read(client, budget, &key).await.map_err(|error| {
        AppError::new(
            format!(
                "A template reads {what}, and that read failed: {}",
                error.message
            ),
            error.kind,
        )
    })?;
    Ok(LookupAnswer { key, object })
}

/// `None` when the object does not exist. A kind that is not served is an error, as in Helm.
async fn read(
    client: &Client,
    budget: &Budget,
    key: &LookupKey,
) -> Result<Option<Value>, AppError> {
    let (group, version) = key
        .api_version
        .split_once('/')
        .unwrap_or(("", &key.api_version));
    let kind = GroupVersionKind::gvk(group, version, &key.kind);
    let (resource, capabilities) = discovery::pinned_kind(client, &kind).await?;
    let namespace = Some(key.namespace.as_str())
        .filter(|name| !name.is_empty() && capabilities.scope == Scope::Namespaced);
    let request = Request::new(DynamicObject::url_path(&resource, namespace));
    let request = if key.name.is_empty() {
        request.list(&ListParams::default())
    } else {
        request.get(&key.name, &GetParams::default())
    }
    .map_err(kube::Error::BuildRequest)?;
    let body = match client.request_stream(request).await {
        Ok(body) => body,
        Err(kube::Error::Api(status)) if status.code == 404 && !key.name.is_empty() => {
            return Ok(None);
        }
        Err(error) => return Err(error.into()),
    };
    futures_util::pin_mut!(body);
    let mut bytes = Vec::new();
    let mut part = vec![0; 64 * 1024];
    loop {
        let count = body
            .read(&mut part)
            .await
            .map_err(|error| kube::Error::Service(Box::new(error)))?;
        if count == 0 {
            break;
        }
        budget.take(count)?;
        bytes.extend_from_slice(&part[..count]);
    }
    let mut object: Value = serde_json::from_slice(&bytes).map_err(kube::Error::SerdeError)?;
    if key.name.is_empty() {
        name_items(&mut object, &key.api_version, &key.kind);
    }
    Ok(Some(object))
}

/// The API server leaves the types out of list items. Helm fills them in.
fn name_items(list: &mut Value, api_version: &str, kind: &str) {
    let Some(items) = list.get_mut("items").and_then(Value::as_array_mut) else {
        return;
    };
    for item in items.iter_mut().filter_map(Value::as_object_mut) {
        for (field, value) in [("apiVersion", api_version), ("kind", kind)] {
            item.entry(field)
                .or_insert_with(|| Value::String(value.to_owned()));
        }
    }
}

/// What `.Capabilities` shows to the templates.
pub(super) struct Capabilities {
    pub(super) kube_version: String,
    pub(super) api_versions: Vec<String>,
    /// API versions whose server did not answer. A template can then choose another one.
    pub(super) unavailable: Vec<String>,
}

pub(super) async fn capabilities(client: &Client) -> Result<Capabilities, AppError> {
    let version = client.apiserver_version().await?;
    let core = client.list_core_api_versions().await?;
    let groups = client.list_api_groups().await?;
    let versions: Vec<(String, bool)> = core
        .versions
        .into_iter()
        .map(|version| (version, true))
        .chain(
            groups
                .groups
                .into_iter()
                .flat_map(|group| group.versions)
                .map(|version| (version.group_version, false)),
        )
        .collect();
    let mut answers: Vec<(String, Result<APIResourceList, kube::Error>)> = stream::iter(versions)
        .map(|(version, core)| async move {
            let resources = if core {
                client.list_core_api_resources(&version).await
            } else {
                client.list_api_group_resources(&version).await
            };
            (version, resources)
        })
        .buffer_unordered(8)
        .collect()
        .await;
    answers.sort_by(|(a, _), (b, _)| a.cmp(b));
    let mut capabilities = Capabilities {
        kube_version: version.git_version,
        api_versions: Vec::new(),
        unavailable: Vec::new(),
    };
    for (version, resources) in answers {
        match resources {
            Ok(resources) => {
                let mut kinds: Vec<String> = resources
                    .resources
                    .into_iter()
                    .map(|resource| format!("{version}/{}", resource.kind))
                    .collect();
                kinds.sort_unstable();
                kinds.dedup();
                capabilities.api_versions.push(version);
                capabilities.api_versions.append(&mut kinds);
            }
            Err(_) => capabilities.unavailable.push(version),
        }
    }
    Ok(capabilities)
}
