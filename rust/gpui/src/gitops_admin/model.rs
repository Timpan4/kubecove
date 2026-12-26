//! What each row of the Administration page says. Texts and their order match the Svelte client.

use super::notes;
use crate::ui::Tone;
use kubecove_lib::models::{
    ArgoAdminDestination, ArgoAdminInstance, ArgoAdminProject, ArgoAdminRepository,
    ArgoRepositoryRole, DeliveryObjectRef, FluxAdminInventory, FluxTenantIdentity,
    GitOpsAffectedConsumer, GitOpsAffectedState, GitOpsConfigurationState, GitOpsConnectionHealth,
    GitOpsConnectionState, GitOpsDependents, GitOpsProviderState, GitOpsReadGap, GitOpsReadOutcome,
};

pub(super) const REPOSITORIES: &str = "Repositories";
pub(super) const DESTINATIONS: &str = "Destinations";
pub(super) const PROJECTS: &str = "Projects";

pub(super) enum Part {
    /// A quiet fact.
    Text(String),
    /// A state that needs attention, shown as a badge.
    State(Tone, String),
    /// What a controller reported, on a line of its own.
    Message(String),
}

impl Part {
    fn content(&self) -> &str {
        match self {
            Self::Text(text) | Self::State(_, text) | Self::Message(text) => text,
        }
    }
}

pub(super) struct Row {
    pub name: String,
    pub parts: Vec<Part>,
    /// Quiet lines below the row, which are not part of its accessible name.
    pub notes: Vec<String>,
    /// The object a change can address.
    pub object: Option<DeliveryObjectRef>,
}

impl Row {
    fn new(name: String, parts: Vec<Part>) -> Self {
        Self {
            name,
            parts,
            notes: Vec::new(),
            object: None,
        }
    }

    pub(super) fn label(&self) -> String {
        std::iter::once(self.name.as_str())
            .chain(self.parts.iter().map(Part::content))
            .collect::<Vec<_>>()
            .join(" · ")
    }

    /// Failing rows come first, then the ones with a warning.
    fn rank(&self) -> u8 {
        self.parts
            .iter()
            .map(|part| match part {
                Part::Message(_) | Part::State(Tone::Error, _) => 0,
                Part::State(Tone::Warning, _) => 1,
                _ => 2,
            })
            .min()
            .unwrap_or(2)
    }
}

pub(super) struct Section {
    pub title: &'static str,
    pub rows: Vec<Row>,
}

