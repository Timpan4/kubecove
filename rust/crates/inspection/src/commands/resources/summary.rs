use super::{
    summary_cluster::cluster_resource_summaries, summary_core::core_resource_summaries,
    summary_workloads::workload_resource_summaries,
};
use crate::commands::{ClusterAccess, ClusterLiveStore, FiniteRead, diagnostic_field};
use crate::models::AppErrorKind;
use crate::models::{AppError, ResourceSummary};
use crate::runtime::State;
use kubecove_kube::commands::live_store::{ListSnapshot, ListedResources};
use std::sync::Arc;

pub async fn resources_summary_from(
    access: &ClusterAccess,
    cluster_context: String,
    kind: String,
    namespace: Option<String>,
) -> Result<ListedResources, AppError> {
    resources_summary_with_labels_from(access, cluster_context, kind, namespace, None).await
}

pub async fn resources_summary_with_labels_from(
    access: &ClusterAccess,
    cluster_context: String,
    kind: String,
    namespace: Option<String>,
    label_selector: Option<&str>,
) -> Result<ListedResources, AppError> {
    crate::commands::helpers::validate_namespace(namespace.as_deref())?;
    let mut params = crate::commands::helpers::list_params();
    if let Some(selector) = label_selector.map(str::trim).filter(|s| !s.is_empty()) {
        params = params.labels(selector);
    }
    let client = access.list_client(&cluster_context).await?;
    if let Some(rows) = core_resource_summaries(
        client.clone(),
        &cluster_context,
        &kind,
        namespace.as_deref(),
        &params,
    )
    .await?
    {
        return Ok(rows);
    }
    if let Some(rows) = workload_resource_summaries(
        client.clone(),
        &cluster_context,
        &kind,
        namespace.as_deref(),
        &params,
    )
    .await?
    {
        return Ok(rows);
    }
    if let Some(rows) = cluster_resource_summaries(client, &cluster_context, &kind, &params).await?
    {
        return Ok(rows);
    }

    Err(AppError::new(
        format!("unsupported resource kind: {kind}"),
        AppErrorKind::Cluster,
    ))
}

pub async fn list_resources(
    cluster_context: String,
    kind: String,
    namespace: Option<String>,
    kubeconfig_env_var: Option<String>,
    live_store: State<'_, ClusterLiveStore>,
) -> Result<Arc<Vec<ResourceSummary>>, AppError> {
    Ok(list_resource_snapshot(
        cluster_context,
        kind,
        namespace,
        kubeconfig_env_var,
        live_store,
    )
    .await?
    .rows)
}

/// `list_resources` with the version of the list its rows came from, for a
/// native view that starts its watch at that version.
pub async fn list_resource_snapshot(
    cluster_context: String,
    kind: String,
    namespace: Option<String>,
    kubeconfig_env_var: Option<String>,
    live_store: State<'_, ClusterLiveStore>,
) -> Result<ListSnapshot, AppError> {
    FiniteRead::new("list_resources")
        .label("context", &cluster_context)
        .label("kind", &kind)
        .label("namespace", namespace.as_deref().unwrap_or("<all>"))
        .run(
            async {
                let access = ClusterAccess::resolve(kubeconfig_env_var.as_deref())?
                    .sharing_lists(&live_store);
                live_store
                    .typed_resources(
                        access.source_key().to_string(),
                        cluster_context.clone(),
                        kind.clone(),
                        namespace.clone(),
                        {
                            let kind = kind.clone();
                            move || async move {
                                resources_summary_from(&access, cluster_context, kind, namespace)
                                    .await
                            }
                        },
                    )
                    .await
            },
            |rows| {
                vec![
                    diagnostic_field("kind", &kind),
                    diagnostic_field("rows", rows.rows.len()),
                ]
            },
        )
        .await
}
