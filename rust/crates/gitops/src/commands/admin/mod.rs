//! Argo CD and Flux administration (ADR 0054).
//!
//! `failures` groups what breaks several objects at once and is open to every user. `argo` and
//! `flux` hold the administrative inventories, which need the permission `access` checks. `writes`
//! prepares reviewed Argo CD changes and can be removed without touching the reads.
mod access;
mod argo;
mod failures;
#[cfg(test)]
mod fixture;
mod flux;
mod lists;
mod writes;

use crate::commands::controllers::controller_health;
use crate::commands::helpers::{validate_namespace, validate_path_segment};
use crate::commands::{BackendCancellationRegistry, ClusterAccess, FiniteRead, diagnostic_field};
use crate::models::{
    AppError, AppErrorKind, ArgoAdminInventory, FluxAdminExport, FluxAdminExportRequest,
    FluxAdminInventory, GitOpsAdminRequest, GitOpsProvider, GitOpsProviderHealth,
    GitOpsSharedFailures, PlanPreview,
};
use crate::runtime::State;
use chrono::{SecondsFormat, Utc};
use kube::Client;
use kubecove_kube::commands::plan::PlanReviewStore;

/// Failures that several objects share, and those that belong to one object.
pub async fn get_gitops_shared_failures(
    cluster_context: String,
    namespaces: Vec<String>,
    kubeconfig_env_var: Option<String>,
    request_id: Option<String>,
    cancel_scope: Option<String>,
    cancellations: State<'_, BackendCancellationRegistry>,
) -> Result<GitOpsSharedFailures, AppError> {
    validate_scope(&namespaces)?;
    FiniteRead::new("get_gitops_shared_failures")
        .label("context", &cluster_context)
        .cancellable(&cancellations, cancel_scope, request_id)
        .run(
            Box::pin(async move {
                let client = ClusterAccess::resolve(kubeconfig_env_var.as_deref())?
                    .read_client(&cluster_context)
                    .await?;
                failures::read(&client, cluster_context, namespaces).await
            }),
            |found| {
                vec![
                    diagnostic_field("groups", found.groups.len()),
                    diagnostic_field("independent", found.independent.len()),
                ]
            },
        )
        .await
}

/// The administration of every Argo CD instance the user may administer.
pub async fn get_argo_admin_inventory(
    cluster_context: String,
    namespaces: Vec<String>,
    kubeconfig_env_var: Option<String>,
    request_id: Option<String>,
    cancel_scope: Option<String>,
    cancellations: State<'_, BackendCancellationRegistry>,
) -> Result<ArgoAdminInventory, AppError> {
    validate_scope(&namespaces)?;
    FiniteRead::new("get_argo_admin_inventory")
        .label("context", &cluster_context)
        .cancellable(&cancellations, cancel_scope, request_id)
        .run(
            Box::pin(async move {
                let client = ClusterAccess::resolve(kubeconfig_env_var.as_deref())?
                    .read_client(&cluster_context)
                    .await?;
                let health =
                    health(&client, &cluster_context, &namespaces, GitOpsProvider::Argo).await?;
                argo::inventory(&client, &cluster_context, &namespaces, health).await
            }),
            |found| vec![diagnostic_field("instances", found.instances.len())],
        )
        .await
}

/// Flux controllers, tenant boundaries and, where it is installed, Flux Operator.
pub async fn get_flux_admin_inventory(
    cluster_context: String,
    namespaces: Vec<String>,
    kubeconfig_env_var: Option<String>,
    request_id: Option<String>,
    cancel_scope: Option<String>,
    cancellations: State<'_, BackendCancellationRegistry>,
) -> Result<FluxAdminInventory, AppError> {
    validate_scope(&namespaces)?;
    FiniteRead::new("get_flux_admin_inventory")
        .label("context", &cluster_context)
        .cancellable(&cancellations, cancel_scope, request_id)
        .run(
            Box::pin(async move {
                let client = ClusterAccess::resolve(kubeconfig_env_var.as_deref())?
                    .read_client(&cluster_context)
                    .await?;
                let health =
                    health(&client, &cluster_context, &namespaces, GitOpsProvider::Flux).await?;
                flux::inventory(&client, &cluster_context, &namespaces, health).await
            }),
            |found| vec![diagnostic_field("controllers", found.controllers.len())],
        )
        .await
}

/// Reviews one Argo CD administration change as a Plan. Nothing is written.
pub async fn preview_gitops_administration(
    request: GitOpsAdminRequest,
    reviews: State<'_, PlanReviewStore>,
    cancellations: State<'_, BackendCancellationRegistry>,
) -> Result<PlanPreview, AppError> {
    validate_path_segment(&request.namespace, "namespace")?;
    let reviews = reviews.inner();
    FiniteRead::new("preview_gitops_administration")
        .label("context", &request.cluster_context)
        .label("namespace", &request.namespace)
        .cancellable(&cancellations, None, None)
        .run(Box::pin(writes::preview(request, reviews)), |preview| {
            vec![diagnostic_field("items", preview.items.len())]
        })
        .await
}

/// Writes files for the repository that owns the Flux installation. Nothing is applied.
pub async fn export_flux_administration(
    request: FluxAdminExportRequest,
    cancellations: State<'_, BackendCancellationRegistry>,
) -> Result<FluxAdminExport, AppError> {
    FiniteRead::new("export_flux_administration")
        .label("context", &request.cluster_context)
        .cancellable(&cancellations, None, None)
        .run(
            Box::pin(async move {
                let client = ClusterAccess::resolve(request.kubeconfig_env_var.as_deref())?
                    .read_client(&request.cluster_context)
                    .await?;
                flux::export(&client, &request).await
            }),
            |export| vec![diagnostic_field("files", export.files.len())],
        )
        .await
}

fn validate_scope(namespaces: &[String]) -> Result<(), AppError> {
    namespaces
        .iter()
        .try_for_each(|namespace| validate_namespace(Some(namespace)))
}

/// The controller panel's own read, for one provider.
async fn health(
    client: &Client,
    cluster: &str,
    namespaces: &[String],
    provider: GitOpsProvider,
) -> Result<GitOpsProviderHealth, AppError> {
    controller_health(client, cluster.to_owned(), namespaces.to_vec())
        .await?
        .providers
        .into_iter()
        .find(|health| health.provider == provider)
        .ok_or_else(|| AppError::new("GitOps provider is unknown", AppErrorKind::Internal))
}

fn read_at() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}