/// The sections with rows, and the empty ones that offer a registration. Rows that need attention
/// lead, in the order Rust gave them.
fn sections(all: Vec<(&'static str, Vec<Row>)>) -> Vec<Section> {
    all.into_iter()
        .filter(|(title, rows)| {
            !rows.is_empty() || [REPOSITORIES, DESTINATIONS, PROJECTS].contains(title)
        })
        .map(|(title, mut rows)| {
            rows.sort_by_key(Row::rank);
            Section { title, rows }
        })
        .collect()
}

fn text(content: impl Into<String>) -> Part {
    Part::Text(content.into())
}

fn warning(content: impl Into<String>) -> Part {
    Part::State(Tone::Warning, content.into())
}

fn error(content: impl Into<String>) -> Part {
    Part::State(Tone::Error, content.into())
}

pub(super) fn count(number: usize, noun: &str) -> String {
    format!("{number} {noun}{}", if number == 1 { "" } else { "s" })
}

pub(super) fn object_label(object: &DeliveryObjectRef) -> String {
    match object.namespace.as_deref() {
        Some(namespace) => format!("{} {namespace}/{}", object.kind, object.name),
        None => format!("{} {}", object.kind, object.name),
    }
}

fn used_by(dependents: &GitOpsDependents) -> Part {
    let count = dependents.objects.len();
    text(if dependents.hidden.is_some() {
        format!("Used by at least {count}")
    } else {
        format!("Used by {count}")
    })
}

fn managed_by(owner: Option<&DeliveryObjectRef>) -> Option<Part> {
    owner.map(|owner| text(format!("Managed by {} {}", owner.kind, owner.name)))
}

fn connection(health: &GitOpsConnectionHealth) -> Part {
    match health.state {
        GitOpsConnectionState::Working => text("Working"),
        GitOpsConnectionState::Failing => error("Failing"),
        GitOpsConnectionState::NotReported => text("Not reported"),
    }
}

/// What a failing connection rests on, and what KubeCove could not see.
fn connection_notes(health: &GitOpsConnectionHealth, dependents: &GitOpsDependents) -> Vec<String> {
    let failing = (health.state == GitOpsConnectionState::Failing).then(|| health.detail.clone());
    let hidden = dependents
        .hidden
        .as_ref()
        .map(|hidden| hidden.message.clone());
    failing.into_iter().chain(hidden).collect()
}

fn repository(entry: &ArgoAdminRepository) -> Row {
    let mut parts = Vec::new();
    if entry.name.is_some() {
        parts.push(text(&entry.url));
    }
    parts.push(text(&entry.repository_type));
    parts.push(connection(&entry.connection));
    parts.extend(managed_by(entry.managed_by.as_ref()));
    match entry.role {
        ArgoRepositoryRole::Repository => {}
        ArgoRepositoryRole::CredentialTemplate => parts.push(text("Credential template")),
        ArgoRepositoryRole::Unregistered => parts.push(warning("Not registered")),
    }
    parts.push(used_by(&entry.dependents));
    Row {
        notes: connection_notes(&entry.connection, &entry.dependents),
        object: entry.object.clone(),
        ..Row::new(
            entry.name.clone().unwrap_or_else(|| entry.url.clone()),
            parts,
        )
    }
}

fn destination(entry: &ArgoAdminDestination) -> Row {
    let mut parts: Vec<Part> = entry
        .server
        .iter()
        .filter(|server| **server != entry.name)
        .map(text)
        .collect();
    if !entry.registered {
        parts.push(warning("Not registered"));
    }
    parts.push(connection(&entry.connection));
    parts.extend(managed_by(entry.managed_by.as_ref()));
    parts.push(used_by(&entry.dependents));
    Row {
        notes: connection_notes(&entry.connection, &entry.dependents),
        object: entry.object.clone(),
        ..Row::new(entry.name.clone(), parts)
    }
}

fn project(entry: &ArgoAdminProject) -> Row {
    let orphans = if entry.orphans.enabled { "on" } else { "off" };
    Row {
        notes: notes::project(entry),
        object: Some(entry.object.clone()),
        ..Row::new(
            entry.object.name.clone(),
            vec![
                text(count(entry.roles.len(), "role")),
                text(format!("Orphan monitoring {orphans}")),
                used_by(&entry.dependents),
            ],
        )
    }
}

/// `configured` when it could be read, or the one word that says why not.
fn configuration(state: GitOpsConfigurationState, configured: Vec<Part>) -> Vec<Part> {
    match state {
        GitOpsConfigurationState::Configured => configured,
        GitOpsConfigurationState::NotConfigured => vec![text("Not configured")],
        GitOpsConfigurationState::Unreadable => vec![warning("Not readable")],
    }
}

pub(super) fn argo_sections(instance: &ArgoAdminInstance) -> Vec<Section> {
    let sign_in = instance.sign_in.as_ref().map(|sign_in| {
        let mut parts = configuration(sign_in.state, sign_in.types.iter().map(text).collect());
        parts.extend(sign_in.admin_enabled.map(|enabled| {
            text(if enabled {
                "Admin account on"
            } else {
                "Admin account off"
            })
        }));
        parts.extend(
            sign_in
                .default_role
                .as_ref()
                .map(|role| text(format!("Default role {role}"))),
        );
        Row::new("Sign-in".into(), parts)
    });
    let notifications = instance.notifications.as_ref().map(|found| {
        let mut configured: Vec<_> = found.services.iter().map(text).collect();
        configured.push(text(count(found.triggers.len(), "trigger")));
        configured.push(text(count(found.templates, "template")));
        Row::new(
            "Notifications".into(),
            configuration(found.state, configured),
        )
    });
    sections(vec![
        (
            REPOSITORIES,
            instance.repositories.iter().map(repository).collect(),
        ),
        (
            DESTINATIONS,
            instance.destinations.iter().map(destination).collect(),
        ),
        (PROJECTS, instance.projects.iter().map(project).collect()),
        (
            "Configuration",
            sign_in.into_iter().chain(notifications).collect(),
        ),
    ])
}

fn ready(state: Option<bool>) -> Part {
    match state {
        Some(true) => text("Ready"),
        Some(false) => error("Not ready"),
        None => warning("Not reported"),
    }
}

fn operator_rows(inventory: &FluxAdminInventory) -> Vec<Row> {
    let Some(operator) = &inventory.operator else {
        return Vec::new();
    };
    let instances = operator.instances.iter().map(|instance| {
        let mut parts = vec![ready(instance.ready)];
        let applied = instance.applied_revision.as_ref();
        parts.extend(applied.or(instance.requested_version.as_ref()).map(text));
        Row {
            notes: notes::instance(instance),
            ..Row::new(object_label(&instance.object), parts)
        }
    });
    let sets = operator.resource_sets.iter().map(|set| Row {
        notes: notes::resource_set(set),
        ..Row::new(
            object_label(&set.object),
            vec![
                ready(set.ready),
                text(count(set.input_providers.len(), "input provider")),
                text(count(set.generated.len(), "generated object")),
            ],
        )
    });
    instances.chain(sets).collect()
}

/// What needs attention comes first. `time` writes a time in the timezone the user chose.
pub(super) fn flux_sections(
    inventory: &FluxAdminInventory,
    time: impl Fn(&str) -> String,
) -> Vec<Section> {
    let controllers = inventory.controllers.iter().map(|controller| {
        let version = controller.version.as_deref();
        let mut parts = vec![
            text(version.unwrap_or("Version unknown")),
            text(match controller.cross_namespace_refs_blocked {
                Some(true) => "Cross-namespace references blocked",
                Some(false) => "Cross-namespace references allowed",
                None => "Cross-namespace references not known",
            }),
        ];
        parts.extend(
            controller
                .default_service_account
                .as_ref()
                .map(|name| text(format!("Default service account {name}"))),
        );
        Row::new(controller.component.clone(), parts)
    });
    let latency = inventory.latency.iter().map(|entry| {
        let mut parts = Vec::new();
        parts.extend(
            entry
                .interval
                .as_ref()
                .map(|every| text(format!("Every {every}"))),
        );
        parts.extend(
            entry
                .duration
                .as_ref()
                .map(|took| text(format!("Took {took}"))),
        );
        parts.extend(entry.overdue.then(|| warning("Overdue")));
        Row {
            notes: notes::latency(entry, &time),
            ..Row::new(object_label(&entry.object), parts)
        }
    });
    let sources = inventory.source_failures.iter().map(|failure| {
        let hidden = failure.dependents.hidden.as_ref();
        Row {
            notes: hidden
                .map(|hidden| hidden.message.clone())
                .into_iter()
                .collect(),
            ..Row::new(
                object_label(&failure.object),
                vec![
                    Part::Message(failure.message.clone()),
                    used_by(&failure.dependents),
                ],
            )
        }
    });
    let tenants = inventory.tenants.iter().map(|tenant| {
        Row::new(
            tenant.namespace.clone(),
            vec![
                match tenant.identity {
                    FluxTenantIdentity::OwnAccounts => text("Own service account"),
                    FluxTenantIdentity::Controller => warning("Controller permissions"),
                    FluxTenantIdentity::NotKnown => warning("Not known"),
                },
                text(count(tenant.objects, "object")),
                text(&tenant.detail),
            ],
        )
    });
    let references = inventory.cross_namespace.iter().map(|reference| {
        Row::new(
            object_label(&reference.object),
            vec![
                text(object_label(&reference.target)),
                text(&reference.field),
                match reference.blocked {
                    Some(true) => error("Blocked"),
                    Some(false) => text("Allowed"),
                    None => warning("Not known"),
                },
            ],
        )
    });
    let accounts = inventory.impersonation.iter().map(|account| {
        let mut parts = vec![match account.exists {
            Some(true) => text("Found"),
            Some(false) => error("Not found"),
            None => warning("Not checked"),
        }];
        parts.extend(account.defaulted.then(|| text("Controller default")));
        parts.push(text(format!("Used by {}", account.objects.len())));
        Row::new(
            format!("{}/{}", account.namespace, account.service_account),
            parts,
        )
    });
    sections(vec![
        ("Source failures", sources.collect()),
        ("Controllers", controllers.collect()),
        ("Reconciliation", latency.collect()),
        ("Tenants", tenants.collect()),
        ("Cross-namespace references", references.collect()),
        ("Service accounts", accounts.collect()),
        ("Flux Operator", operator_rows(inventory)),
    ])
}

/// Absence, or the reason nothing was found. A provider that was found needs no sentence.
pub(super) fn provider_note(provider: &str, state: GitOpsProviderState) -> Option<String> {
    match state {
        GitOpsProviderState::NotInstalled => Some(format!("{provider} is not installed.")),
        GitOpsProviderState::NotFound => Some(format!(
            "{provider} CRDs are served, but no controller was found."
        )),
        GitOpsProviderState::Unreadable => Some(format!(
            "No {provider} controller was found, and some reads failed."
        )),
        GitOpsProviderState::Ready
        | GitOpsProviderState::Degraded
        | GitOpsProviderState::Incomplete => None,
    }
}

pub(super) fn gaps(gaps: &[GitOpsReadGap]) -> Vec<String> {
    gaps.iter()
        .map(|gap| {
            let outcome = match gap.outcome {
                GitOpsReadOutcome::Denied => "Denied",
                GitOpsReadOutcome::Failed => "Failed",
            };
            let namespace = gap.namespace.as_deref().unwrap_or("all namespaces");
            format!("{outcome}: {} in {namespace}", gap.permission)
        })
        .collect()
}

pub(super) fn flux_notes(inventory: &FluxAdminInventory) -> Vec<String> {
    let kinds = |label: &str, kinds: &[String]| {
        (!kinds.is_empty()).then(|| format!("{label}: {}", kinds.join(", ")))
    };
    kinds("CRDs not served", &inventory.missing_kinds)
        .into_iter()
        .chain(kinds(
            "API discovery did not answer for",
            &inventory.unknown_kinds,
        ))
        .chain(gaps(&inventory.read_gaps))
        .collect()
}

pub(super) fn consumer_state(state: GitOpsAffectedState) -> (Tone, &'static str) {
    match state {
        GitOpsAffectedState::Failing => (Tone::Error, "Failing"),
        GitOpsAffectedState::Waiting => (Tone::Warning, "Waiting"),
    }
}

pub(super) fn waits_for(consumer: &GitOpsAffectedConsumer) -> Option<String> {
    let via = consumer.via.as_ref()?;
    Some(format!("Waits for {}", object_label(via)))
}

pub(super) fn consumer_label(consumer: &GitOpsAffectedConsumer) -> String {
    [
        Some(format!("Open {}", object_label(&consumer.object))),
        Some(consumer_state(consumer.state).1.to_owned()),
        consumer.message.clone(),
        waits_for(consumer),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ")
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
