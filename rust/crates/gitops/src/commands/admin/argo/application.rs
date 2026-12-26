//! What one Application or `ApplicationSet` uses, and which shared object its failure belongs to.
//!
//! Argo CD reports failures as text. A text is matched to a repository, destination or the
//! repo-server only by phrases Argo CD writes for that case. Everything else stays the object's
//! own failure, because a wrong group would hide it.
use crate::commands::delivery::argo::report::items;
use crate::commands::delivery::argo::source::{Source, repository};
use crate::commands::delivery::consumers::repository::{Repository, RepositoryKind};
use crate::commands::delivery::flux::object::text;
use crate::commands::delivery::redact::without_credentials;
use crate::models::DeliveryObjectRef;
use kube::api::DynamicObject;
use serde_json::Value;

/// Argo CD's address of the cluster it runs in.
pub(in crate::commands::admin) const IN_CLUSTER: &str = "https://kubernetes.default.svc";

/// The gRPC code Argo CD gets when the repo-server does not answer, so no repository was tried.
const RENDERER: [&str; 1] = ["code = unavailable"];
/// The failure is in the content, which can name another address.
const CONTENT: [&str; 4] = [
    "manifest generation error",
    "`kustomize build",
    "`helm ",
    "unable to resolve",
];
const REPOSITORY: [&str; 16] = [
    "failed to list refs",
    "failed to fetch",
    "failed to initialize repository",
    "error fetching chart",
    "error testing repository connectivity",
    "authentication required",
    "authorization failed",
    "authentication failed",
    "could not read from remote repository",
    "repository not found",
    "repository not accessible",
    "no such host",
    "connection refused",
    "i/o timeout",
    "x509:",
    "ssh: handshake failed",
];
const DESTINATION: [&str; 6] = [
    "there are no clusters with this name",
    "unable to find destination server",
    "failed to get cluster info",
    "error getting cluster",
    "failed to load live state",
    "error synchronizing cache state",
];

/// A repository as Applications name it. `key` is equal for every spelling of one address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::commands::admin) struct Address {
    pub(in crate::commands::admin) key: String,
    /// Without credentials.
    pub(in crate::commands::admin) shown: String,
    /// What Applications read from it: `helm` for a chart, otherwise `git`.
    pub(in crate::commands::admin) format: &'static str,
}

impl Address {
    pub(in crate::commands::admin) fn new(url: &str, chart: bool) -> Self {
        let shown = repository(url);
        let kinds = [
            RepositoryKind::Git,
            RepositoryKind::Helm,
            RepositoryKind::HelmOci,
        ];
        let key = kinds
            .into_iter()
            .find_map(|kind| Repository::new(kind, url))
            .map_or_else(
                || shown.clone(),
                |repository| repository.display().to_owned(),
            );
        let format = if chart { "helm" } else { "git" };
        Self { key, shown, format }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::commands::admin) struct Destination {
    pub(in crate::commands::admin) server: Option<String>,
    pub(in crate::commands::admin) name: Option<String>,
}

impl Destination {
    fn read(spec: &Value) -> Self {
        // An expression of an ApplicationSet template names no destination yet.
        let field = |pointer| {
            text(spec, pointer)
                .filter(|value| !value.contains("{{"))
                .map(|value| repository(value).trim_end_matches('/').to_owned())
        };
        Self {
            server: field("/destination/server"),
            name: field("/destination/name"),
        }
    }

    /// Argo CD refuses an Application that sets both.
    pub(in crate::commands::admin) fn label(&self) -> Option<&str> {
        self.server.as_deref().or(self.name.as_deref())
    }

