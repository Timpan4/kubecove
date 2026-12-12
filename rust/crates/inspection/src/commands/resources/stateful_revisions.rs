use crate::commands::ClusterAccess;
use crate::commands::helpers::{
    StatefulSetTarget, k8s_creation_timestamp_to_rfc3339, validate_namespace, validate_path_segment,
};
use crate::models::{AppError, AppErrorKind, StatefulSetRevision, StatefulSetRevisions};
use k8s_openapi::api::apps::v1::{ControllerRevision, StatefulSet};
use kube::{Api, api::ListParams};
use serde_json::Value;

// A revision can contain a full Pod template. Limit the list before decoding,
// and mark a partial page explicitly instead of assuming it contains the latest.
const MAX_REVISIONS: u32 = 50;
const MAX_CONTAINERS: usize = 16;

pub async fn list_stateful_set_revisions(
    cluster_context: String,
    name: String,
    namespace: String,
    kubeconfig_env_var: Option<String>,
) -> Result<StatefulSetRevisions, AppError> {
    if cluster_context.trim().is_empty() {
        return Err(AppError::new(
            "StatefulSet context is required",
            AppErrorKind::Validation,
        ));
    }
    validate_namespace(Some(&namespace))?;
    validate_path_segment(&name, "StatefulSet name")?;
    let client = ClusterAccess::resolve(kubeconfig_env_var.as_deref())?
        .read_client(&cluster_context)
        .await?;
    let sets: Api<StatefulSet> = Api::namespaced(client.clone(), &namespace);
    let set = sets.get(&name).await.map_err(AppError::from)?;
    let owner = StatefulSetTarget::from_set(&set)?;
    let status = set.status.unwrap_or_default();
    let mut result = StatefulSetRevisions {
        current_revision: status.current_revision.filter(|name| valid_name(name)),
        update_revision: status.update_revision.filter(|name| valid_name(name)),
        revisions: Vec::new(),
        truncated: false,
        forbidden: false,
    };
    let api: Api<ControllerRevision> = Api::namespaced(client, &namespace);
    let params = ListParams::default()
        .labels(&owner.selector)
        .limit(MAX_REVISIONS);
    match api.list(&params).await {
        Ok(page) => {
            result.truncated = page.metadata.continue_.is_some_and(|s| !s.is_empty())
                || page.items.len() > MAX_REVISIONS as usize;
            result.revisions = summarize(&owner, page.items);
        }
        Err(kube::Error::Api(status)) if status.code == 403 => result.forbidden = true,
        Err(error) => return Err(AppError::from(error)),
    }
    Ok(result)
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 253
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
}

fn summarize(
    owner: &StatefulSetTarget,
    mut items: Vec<ControllerRevision>,
) -> Vec<StatefulSetRevision> {
    items.truncate(MAX_REVISIONS as usize);
    items.retain(|item| owner.owns(&item.metadata));
    items.sort_unstable_by(|a, b| {
        b.revision
            .cmp(&a.revision)
            .then_with(|| a.metadata.name.cmp(&b.metadata.name))
    });
    items
        .into_iter()
        .filter_map(|item| {
            Some(StatefulSetRevision {
                name: item.metadata.name.filter(|name| valid_name(name))?,
                revision: item.revision.map(|n| n.to_string()),
                created_at: k8s_creation_timestamp_to_rfc3339(&item.metadata.creation_timestamp),
                images: image_summary(&item.data.0),
            })
        })
        .collect()
}

/// Only compare regular container names and images. Never forward the patch,
/// arbitrary annotations, command arguments, or literal environment values.
fn image_summary(data: &Value) -> Option<String> {
    let containers = data.pointer("/spec/template/spec/containers")?.as_array()?;
    if containers.is_empty() || containers.len() > MAX_CONTAINERS {
        return None;
    }
    let mut lines = Vec::with_capacity(containers.len());
    for container in containers {
        let name = container.get("name")?.as_str()?;
        let image = container.get("image")?.as_str()?;
        if !valid_name(name)
            || image.is_empty()
            || image.len() > 512
            || !image
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"./_:@-[]".contains(&c))
        {
            return None;
        }
        lines.push(format!("{name}: {image}"));
    }
    Some(lines.join("\n"))
}

#[cfg(test)]
#[path = "stateful_revisions_tests.rs"]
mod tests;
