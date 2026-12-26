//! Joins one instance's registrations and projects with the Applications that use them.
use super::application::{Application, IN_CLUSTER, Shared};
use super::secrets::{Registration, Role};
use crate::commands::admin::lists::Listed;
use crate::commands::delivery::argo::report::items;
use crate::commands::delivery::flux::object::text;
use crate::commands::json::at;
use crate::models::{
    ArgoAdminDestination, ArgoAdminProject, ArgoAdminRepository, ArgoOrphanMonitoring,
    ArgoProjectDestination, ArgoProjectRole, ArgoRepositoryRole, GitOpsConnectionHealth,
    GitOpsConnectionState, GitOpsDependents, GitOpsHiddenObjects,
};
use kube::api::DynamicObject;
use serde_json::Value;

/// The Applications and `ApplicationSets` of one instance.
pub(super) struct Users<'a> {
    pub(super) apps: Vec<&'a Application>,
    /// Some lists were denied, failed or were cut.
    pub(super) incomplete: bool,
}

impl Users<'_> {
    fn dependents(&self, uses: impl Fn(&Application) -> bool) -> GitOpsDependents {
        GitOpsDependents {
            objects: self
                .apps
                .iter()
                .filter(|app| uses(app))
                .map(|app| app.object.clone())
                .collect(),
            hidden: self.incomplete.then(|| GitOpsHiddenObjects {
                count: None,
                message: "More objects may use it, because some could not be read.".into(),
            }),
        }
    }

    fn connection(
        &self,
        uses: impl Fn(&Application) -> bool,
        failing: impl Fn(&Shared) -> bool,
    ) -> GitOpsConnectionHealth {
        let found: Vec<_> = self.apps.iter().filter(|app| uses(app)).collect();
        let report = found
            .iter()
            .flat_map(|app| &app.shared)
            .find(|(cause, _)| failing(cause));
        let (state, detail) = if let Some((_, report)) = report {
            (
                GitOpsConnectionState::Failing,
                format!("An object that uses it reports: {}", report.message),
            )
        } else if found.iter().any(|app| app.compared) {
            (
                GitOpsConnectionState::Working,
                "Applications that use it report a current comparison.".to_owned(),
            )
        } else if found.is_empty() {
            (
                GitOpsConnectionState::NotReported,
                "No readable Application uses it.".to_owned(),
            )
        } else {
            (
                GitOpsConnectionState::NotReported,
                "No Application that uses it reports a comparison.".to_owned(),
            )
        };
        GitOpsConnectionHealth { state, detail }
    }
}

/// `complete` is false when a registration may be missing. Nothing is then called unregistered.
pub(super) fn repositories(
    registrations: &[Registration],
    complete: bool,
    users: &Users<'_>,
) -> Vec<ArgoAdminRepository> {
    let mut found = Vec::new();
    let mut registered = Vec::new();
    for (registration, url) in registrations
        .iter()
        .filter(|registration| registration.role == Role::Repository)
        .filter_map(|registration| Some((registration, registration.url.as_deref()?)))
    {
        let key = super::application::Address::new(url, false).key;
        found.push(repository(
            registration,
            ArgoRepositoryRole::Repository,
            url,
            users.connection(
                |app| uses(app, &key),
                |cause| matches!(cause, Shared::Repository(address) if address.key == key),
            ),
            users.dependents(|app| uses(app, &key)),
        ));
        registered.push(key);
    }
    for (registration, url) in registrations
        .iter()
        .filter(|registration| registration.role == Role::CredentialTemplate)
        .filter_map(|registration| Some((registration, registration.url.as_deref()?)))
    {
        // Argo CD compares the text of the address, so the spelling counts here.
        let prefix = url.to_lowercase();
        let applies = |app: &Application| {
            app.repositories
                .iter()
                .any(|address| address.shown.to_lowercase().starts_with(&prefix))
        };
        found.push(repository(
            registration,
            ArgoRepositoryRole::CredentialTemplate,
            url,
            GitOpsConnectionHealth {
                state: GitOpsConnectionState::NotReported,
                detail: "A credential template has no connection of its own.".into(),
            },
            users.dependents(applies),
        ));
    }
    if !complete {
        return found;
    }
    let mut unregistered: Vec<_> = Vec::new();
    for address in users.apps.iter().flat_map(|app| &app.repositories) {
        if !registered.contains(&address.key) {
            registered.push(address.key.clone());
            unregistered.push(address);
        }
    }
    found.extend(unregistered.into_iter().map(|address| ArgoAdminRepository {
        object: None,
        role: ArgoRepositoryRole::Unregistered,
        name: None,
        url: address.shown.clone(),
        repository_type: address.format.into(),
        managed_by: None,
        connection: users.connection(
            |app| uses(app, &address.key),
            |cause| matches!(cause, Shared::Repository(failed) if failed.key == address.key),
        ),
        dependents: users.dependents(|app| uses(app, &address.key)),
    }));
    found
}

fn uses(app: &Application, key: &str) -> bool {
    app.repositories.iter().any(|address| address.key == key)
}

