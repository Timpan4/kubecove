//! Argo CD projects.
use super::dependents::{self, Used};
use super::{Owner, invalid, refuse};
use crate::commands::delivery::redact::without_credentials;
use crate::commands::helpers::{validate_path_segment, write_outcome::plain_error};
use crate::models::{
    AppError, AppErrorKind, ArgoProjectSettings, GitOpsAdminTarget, PlanObjectRef, PlanOperation,
};
use kube::Client;
use kube::api::{Api, ApiResource, DynamicObject};
use kubecove_kube::commands::discover_resources;
use kubecove_kube::commands::plan::{PlanItemMeta, PlanReviewer};
use serde_json::{Value, json};

const GROUP: &str = "argoproj.io";
const KIND: &str = "AppProject";
/// Argo CD puts every Application without a project into it.
const DEFAULT: &str = "default";

pub(super) async fn create(
    plan: &mut PlanReviewer,
    namespace: &str,
    name: &str,
    settings: &ArgoProjectSettings,
) -> Result<(), AppError> {
    let name = name.trim();
    validate_path_segment(name, "project name")?;
    check(settings)?;
    let nothing = Value::Null;
    let repositories = repositories(&nothing, &settings.source_repos)?;
    let resource = resource(&plan.client()).await?;
    let mut object = DynamicObject::new(name, &resource).within(namespace);
    let mut spec = spec(settings, &repositories.entries);
    if let Some(fields) = spec.as_object_mut() {
        fields.retain(|_, value| !value.is_null());
    }
    object.data = json!({ "spec": spec });
    let meta = PlanItemMeta::new(
        PlanOperation::Create,
        format!("Creates Argo CD project {name}. It has no roles yet."),
    );
    Box::pin(plan.create(&resource, true, object, meta)).await
}

pub(super) async fn edit(
    plan: &mut PlanReviewer,
    namespace: &str,
    target: &GitOpsAdminTarget,
    resource_version: &str,
    settings: &ArgoProjectSettings,
) -> Result<(), AppError> {
    check(settings)?;
    let client = plan.client();
    let resource = resource(&client).await?;
    let live = live(&client, namespace, &resource, target).await?;
    // The settings hold whole lists. On another version they would undo someone else's change.
    if live.metadata.resource_version.as_deref() != Some(resource_version) {
        return Err(invalid(format!(
            "Project {} changed after you opened it. Refresh the administration page and edit it again.",
            target.name
        )));
    }
    let repositories = repositories(&live.data["spec"], &settings.source_repos)?;
    let desired = spec(settings, &repositories.entries);
    let mut meta = PlanItemMeta::new(
        PlanOperation::Edit,
        format!(
            "Changes what Applications in project {} may use. Roles, sync windows and signature keys stay.",
            target.name
        ),
    );
    if let Some(owner) = Owner::of(&live.metadata, GROUP, KIND) {
        refuse_managed(plan, &resource, &live, owner, meta);
        return Ok(());
    }
    if repositories.hidden {
        meta.notices.push(
            "KubeCove hides the user, password or query of a repository address. Entries that you did not change keep it.".into(),
        );
    }
    if narrows(&live.data["spec"], &desired) {
        let used = Used::Project(&target.name);
        let found = dependents::find(&client, namespace, &used).await?;
        meta.notices.push(
            "This takes away repositories or destinations that Applications in this project may use now.".into(),
        );
        meta.notices.extend(found.notices());
        if target.name == DEFAULT && !found.none() {
            refuse(
                plan,
                reference(&resource, &live),
                "Applications use the default project, or KubeCove could not check all of them. Taking away a repository or destination can lock them out. Move them to another project first.".into(),
                meta,
            );
            return Ok(());
        }
    }
    let patch = json!({ "spec": desired });
    Box::pin(plan.patch(&resource, &live, patch, meta)).await
}

pub(super) async fn remove(
    plan: &mut PlanReviewer,
    namespace: &str,
    target: &GitOpsAdminTarget,
) -> Result<(), AppError> {
    let client = plan.client();
    let resource = resource(&client).await?;
    let live = live(&client, namespace, &resource, target).await?;
    let mut meta = PlanItemMeta::new(
        PlanOperation::Delete,
        format!(
            "Removes project {} with its roles. Argo CD stops syncing Applications that name it.",
            target.name
        ),
    );
    if target.name == DEFAULT {
        refuse(
            plan,
            reference(&resource, &live),
            "Argo CD needs the default project. Without it, Applications that name no project stop working.".into(),
            meta,
        );
        return Ok(());
    }
    if let Some(owner) = Owner::of(&live.metadata, GROUP, KIND) {
        refuse_managed(plan, &resource, &live, owner, meta);
        return Ok(());
    }
    let used = Used::Project(&target.name);
    let found = dependents::find(&client, namespace, &used).await?;
    meta.notices.extend(found.notices());
    Box::pin(plan.delete(&resource, &live, None, meta)).await
}

fn refuse_managed(
    plan: &mut PlanReviewer,
    resource: &ApiResource,
    live: &DynamicObject,
    owner: Owner,
    mut meta: PlanItemMeta,
) {
    let reason = owner.reason();
    meta.managed_by = owner.object;
    refuse(plan, reference(resource, live), reason, meta);
}

async fn resource(client: &Client) -> Result<ApiResource, AppError> {
    discover_resources(client, &[GROUP])
        .await?
        .resources
        .into_iter()
        .map(|(resource, _)| resource)
        .find(|resource| resource.group == GROUP && resource.kind == KIND)
        .ok_or_else(|| {
            AppError::new(
                "This cluster does not serve Argo CD projects.",
                AppErrorKind::UnsupportedOperation,
            )
        })
}

