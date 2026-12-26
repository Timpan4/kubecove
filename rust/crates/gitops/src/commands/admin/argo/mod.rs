//! Read-only Argo CD administration, per instance.
pub(super) mod application;
mod config;
mod instance;
mod secrets;

#[cfg(test)]
mod tests;

use super::lists::{Listed, list};
use super::{access, read_at};
use crate::models::{
    AppError, ArgoAdminInstance, ArgoAdminInventory, GitOpsProviderHealth, GitOpsReadGap,
};
use application::Application;
use instance::Users;
use kube::Client;
use kubecove_kube::commands::list_projection::bounded_join_all;

const GROUP: &str = "argoproj.io";
const CONCURRENT_INSTANCES: usize = 2;

pub(super) async fn inventory(
    client: &Client,
    cluster: &str,
    namespaces: &[String],
    health: GitOpsProviderHealth,
) -> Result<ArgoAdminInventory, AppError> {
    let homes: Vec<String> = health
        .instances
        .iter()
        .map(|instance| instance.namespace.clone())
        .collect();
    let reads: Vec<_> = homes
        .iter()
        .map(|home| read_instance(client, cluster, home, &homes, namespaces))
        .collect();
    let mut inventory = ArgoAdminInventory {
        cluster: cluster.to_owned(),
        read_at: read_at(),
        state: health.state,
        instances: Vec::new(),
        read_gaps: health.read_gaps,
    };
    for (known, read) in health
        .instances
        .into_iter()
        .zip(bounded_join_all(reads, CONCURRENT_INSTANCES).await)
    {
        let (mut found, gaps) = read?;
        found.instance = known.instance;
        found.version = known
            .controllers
            .iter()
            .find(|controller| controller.component == "application-controller")
            .and_then(|controller| controller.version.clone());
        for gap in gaps {
            if !inventory.read_gaps.contains(&gap) {
                inventory.read_gaps.push(gap);
            }
        }
        inventory.instances.push(found);
    }
    Ok(inventory)
}

/// One instance, empty when the user may not administer it. `homes` are the namespaces of all known
/// instances. An Application outside of them that names no instance counts for each one.
async fn read_instance(
    client: &Client,
    cluster: &str,
    namespace: &str,
    homes: &[String],
    namespaces: &[String],
) -> Result<(ArgoAdminInstance, Vec<GitOpsReadGap>), AppError> {
    let mut found = ArgoAdminInstance {
        namespace: namespace.to_owned(),
        instance: None,
        version: None,
        access: access::argo(client, namespace).await,
        repositories: Vec::new(),
        destinations: Vec::new(),
        projects: Vec::new(),
        sign_in: None,
        notifications: None,
    };
    if !found.access.allowed {
        return Ok((found, Vec::new()));
    }
    let mut searched = vec![namespace.to_owned()];
    searched.extend(
        namespaces
            .iter()
            .filter(|other| *other != namespace)
            .cloned(),
    );
    let kinds = [
        (GROUP, "Application"),
        (GROUP, "ApplicationSet"),
        (GROUP, "AppProject"),
    ];
    let (registrations, listed) = futures_util::try_join!(
        secrets::read(client, cluster, namespace),
        list(client, &kinds, &searched),
    )?;
    let (registrations, cut) = registrations;
    let (listed, mut gaps) = listed;
    let apps = applications(cluster, &listed);
    gaps.extend(listed.iter().flat_map(|listed| listed.gaps.iter().cloned()));
    let users = Users {
        apps: apps
            .iter()
            .filter(|app| {
                app.instance(homes).map_or_else(
                    || app.controller.is_none(),
                    |instance| instance == namespace,
                )
            })
            .collect(),
        incomplete: !gaps.is_empty(),
    };
    let complete = cut.is_none();
    gaps.extend(cut);
    found.repositories = instance::repositories(&registrations, complete, &users);
    found.destinations = instance::destinations(&registrations, complete, &users);
    let projects = listed.iter().find(|listed| listed.kind == "AppProject");
    found.projects = instance::projects(cluster, namespace, projects, &users);
    let (sign_in, notifications) = config::read(client, namespace, &mut gaps).await?;
    found.sign_in = Some(sign_in);
    found.notifications = Some(notifications);
    Ok((found, gaps))
}

pub(super) fn applications(cluster: &str, listed: &[Listed]) -> Vec<Application> {
    let mut apps: Vec<_> = listed
        .iter()
        .filter(|listed| matches!(listed.kind.as_str(), "Application" | "ApplicationSet"))
        .flat_map(|listed| {
            listed
                .objects
                .iter()
                .map(|object| Application::read(listed.reference(cluster, object), object))
        })
        .collect();
    apps.sort_by_cached_key(|app| {
        (
            app.object.kind.clone(),
            app.object.namespace.clone(),
            app.object.name.clone(),
        )
    });
    apps
}