fn repository(
    registration: &Registration,
    role: ArgoRepositoryRole,
    url: &str,
    connection: GitOpsConnectionHealth,
    dependents: GitOpsDependents,
) -> ArgoAdminRepository {
    ArgoAdminRepository {
        object: Some(registration.object.clone()),
        role,
        name: registration.name.clone(),
        url: url.to_owned(),
        repository_type: registration
            .repository_type
            .clone()
            .unwrap_or_else(|| "git".into()),
        managed_by: registration.managed_by.clone(),
        connection,
        dependents,
    }
}

/// `complete` as in [`repositories`].
pub(super) fn destinations(
    registrations: &[Registration],
    complete: bool,
    users: &Users<'_>,
) -> Vec<ArgoAdminDestination> {
    let mut found: Vec<ArgoAdminDestination> = Vec::new();
    let clusters: Vec<_> = registrations
        .iter()
        .filter(|registration| registration.role == Role::Cluster)
        .collect();
    let own = clusters
        .iter()
        .any(|registration| registration.server.as_deref() == Some(IN_CLUSTER));
    if !own {
        found.push(destination(
            None,
            "in-cluster",
            Some(IN_CLUSTER),
            true,
            users,
        ));
    }
    for registration in clusters {
        let server = registration.server.as_deref();
        let name = registration
            .name
            .as_deref()
            .or(server)
            .unwrap_or(&registration.object.name);
        found.push(destination(Some(registration), name, server, true, users));
    }
    if !complete {
        return found;
    }
    for app in &users.apps {
        let Some(label) = app.destination.label() else {
            continue;
        };
        let known = found
            .iter()
            .any(|known| app.destination.is(&known.name, known.server.as_deref()));
        if !known {
            let server = app.destination.server.as_deref();
            found.push(destination(None, label, server, false, users));
        }
    }
    found
}

fn destination(
    registration: Option<&Registration>,
    name: &str,
    server: Option<&str>,
    registered: bool,
    users: &Users<'_>,
) -> ArgoAdminDestination {
    let targets = |app: &Application| app.destination.is(name, server);
    let connection = if registered {
        users.connection(targets, |cause| {
            matches!(cause, Shared::Destination(label) if Some(label.as_str()) == server || label == name)
        })
    } else {
        GitOpsConnectionHealth {
            state: GitOpsConnectionState::Failing,
            detail: "Applications use it, and no Secret registers it.".into(),
        }
    };
    ArgoAdminDestination {
        object: registration.map(|registration| registration.object.clone()),
        name: name.to_owned(),
        server: server.map(str::to_owned),
        registered,
        managed_by: registration.and_then(|registration| registration.managed_by.clone()),
        connection,
        dependents: users.dependents(targets),
    }
}

pub(super) fn projects(
    cluster: &str,
    namespace: &str,
    listed: Option<&Listed>,
    users: &Users<'_>,
) -> Vec<ArgoAdminProject> {
    let Some(listed) = listed else {
        return Vec::new();
    };
    listed
        .objects
        .iter()
        .filter(|object| object.metadata.namespace.as_deref() == Some(namespace))
        .map(|object| project(listed.reference(cluster, object), object, users))
        .collect()
}

fn project(
    reference: crate::models::DeliveryObjectRef,
    object: &DynamicObject,
    users: &Users<'_>,
) -> ArgoAdminProject {
    let data = &object.data;
    let strings = |value: &Value, pointer: &str| -> Vec<String> {
        items(value, pointer)
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    };
    let owned = |value: &Value, pointer: &str| text(value, pointer).map(str::to_owned);
    let roles = items(data, "/spec/roles")
        .iter()
        .map(|role| ArgoProjectRole {
            name: owned(role, "/name").unwrap_or_default(),
            description: owned(role, "/description"),
            policies: strings(role, "/policies"),
            groups: strings(role, "/groups"),
            tokens: items(role, "/jwtTokens").len(),
        })
        .collect();
    let destinations = items(data, "/spec/destinations")
        .iter()
        .map(|destination| ArgoProjectDestination {
            server: owned(destination, "/server"),
            name: owned(destination, "/name"),
            namespace: owned(destination, "/namespace").unwrap_or_default(),
        })
        .collect();
    let name = reference.name.clone();
    // An Application without a project is in `default`.
    let member = |app: &Application| app.project.as_deref().unwrap_or("default") == name;
    // An empty object turns monitoring on, and warnings are on unless `warn` is false.
    let orphans = at(data, "/spec/orphanedResources").filter(|value| value.is_object());
    ArgoAdminProject {
        resource_version: object.metadata.resource_version.clone().unwrap_or_default(),
        description: owned(data, "/spec/description"),
        source_repos: strings(data, "/spec/sourceRepos")
            .iter()
            .map(|url| crate::commands::delivery::redact::without_credentials(url))
            .collect(),
        destinations,
        roles,
        orphans: ArgoOrphanMonitoring {
            enabled: orphans.is_some(),
            warns: orphans.is_some_and(|value| value.get("warn") != Some(&Value::Bool(false))),
            ignored: orphans.map_or(0, |value| items(value, "/ignore").len()),
            reporting: users
                .apps
                .iter()
                .filter(|app| member(app) && app.orphans)
                .count(),
        },
        dependents: users.dependents(member),
        object: reference,
    }
}
