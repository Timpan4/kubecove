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
        Ok(mut page) => {
            result.truncated = page.metadata.continue_.is_some_and(|s| !s.is_empty())
                || page.items.len() > MAX_REVISIONS as usize;
            let current = result.current_revision.as_deref();
            let update = result.update_revision.as_deref();
            let rollout = [current, update.filter(|_| update != current)];
            if result.truncated {
                page.items.truncate(MAX_REVISIONS as usize);
                for name in rollout.into_iter().flatten() {
                    if page.items.iter().any(|item| {
                        item.metadata.name.as_deref() == Some(name) && owner.owns(&item.metadata)
                    }) {
                        continue;
                    }
                    // A list grant does not imply get. Keep the partial page when
                    // the named revision is inaccessible or has already gone.
                    let started = std::time::Instant::now();
                    match api.get_opt(name).await {
                        Ok(Some(item)) if item.metadata.name.as_deref() == Some(name) => {
                            page.items.push(item);
                        }
                        Ok(_) => {}
                        Err(error) => {
                            let operation = if Some(name) == current {
                                "get_stateful_set_current_revision"
                            } else {
                                "get_stateful_set_update_revision"
                            };
                            let kind = match error {
                                kube::Error::Api(status) => format!("HTTP {}", status.code),
                                _ => "ReadFailed".to_owned(),
                            };
                            kubecove_kube::commands::diagnostics::record_backend_error(
                                operation, started, &kind,
                            );
                        }
                    }
                }
            }
            result.revisions = summarize(&owner, page.items, rollout);
        }
        Err(kube::Error::Api(status)) if status.code == 403 => result.forbidden = true,
        Err(error) => return Err(AppError::from(error)),
    }
    Ok(result)
}

fn valid_name(name: &str) -> bool {
    !matches!(name, "" | "." | "..")
        && name.len() <= 253
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
}

fn summarize(
    owner: &StatefulSetTarget,
    mut items: Vec<ControllerRevision>,
    rollout: [Option<&str>; 2],
) -> Vec<StatefulSetRevision> {
    items.retain(|item| {
        owner.owns(&item.metadata) && item.metadata.name.as_deref().is_some_and(valid_name)
    });
    items.sort_unstable_by(|a, b| {
        b.revision
            .cmp(&a.revision)
            .then_with(|| a.metadata.name.cmp(&b.metadata.name))
    });
    // Drop the oldest non-rollout rows first, preserving numeric sort order.
    while items.len() > MAX_REVISIONS as usize {
        let index = items
            .iter()
            .rposition(|item| !rollout.contains(&item.metadata.name.as_deref()))
            .unwrap_or(items.len() - 1);
        items.remove(index);
    }
    items
        .into_iter()
        .filter_map(|item| {
            Some(StatefulSetRevision {
                name: item.metadata.name?,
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