/// The exact project the user picked.
async fn live(
    client: &Client,
    namespace: &str,
    resource: &ApiResource,
    target: &GitOpsAdminTarget,
) -> Result<DynamicObject, AppError> {
    validate_path_segment(&target.name, "project name")?;
    let live = Api::<DynamicObject>::namespaced_with(client.clone(), namespace, resource)
        .get(&target.name)
        .await
        .map_err(plain_error)?;
    if live.metadata.uid.as_ref() != Some(&target.uid) {
        return Err(invalid(format!(
            "Another project replaced {}. Refresh the administration page.",
            target.name
        )));
    }
    Ok(live)
}

fn reference(resource: &ApiResource, live: &DynamicObject) -> PlanObjectRef {
    PlanObjectRef {
        api_version: resource.api_version.clone(),
        kind: resource.kind.clone(),
        namespace: live.metadata.namespace.clone(),
        name: live.metadata.name.clone().unwrap_or_default(),
    }
}

fn check(settings: &ArgoProjectSettings) -> Result<(), AppError> {
    for url in &settings.source_repos {
        if url.trim().is_empty() {
            return Err(invalid("A repository in the project is empty."));
        }
    }
    for destination in &settings.destinations {
        let set = |value: &Option<String>| {
            value
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty())
        };
        if set(&destination.server) == set(&destination.name) {
            return Err(invalid(
                "Each destination needs either a server or a cluster name.",
            ));
        }
        if destination.namespace.trim().is_empty() {
            return Err(invalid(
                "Each destination needs a namespace. Use * for all of them.",
            ));
        }
    }
    Ok(())
}

struct Repositories<'a> {
    entries: Vec<&'a str>,
    /// Whether a kept entry has a part that no client sees.
    hidden: bool,
}

/// What `submitted` means for the project with the spec `live`. The inventory shows addresses
/// without credentials, so an entry that reads like a live one is that one, unchanged.
fn repositories<'a>(
    live: &'a Value,
    submitted: &'a [String],
) -> Result<Repositories<'a>, AppError> {
    let mut known: Vec<(String, &str)> = live["sourceRepos"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|url| (without_credentials(url).trim().to_owned(), url))
        .collect();
    let mut entries = Vec::with_capacity(submitted.len());
    let mut kept: Vec<(String, &str)> = Vec::new();
    for url in submitted {
        let url = url.trim();
        if let Some(at) = known.iter().position(|(shown, _)| shown == url) {
            let live = known.remove(at);
            entries.push(live.1);
            kept.push(live);
        } else if holds_credential(url) {
            // Without the address, because of what it holds.
            return Err(invalid(
                "Remove the user, password or query from the repository addresses.",
            ));
        } else {
            entries.push(url);
        }
    }
    // Two addresses that differ only in the hidden part look the same, also when one is removed.
    let unclear = known
        .iter()
        .any(|(shown, left)| kept.iter().any(|(same, url)| same == shown && url != left));
    if unclear {
        return Err(invalid(
            "Two repository addresses differ only in the user or password that KubeCove hides, so it cannot tell which one to remove. Change this project in its source.",
        ));
    }
    let hidden = kept.iter().any(|(shown, url)| shown != url.trim());
    Ok(Repositories { entries, hidden })
}

/// The user of an `ssh` address is a login that Argo CD needs, not a secret.
fn holds_credential(url: &str) -> bool {
    let address = url.strip_prefix('!').unwrap_or(url);
    let login = address
        .split_once("://")
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("ssh"))
        .and_then(|(_, rest)| rest.split_once('@'))
        .filter(|(user, _)| !user.is_empty() && !user.contains([':', '/', '?', '#']));
    match login {
        Some((_, rest)) => {
            let address = format!("ssh://{rest}");
            without_credentials(&address) != address
        }
        None => without_credentials(url) != url,
    }
}

/// As a merge patch, `null` removes a field. Every field that is not named keeps its live value.
fn spec(settings: &ArgoProjectSettings, repositories: &[&str]) -> Value {
    json!({
        "description": settings.description,
        "sourceRepos": repositories,
        "destinations": settings.destinations,
        "orphanedResources": settings.orphan_warnings.map(|warn| json!({ "warn": warn })),
    })
}

/// Whether an allowed entry goes away or a new one denies something. Both can stop an Application.
fn narrows(live: &Value, desired: &Value) -> bool {
    [
        (&live["sourceRepos"], &desired["sourceRepos"]),
        (&live["destinations"], &desired["destinations"]),
    ]
    .into_iter()
    .any(|(live, desired)| {
        let (live, desired) = (entries(live), entries(desired));
        live.iter()
            .any(|entry| !denies(entry) && !desired.contains(entry))
            || desired
                .iter()
                .any(|entry| denies(entry) && !live.contains(entry))
    })
}

/// Each repository, or the server, name and namespace of each destination.
fn entries(list: &Value) -> Vec<[&str; 4]> {
    list.as_array()
        .into_iter()
        .flatten()
        .map(|entry| {
            let field = |key: &str| entry[key].as_str().unwrap_or_default();
            [
                entry.as_str().unwrap_or_default(),
                field("server"),
                field("name"),
                field("namespace"),
            ]
        })
        .collect()
}

fn denies(entry: &[&str; 4]) -> bool {
    entry.iter().any(|value| value.starts_with('!'))
}