    pub(in crate::commands::admin) fn is(&self, name: &str, server: Option<&str>) -> bool {
        match (&self.server, &self.name) {
            (Some(own), _) => server.is_some_and(|server| server.trim_end_matches('/') == own),
            (None, Some(own)) => own == name,
            (None, None) => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::commands::admin) enum Shared {
    Repository(Address),
    Destination(String),
    Renderer,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::commands::admin) struct Report {
    pub(in crate::commands::admin) message: String,
    pub(in crate::commands::admin) since: Option<String>,
}

#[derive(Debug, Clone)]
pub(in crate::commands::admin) struct Application {
    pub(in crate::commands::admin) object: DeliveryObjectRef,
    pub(in crate::commands::admin) project: Option<String>,
    /// The namespace of the instance that works on it, which Argo CD reports since 2.11.
    pub(in crate::commands::admin) controller: Option<String>,
    pub(in crate::commands::admin) repositories: Vec<Address>,
    pub(in crate::commands::admin) destination: Destination,
    pub(in crate::commands::admin) shared: Vec<(Shared, Report)>,
    pub(in crate::commands::admin) own: Option<Report>,
    /// Its last comparison reached the repository and the destination.
    pub(in crate::commands::admin) compared: bool,
    pub(in crate::commands::admin) orphans: bool,
}

impl Application {
    pub(in crate::commands::admin) fn read(
        object: DeliveryObjectRef,
        source: &DynamicObject,
    ) -> Self {
        let data = &source.data;
        if object.kind == "ApplicationSet" {
            return Self::set(object, data);
        }
        let spec = data.get("spec").unwrap_or(&Value::Null);
        let mut app = Self::uses(object, spec);
        app.controller = text(data, "/status/controllerNamespace").map(str::to_owned);
        let mut own = None;
        let mut failed = false;
        for condition in items(data, "/status/conditions") {
            let kind = text(condition, "/type").unwrap_or_default();
            app.orphans |= kind == "OrphanedResourceWarning";
            if !kind.ends_with("Error") {
                continue;
            }
            failed = true;
            let message = text(condition, "/message").unwrap_or(kind);
            app.sort(
                message,
                text(condition, "/lastTransitionTime"),
                String::new(),
                &mut own,
            );
        }
        let sync = text(data, "/status/sync/status").unwrap_or_default();
        app.compared = !failed && matches!(sync, "Synced" | "OutOfSync");
        // The result of an operation stays until the next one, also after a later success.
        let phase = text(data, "/status/operationState/phase").unwrap_or_default();
        if sync != "Synced" && matches!(phase, "Failed" | "Error") && app.shared.is_empty() {
            let message = text(data, "/status/operationState/message").unwrap_or(phase);
            let since = text(data, "/status/operationState/finishedAt");
            app.sort(message, since, "Last sync failed: ".into(), &mut own);
        }
        let health = text(data, "/status/health/status").unwrap_or_default();
        if own.is_none() && matches!(health, "Degraded" | "Missing") {
            own = Some(Report {
                message: format!("Health is {health}."),
                since: text(data, "/status/health/lastTransitionTime").map(str::to_owned),
            });
        }
        app.own = own;
        app
    }

    fn set(object: DeliveryObjectRef, data: &Value) -> Self {
        let template = data.pointer("/spec/template/spec").unwrap_or(&Value::Null);
        let mut app = Self::uses(object, template);
        generator_addresses(items(data, "/spec/generators"), &mut app.repositories);
        let mut own = None;
        for condition in items(data, "/status/conditions") {
            if text(condition, "/type") == Some("ErrorOccurred")
                && text(condition, "/status") == Some("True")
            {
                let message = text(condition, "/message").unwrap_or("The generator failed.");
                let since = text(condition, "/lastTransitionTime");
                app.sort(message, since, String::new(), &mut own);
            }
        }
        app.own = own;
        app
    }

    fn uses(object: DeliveryObjectRef, spec: &Value) -> Self {
        let mut repositories = Vec::new();
        for source in Source::all(spec) {
            add_address(source.repo(), !source.chart().is_empty(), &mut repositories);
        }
        Self {
            object,
            project: text(spec, "/project")
                .filter(|project| !project.contains("{{"))
                .map(str::to_owned),
            controller: None,
            repositories,
            destination: Destination::read(spec),
            shared: Vec::new(),
            own: None,
            compared: false,
            orphans: false,
        }
    }

    /// The namespace of its instance among `homes`, or `None` when that is not certain.
    pub(in crate::commands::admin) fn instance<'a>(&self, homes: &'a [String]) -> Option<&'a str> {
        let own = self
            .controller
            .as_ref()
            .or(self.object.namespace.as_ref())?;
        homes.iter().find(|home| *home == own).map(String::as_str)
    }

    /// Files one reported failure under the shared object it names, or under the object itself.
    fn sort(
        &mut self,
        message: &str,
        since: Option<&str>,
        prefix: String,
        own: &mut Option<Report>,
    ) {
        let report = Report {
            message: without_credentials(message).trim().to_owned(),
            since: since.map(str::to_owned),
        };
        match self.cause(message) {
            Some(cause) if self.shared.iter().any(|(known, _)| *known == cause) => {}
            Some(cause) => self.shared.push((cause, report)),
            None if own.is_none() => {
                *own = Some(Report {
                    message: prefix + &report.message,
                    ..report
                });
            }
            None => {}
        }
    }

    fn cause(&self, message: &str) -> Option<Shared> {
        let lower = message.to_lowercase();
        let says = |phrases: &[&str]| phrases.iter().any(|phrase| lower.contains(phrase));
        if says(&DESTINATION) {
            return self
                .destination
                .label()
                .map(|label| Shared::Destination(label.to_owned()));
        }
        if says(&CONTENT) {
            return None;
        }
        if says(&RENDERER) {
            return Some(Shared::Renderer);
        }
        if !says(&REPOSITORY) {
            return None;
        }
        self.named_repository(message).map(Shared::Repository)
    }

    /// The one repository a message is about. With several and no hint, none is blamed.
    fn named_repository(&self, message: &str) -> Option<Address> {
        if let [only] = self.repositories.as_slice() {
            return Some(only.clone());
        }
        let shown = without_credentials(message);
        let mut named = self
            .repositories
            .iter()
            .filter(|address| shown.contains(&address.shown) || shown.contains(&address.key));
        match (named.next(), named.next()) {
            (Some(address), None) => Some(address.clone()),
            _ => None,
        }
    }
}

fn add_address(url: &str, chart: bool, addresses: &mut Vec<Address>) {
    if url.is_empty() || url.contains("{{") {
        return;
    }
    let address = Address::new(url, chart);
    if !addresses.iter().any(|known| known.key == address.key) {
        addresses.push(address);
    }
}

/// Git generators, also inside a matrix or merge generator.
fn generator_addresses(generators: &[Value], addresses: &mut Vec<Address>) {
    for generator in generators {
        add_address(
            text(generator, "/git/repoURL").unwrap_or_default(),
            false,
            addresses,
        );
        for nested in ["/matrix/generators", "/merge/generators"] {
            generator_addresses(items(generator, nested), addresses);
        }
    }
}
