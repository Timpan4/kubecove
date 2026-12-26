//! Read-only Flux administration: controllers, tenant boundaries and Flux Operator objects, and
//! files for the repository that owns the installation.
mod controllers;
mod export;
mod gate;
mod identity;
mod objects;
mod operator;
mod reconciliation;
mod references;
mod version;

#[cfg(test)]
mod tests;

use super::read_at;
use crate::models::{
    AppError, AppErrorKind, FluxAdminExport, FluxAdminExportRequest, FluxAdminInventory,
    GitOpsProvider, GitOpsProviderHealth, GitOpsReadGap,
};
use chrono::Utc;
use controllers::Controllers;
use kube::Client;
use objects::{Objects, READ_KINDS};

/// The gate runs before any administrative read. Without access every list stays empty.
pub(super) async fn inventory(
    client: &Client,
    cluster: &str,
    namespaces: &[String],
    health: GitOpsProviderHealth,
) -> Result<FluxAdminInventory, AppError> {
    let installed_in = gate::controller_namespaces(&health);
    let mut inventory = FluxAdminInventory {
        cluster: cluster.to_owned(),
        read_at: read_at(),
        state: health.state,
        access: gate::check(client, &installed_in).await,
        controllers: Vec::new(),
        missing_kinds: Vec::new(),
        unknown_kinds: Vec::new(),
        latency: Vec::new(),
        source_failures: Vec::new(),
        tenants: Vec::new(),
        cross_namespace: Vec::new(),
        impersonation: Vec::new(),
        operator: None,
        read_gaps: Vec::new(),
    };
    if !inventory.access.allowed {
        return Ok(inventory);
    }
    let controllers = Controllers::read(client, &installed_in).await?;
    let objects = Objects::read(client, cluster, READ_KINDS, namespaces).await?;
    let accounts = identity::impersonation(client, &objects, &controllers).await?;
    let (latency, unreported) = reconciliation::latency(&objects, Utc::now());

    inventory.controllers = controllers.describe(&health);
    inventory.latency = latency;
    inventory.source_failures = reconciliation::source_failures(&objects);
    inventory.tenants = identity::tenants(&objects, &controllers);
    inventory.cross_namespace = references::cross_namespace(&objects, &controllers);
    inventory.impersonation = accounts.rows;
    inventory.operator = operator::inventory(&objects);
    inventory.missing_kinds = health.missing_kinds;
    inventory.unknown_kinds = health.unknown_kinds;
    inventory.read_gaps = distinct(
        health
            .read_gaps
            .into_iter()
            .chain(controllers.gaps)
            .chain(objects.gaps())
            .chain(accounts.gaps)
            .chain(unreported),
    );
    Ok(inventory)
}

/// Reads what is installed and writes files for its repository. Nothing in the cluster changes and
/// nothing is downloaded.
pub(super) async fn export(
    client: &Client,
    request: &FluxAdminExportRequest,
) -> Result<FluxAdminExport, AppError> {
    let cluster = request.cluster_context.as_str();
    let health = super::health(client, cluster, &[], GitOpsProvider::Flux).await?;
    let installed_in = gate::controller_namespaces(&health);
    let access = gate::check(client, &installed_in).await;
    if !access.allowed {
        let reason = access
            .reason
            .unwrap_or_else(|| format!("Administration needs {}.", access.required_permission));
        return Err(AppError::new(reason, AppErrorKind::Forbidden));
    }
    export::prepare(client, request, &installed_in).await
}

/// The controller panel and the lists can report the same gap.
fn distinct(gaps: impl Iterator<Item = GitOpsReadGap>) -> Vec<GitOpsReadGap> {
    let mut all: Vec<GitOpsReadGap> = Vec::new();
    for gap in gaps {
        if !all.contains(&gap) {
            all.push(gap);
        }
    }
    all
}
