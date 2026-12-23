//! The facts one Argo CD Application reports about itself, without judging them.
use super::super::{evidence, redact::without_credentials};
use crate::commands::json::at;
use crate::models::{
    DeliveryBasis, DeliveryClaim, DeliveryClaimConfirmation, DeliveryDestination,
    DeliveryDestinationState, DeliveryEvidence, DeliveryGap, DeliveryGapReason, DeliveryObjectRef,
    DeliveryProvider, DeliveryRevision, DeliveryRevisionRole, DeliverySource, DeliverySourceRole,
    DeliveryStatusFact, DeliveryValuesFile,
};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::{ObjectMeta, OwnerReference};
use kube::api::DynamicObject;
use kubecove_kube::commands::helpers::git_ops_claims;
use serde_json::{Map, Value, json};
use std::borrow::Cow;
use std::sync::OnceLock;

/// Argo CD's own names for the cluster it runs in.
const IN_CLUSTER_SERVER: &str = "https://kubernetes.default.svc";
const IN_CLUSTER_NAME: &str = "in-cluster";
/// The Application's sources render one object more than once.
const REPEATED_RESOURCE: &str = "RepeatedResourceWarning";
/// Another Application tracks an object of this one.
const SHARED_RESOURCE: &str = "SharedResourceWarning";

pub(in crate::commands::delivery) struct Report<'a> {
    pub(in crate::commands::delivery) object: DeliveryObjectRef,
    app: &'a DynamicObject,
    /// The sources in the spec, which most lists of Applications never need.
    sources: OnceLock<Vec<Source<'a>>>,
    /// What [`Report::compared_to_older_spec`] found, which several facts need.
    older: OnceLock<bool>,
}

/// Where a source is configured.
#[derive(Clone, Copy)]
enum Position {
    Hydrator,
    Single,
    Listed(usize),
}

/// A source, whose fields are looked up when they are asked for.
pub(in crate::commands::delivery) struct Source<'a> {
    position: Position,
    value: &'a Value,
}

/// A non-empty string at `pointer`.
pub(in crate::commands::delivery) fn text<'a>(value: &'a Value, pointer: &str) -> Option<&'a str> {
    at(value, pointer)
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
}

fn string<'a>(value: &'a Value, pointer: &str) -> &'a str {
    text(value, pointer).unwrap_or_default()
}

fn items<'a>(value: &'a Value, pointer: &str) -> &'a [Value] {
    at(value, pointer)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

/// A repository without credentials: no user part, query or fragment.
pub(in crate::commands::delivery) fn repository(url: &str) -> String {
    // An address without a scheme loses its password first, which can hold `?` or `#`.
    let url = if url.contains("://") {
        url
    } else {
        without_password(url)
    };
    let url = without_credentials(url);
    url.split(['?', '#']).next().unwrap_or_default().to_string()
}

/// An address without a scheme, without the `user:password@` before its host. `git@host:path`
/// names only a login, which stays.
pub(in crate::commands::delivery) fn without_password(address: &str) -> &str {
    match address.split_once('@') {
        Some((user, _)) if user.contains(':') => {
            address.rsplit_once('@').map_or(address, |(_, host)| host)
        }
        _ => address,
    }
}

impl<'a> Source<'a> {
    /// `ApplicationSpec.GetSources`.
    pub(in crate::commands::delivery) fn all(spec: &'a Value) -> Vec<Self> {
        let one = |position| move |value| vec![Self { position, value }];
        if let Some(hydrator) = spec.get("sourceHydrator").filter(|value| value.is_object()) {
            return one(Position::Hydrator)(hydrator);
        }
        let several = items(spec, "/sources");
        if several.is_empty() {
            return spec
                .get("source")
                .map_or_else(Vec::new, one(Position::Single));
        }
        several
            .iter()
            .enumerate()
            .map(|(index, value)| Self {
                position: Position::Listed(index),
                value,
            })
            .collect()
    }

    /// The field `source`, or the one at `hydrator` when a hydrator holds the source.
    fn text(&self, source: &str, hydrator: Option<&str>) -> &'a str {
        match self.position {
            Position::Hydrator => hydrator.map_or("", |pointer| string(self.value, pointer)),
            _ => self
                .value
                .get(source)
                .and_then(Value::as_str)
                .filter(|text| !text.trim().is_empty())
                .unwrap_or_default(),
        }
    }

    pub(in crate::commands::delivery) fn repo(&self) -> &'a str {
        match (
            self.text("repoURL", Some("/syncSource/repoURL")),
            self.position,
        ) {
            ("", Position::Hydrator) => string(self.value, "/drySource/repoURL"),
            (repo, _) => repo,
        }
    }

    pub(in crate::commands::delivery) fn path(&self) -> &'a str {
        self.text("path", Some("/syncSource/path"))
    }

    pub(in crate::commands::delivery) fn chart(&self) -> &'a str {
        self.text("chart", None)
    }

    pub(in crate::commands::delivery) fn target(&self) -> &'a str {
        self.text("targetRevision", Some("/syncSource/targetBranch"))
    }

    /// The field that holds its target revision.
    pub(in crate::commands::delivery) fn revision_field(&self) -> &'static str {
        match self.position {
            Position::Hydrator => "targetBranch",
            _ => "targetRevision",
        }
    }

    /// The name other sources use for this one.
    fn reference(&self) -> &'a str {
        self.text("ref", None)
    }

    /// Where the source is configured, such as `spec.sources[1]`.
    pub(in crate::commands::delivery) fn field(&self) -> String {
        match self.position {
            Position::Hydrator => "spec.sourceHydrator.syncSource".into(),
            Position::Single => "spec.source".into(),
            Position::Listed(index) => format!("spec.sources[{index}]"),
        }
    }

    /// Helm files in another source, each with the field that names it.
    fn referenced_files(&self) -> Vec<(String, &'a str)> {
        let field = self.field();
        let files = items(self.value, "/helm/valueFiles")
            .iter()
            .enumerate()
            .map(|(index, file)| {
                (
                    format!("{field}.helm.valueFiles[{index}]"),
                    string(file, ""),
                )
            });
        let parameters = items(self.value, "/helm/fileParameters")
            .iter()
            .enumerate()
            .map(|(index, file)| {
                let field = format!("{field}.helm.fileParameters[{index}].path");
                (field, string(file, "/path"))
            });
        files
            .chain(parameters)
            .filter(|(_, file)| file.starts_with('$'))
            .collect()
    }

    /// Argo CD takes only files for other sources from a reference without a path.
    fn renders(&self) -> bool {
        self.reference().is_empty() || !self.path().is_empty() || !self.chart().is_empty()
    }

    /// What a revision is a revision of.
    fn origin(&self) -> (&'a str, &'a str, &'a str) {
        (self.repo(), self.path(), self.chart())
    }

    fn label(&self) -> String {
        let repo = repository(self.repo());
        if !self.chart().is_empty() {
            format!("{repo} (chart {})", self.chart())
        } else if !self.renders() {
            format!("{repo} (values only)")
        } else {
            repo
        }
    }
}

impl<'a> Report<'a> {
    pub(in crate::commands::delivery) fn new(cluster: &str, app: &'a DynamicObject) -> Self {
        Self {
            object: object_ref(cluster, "Application", app),
            app,
            sources: OnceLock::new(),
            older: OnceLock::new(),
        }
    }

    fn configured(&self) -> &[Source<'a>] {
        self.sources
            .get_or_init(|| Source::all(self.data().get("spec").unwrap_or(&Value::Null)))
    }

    pub(super) fn data(&self) -> &'a Value {
        &self.app.data
    }

    pub(super) fn deleting(&self) -> bool {
        self.app.metadata.deletion_timestamp.is_some()
    }

    pub(in crate::commands::delivery) fn text(&self, pointer: &str) -> Option<&'a str> {
        text(self.data(), pointer)
    }

    /// `basis` evidence in this Application, recorded at the time in `recorded`.
    pub(super) fn fact(
        &self,
        basis: DeliveryBasis,
        field: &str,
        recorded: Option<&str>,
    ) -> DeliveryEvidence {
        DeliveryEvidence {
            recorded_at: recorded.map(str::to_string),
            ..evidence(basis, &self.object, field)
        }
    }

    fn reported(&self, field: &str, recorded: Option<&str>) -> DeliveryEvidence {
        self.fact(DeliveryBasis::ControllerReport, field, recorded)
    }

    /// When the latest operation ended, or began if it still runs.
    pub(super) fn operation_time(&self) -> Option<&'a str> {
        self.text("/status/operationState/finishedAt")
            .or_else(|| self.text("/status/operationState/startedAt"))
    }

    pub(super) fn statuses(&self) -> Vec<DeliveryStatusFact> {
        let fact = |label: &str, value: &str, message: Option<&str>, evidence| DeliveryStatusFact {
            label: label.to_string(),
            value: value.to_string(),
            message: message.map(without_credentials),
            evidence,
        };
        let mut facts = Vec::new();
        if let Some(sync) = self.text("/status/sync/status") {
            let evidence = self.reported("status.sync.status", self.text("/status/reconciledAt"));
            facts.push(fact("Sync", sync, None, evidence));
        }
        if let Some(health) = self.text("/status/health/status") {
            let evidence = self.reported(
                "status.health.status",
                self.text("/status/health/lastTransitionTime"),
            );
            let message = self.text("/status/health/message");
            facts.push(fact("Health", health, message, evidence));
        }
        if let Some(phase) = self.text("/status/operationState/phase") {
            let evidence = self.reported("status.operationState.phase", self.operation_time());
            let message = self.text("/status/operationState/message");
            facts.push(fact("Operation", phase, message, evidence));
        }
        if self.requested() {
            let evidence = self.fact(DeliveryBasis::Declared, "operation", None);
            facts.push(fact("Operation", "Requested", None, evidence));
        }
        for (index, condition) in items(self.data(), "/status/conditions").iter().enumerate() {
            // Each error type stops a sync. A warning is shown only when it is about ownership.
            if let Some(kind) = text(condition, "/type").filter(|kind| {
                kind.ends_with("Error") || matches!(*kind, REPEATED_RESOURCE | SHARED_RESOURCE)
            }) {
                let evidence = self.reported(
                    &format!("status.conditions[{index}]"),
                    text(condition, "/lastTransitionTime"),
                );
                facts.push(fact(
                    "Condition",
                    kind,
                    text(condition, "/message"),
                    evidence,
                ));
            }
        }
        facts
    }

    /// An operation was requested and the controller has not picked it up.
    pub(super) fn requested(&self) -> bool {
        self.data().get("operation").is_some_and(Value::is_object)
            && !matches!(
                self.text("/status/operationState/phase"),
                Some("Running" | "Terminating")
            )
    }

    pub(super) fn destination(&self) -> DeliveryDestination {
        let server = self.text("/spec/destination/server");
        let name = self.text("/spec/destination/name");
        let local = (server.is_some() || name.is_some())
            && server.is_none_or(|server| server == IN_CLUSTER_SERVER)
            && name.is_none_or(|name| name == IN_CLUSTER_NAME);
        let (label, field) = match (name, server) {
            (Some(name), _) => (name.to_string(), "spec.destination.name"),
            (None, Some(server)) => (repository(server), "spec.destination.server"),
            (None, None) => ("No destination set".to_string(), "spec.destination"),
        };
        DeliveryDestination {
            state: if local {
                DeliveryDestinationState::SameCluster
            } else {
                DeliveryDestinationState::Unverified
            },
            label,
            namespace: self.text("/spec/destination/namespace").map(str::to_string),
            evidence: self.fact(DeliveryBasis::Declared, field, None),
        }
    }

    pub(super) fn sources(&self) -> Vec<DeliverySource> {
        self.configured()
            .iter()
            .map(|source| DeliverySource {
                label: source.label(),
                path: Some(source.path())
                    .filter(|path| !path.is_empty())
                    .map(str::to_string),
                object: None,
            })
            .collect()
    }

    /// Which source renders and which one only holds files for another. A single source has no role.
    pub(super) fn source_roles(&self) -> Vec<DeliverySourceRole> {
        if self.configured().len() < 2 {
            return Vec::new();
        }
        // Argo CD rejects a reference name that two sources share.
        let holder = |file: &str| {
            let name = file[1..]
                .split('/')
                .next()
                .filter(|name| !name.is_empty())?;
            let mut holders = self
                .configured()
                .iter()
                .enumerate()
                .filter(|(_, source)| source.reference() == name)
                .map(|(index, _)| index);
            holders.next().filter(|_| holders.next().is_none())
        };
        self.configured()
            .iter()
            .enumerate()
            .map(|(index, source)| DeliverySourceRole {
                source_index: index,
                renders: source.renders(),
                reference: Some(source.reference())
                    .filter(|name| !name.is_empty())
                    .map(str::to_string),
                values_from: source
                    .referenced_files()
                    .into_iter()
                    .map(|(field, file)| DeliveryValuesFile {
                        file: without_credentials(file),
                        source_index: holder(file),
                        evidence: self.fact(DeliveryBasis::Declared, &field, None),
                    })
                    .collect(),
            })
            .collect()
    }

    /// Argo CD names an object that several sources render, but not those sources.
    pub(super) fn unattributed_duplicates(&self) -> Option<DeliveryGap> {
        let count = items(self.data(), "/status/conditions")
            .iter()
            .filter(|condition| text(condition, "/type") == Some(REPEATED_RESOURCE))
            .count();
        (count > 0 && self.configured().len() > 1).then(|| DeliveryGap {
            reason: DeliveryGapReason::NotReported,
            message: format!(
                "Argo CD reports {count} {} rendered more than once. The last source that renders an object takes precedence, but Argo CD does not report which sources render it.",
                if count == 1 { "object" } else { "objects" }
            ),
            object: Some(self.object.clone()),
        })
    }

    pub(super) fn revisions(&self) -> Vec<DeliveryRevision> {
        let configured = self
            .configured()
            .iter()
            .enumerate()
            .filter_map(|(index, source)| {
                let field = format!("{}.{}", source.field(), source.revision_field());
                let (value, basis) = if !source.target().is_empty() {
                    (source.target().to_string(), DeliveryBasis::Declared)
                } else if source.chart().is_empty() {
                    // Argo CD follows the default branch when a Git source names no revision.
                    ("HEAD".to_string(), DeliveryBasis::Inferred)
                } else {
                    return None;
                };
                Some(DeliveryRevision {
                    role: DeliveryRevisionRole::Configured,
                    value,
                    source_index: Some(index),
                    evidence: self.fact(basis, &field, None),
                })
            });
        configured
            .chain(self.role(DeliveryRevisionRole::Available))
            .chain(self.role(DeliveryRevisionRole::Attempted))
            .chain(self.role(DeliveryRevisionRole::Applied))
            .collect()
    }

    fn revision_holder(&self, role: DeliveryRevisionRole) -> Option<Holder<'a>> {
        let holder = |path: &str, field: &'static str, recorded_at| {
            Some(Holder {
                value: at(self.data(), path)?,
                field,
                index: None,
                recorded_at,
            })
        };
        match role {
            DeliveryRevisionRole::Configured => None,
            DeliveryRevisionRole::Available => holder(
                "/status/sync",
                "status.sync",
                self.text("/status/reconciledAt"),
            ),
            DeliveryRevisionRole::Attempted => {
                let time = self.operation_time();
                holder(
                    "/status/operationState/syncResult",
                    "status.operationState.syncResult",
                    time,
                )
                .filter(|result| slots(result.value).iter().any(Option::is_some))
                .or_else(|| {
                    holder(
                        "/status/operationState/operation/sync",
                        "status.operationState.operation.sync",
                        time,
                    )
                })
            }
            DeliveryRevisionRole::Applied => {
                let (index, entry) = items(self.data(), "/status/history")
                    .iter()
                    .enumerate()
                    .max_by_key(|(_, entry)| entry.get("id").and_then(Value::as_i64))?;
                Some(Holder {
                    value: entry,
                    field: "status.history",
                    index: Some(index),
                    recorded_at: text(entry, "/deployedAt"),
                })
            }
        }
    }

    /// The revision of each source for `role`, by position. A blank one is `None`.
    pub(super) fn slots(&self, role: DeliveryRevisionRole) -> Vec<Option<&'a str>> {
        self.revision_holder(role)
            .map_or_else(Vec::new, |holder| slots(holder.value))
    }

    /// The report for `role` names other repositories, paths or charts than the spec does now, or
    /// another order, so its revisions are not of these sources. Argo CD writes the sources next to
    /// the revisions. A report without them proves nothing.
    pub(super) fn other_sources(&self, role: DeliveryRevisionRole) -> bool {
        let Some(Holder { value, .. }) = self.revision_holder(role) else {
            return false;
        };
        let holder = match role {
            DeliveryRevisionRole::Available => value.get("comparedTo").unwrap_or(&Value::Null),
            _ => value,
        };
        let reported = Source::all(holder);
        reported.iter().any(|source| !source.repo().is_empty())
            && !reported
                .iter()
                .map(Source::origin)
                .eq(self.configured().iter().map(Source::origin))
    }

    /// The revisions for `role`, only when every source has one.
    pub(super) fn every_revision(&self, role: DeliveryRevisionRole) -> Option<Vec<&'a str>> {
        self.of_every_source(self.slots(role))
    }

    pub(super) fn of_every_source(&self, slots: Vec<Option<&'a str>>) -> Option<Vec<&'a str>> {
        slots
            .into_iter()
            .collect::<Option<Vec<_>>>()
            .filter(|revisions| revisions.len() == self.configured().len().max(1))
    }

    /// The revisions the controller reports for `role`, without an index when they are not of the
    /// sources in the spec.
    pub(in crate::commands::delivery) fn role(
        &self,
        role: DeliveryRevisionRole,
    ) -> Vec<DeliveryRevision> {
        let Some(holder) = self.revision_holder(role) else {
            return Vec::new();
        };
        let field = match holder.index {
            Some(index) => format!("{}[{index}]", holder.field),
            None => holder.field.to_string(),
        };
        let listed = !items(holder.value, "/revisions").is_empty();
        let slots = slots(holder.value);
        // An older report can be of the sources of an earlier spec.
        let current = slots.len() == self.configured().len() && !self.other_sources(role);
        slots
            .into_iter()
            .enumerate()
            .filter_map(|(index, revision)| {
                let field = if listed {
                    format!("{field}.revisions[{index}]")
                } else {
                    format!("{field}.revision")
                };
                Some(DeliveryRevision {
                    role,
                    value: revision?.to_string(),
                    source_index: current.then_some(index),
                    evidence: self.reported(&field, holder.recorded_at),
                })
            })
            .collect()
    }

    /// The spec changed after the comparison that `status.sync` and `status.resources` report, by
    /// the same fields that make Argo CD compare again. Argo CD writes the spec it compared to
    /// `comparedTo`: every source with its rendering options, the destination and the ignored
    /// differences. A field missing from the report proves nothing.
    pub(super) fn compared_to_older_spec(&self) -> bool {
        *self.older.get_or_init(|| {
            let Some(compared) = at(self.data(), "/status/sync/comparedTo") else {
                return false;
            };
            let spec = self.data().get("spec").unwrap_or(&Value::Null);
            let differs = |field: &str| {
                compared.get(field).is_some_and(|compared| {
                    !same_as_written(compared, spec.get(field).unwrap_or(&Value::Null))
                })
            };
            (compared.get("source").is_some() || compared.get("sources").is_some())
                && !same_sources(compared, spec)
                || differs("destination")
                || differs("ignoreDifferences")
        })
    }

    /// Workloads in `status.resources`, by name: Argo CD reports no UIDs. Empty when the list is
    /// for an earlier spec, whose destination can be another cluster.
    pub(super) fn managed_workloads(&self) -> Vec<DeliveryObjectRef> {
        if self.compared_to_older_spec() {
            return Vec::new();
        }
        items(self.data(), "/status/resources")
            .iter()
            .filter(|resource| resource.get("hook").and_then(Value::as_bool) != Some(true))
            .filter(|resource| {
                matches!(
                    (
                        text(resource, "/group").unwrap_or(""),
                        text(resource, "/kind").unwrap_or("")
                    ),
                    ("", "Pod")
                        | (
                            "apps",
                            "Deployment" | "StatefulSet" | "DaemonSet" | "ReplicaSet"
                        )
                )
            })
            .filter_map(|resource| self.resource_ref(resource))
            .collect()
    }

    /// A reference to an entry of `status.resources` or of a sync result.
    pub(super) fn resource_ref(&self, resource: &Value) -> Option<DeliveryObjectRef> {
        let version = text(resource, "/version");
        Some(DeliveryObjectRef {
            cluster: self.object.cluster.clone(),
            api_version: match (text(resource, "/group"), version) {
                (Some(group), Some(version)) => Some(format!("{group}/{version}")),
                (None, version) => version.map(str::to_string),
                (Some(_), None) => None,
            },
            kind: text(resource, "/kind")?.to_string(),
            namespace: text(resource, "/namespace").map(str::to_string),
            name: text(resource, "/name")?.to_string(),
            uid: None,
        })
    }

    /// The `status.resources` entry with the identity of `other`, a resource in the same form.
    pub(super) fn managed_entry(&self, other: &Value) -> Option<(usize, &'a Value)> {
        items(self.data(), "/status/resources")
            .iter()
            .enumerate()
            .find(|(_, resource)| {
                ["/group", "/kind", "/namespace", "/name"]
                    .iter()
                    .all(|key| text(resource, key) == text(other, key))
            })
    }

    /// The `status.resources` entry for a live object, by name.
    pub(super) fn managed_object(&self, managed: &DeliveryObjectRef) -> Option<(usize, &'a Value)> {
        let group = managed
            .api_version
            .as_deref()
            .and_then(|version| version.split_once('/'))
            .map_or("", |(group, _)| group);
        let wanted = serde_json::json!({
            "group": group,
            "kind": managed.kind,
            "namespace": managed.namespace,
            "name": managed.name,
        });
        self.managed_entry(&wanted)
    }

    pub(super) fn confirms(&self, managed: &DeliveryObjectRef) -> DeliveryClaimConfirmation {
        // A same-named object here says nothing about one in another cluster.
        // Nor does a list made for an earlier destination or source.
        if self.destination().state != DeliveryDestinationState::SameCluster
            || self.compared_to_older_spec()
        {
            return DeliveryClaimConfirmation::Unknown;
        }
        if self.managed_object(managed).is_some() {
            DeliveryClaimConfirmation::Confirmed
        } else if matches!(
            self.text("/status/sync/status"),
            Some("Synced" | "OutOfSync")
        ) {
            DeliveryClaimConfirmation::NotReported
        } else {
            // Without a finished comparison the resource list is empty or out of date.
            DeliveryClaimConfirmation::Unknown
        }
    }

    pub(super) fn managed_by(&self) -> Vec<DeliveryClaim> {
        claims(&self.object, &self.app.metadata)
    }
}

/// The object that holds the revisions for a role.
struct Holder<'a> {
    value: &'a Value,
    /// Its field, or the list it is in.
    field: &'static str,
    /// Its position in that list.
    index: Option<usize>,
    recorded_at: Option<&'a str>,
}

/// The revision of each source in `parent`, by position. A blank one is `None`.
fn slots(parent: &Value) -> Vec<Option<&str>> {
    let several = items(parent, "/revisions");
    if several.is_empty() {
        return text(parent, "/revision").map(Some).into_iter().collect();
    }
    several.iter().map(|revision| text(revision, "")).collect()
}

/// Whether `ApplicationSpec.GetSources` gives the same sources, with every rendering option.
fn same_sources(left: &Value, right: &Value) -> bool {
    let (left, right) = (effective_sources(left), effective_sources(right));
    left.len() == right.len()
        && left
            .iter()
            .zip(right.iter())
            .all(|(left, right)| same_as_written(left, right))
}

fn effective_sources(spec: &Value) -> Cow<'_, [Value]> {
    if let Some(hydrator) = spec.get("sourceHydrator").filter(|value| value.is_object()) {
        let repo =
            text(hydrator, "/syncSource/repoURL").or_else(|| text(hydrator, "/drySource/repoURL"));
        return Cow::Owned(vec![json!({
            "repoURL": repo,
            "path": at(hydrator, "/syncSource/path"),
            "targetRevision": at(hydrator, "/syncSource/targetBranch"),
        })]);
    }
    let several = items(spec, "/sources");
    Cow::Borrowed(if several.is_empty() {
        spec.get("source").map_or(&[], std::slice::from_ref)
    } else {
        several
    })
}

/// Fields whose content is a person's own, where an empty value differs from none.
const FREE_FORM: &[&str] = &[
    "valuesObject",
    "commonLabels",
    "commonAnnotations",
    "map",
    "string",
];

/// Whether Argo CD leaves the field out when it writes a spec back, because it holds Go's zero
/// value. `helm: {}` and no `helm` are the same configuration.
fn omitted(key: &str, value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => true,
        Value::String(text) => text.is_empty() && key != "string",
        Value::Array(items) => items.is_empty(),
        Value::Object(fields) if FREE_FORM.contains(&key) => fields.is_empty(),
        Value::Object(fields) => fields.iter().all(|(key, value)| omitted(key, value)),
        _ => false,
    }
}

/// Whether two values are the same after Argo CD wrote them back, without the fields it omits.
fn same_as_written(left: &Value, right: &Value) -> bool {
    // The usual case, and much cheaper to see.
    left == right || same_without_omitted(left, right)
}

/// For two values that differ as they are.
fn same_without_omitted(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Object(left), Value::Object(right)) => {
            let kept = |fields: &Map<String, Value>| {
                fields
                    .iter()
                    .filter(|(key, value)| !omitted(key, value))
                    .count()
            };
            left.iter()
                .filter(|(key, value)| !omitted(key, value))
                .all(|(key, value)| {
                    right.get(key).is_some_and(|other| {
                        if FREE_FORM.contains(&key.as_str()) {
                            value == other
                        } else {
                            !omitted(key, other) && same_as_written(value, other)
                        }
                    })
                })
                && kept(left) == kept(right)
        }
        (Value::Array(left), Value::Array(right)) => {
            left.len() == right.len()
                && left
                    .iter()
                    .zip(right)
                    .all(|(left, right)| same_as_written(left, right))
        }
        _ => false,
    }
}

/// The controller owner reference to an `ApplicationSet`, with its position.
pub(in crate::commands::delivery) fn application_set_owner(
    metadata: &ObjectMeta,
) -> Option<(usize, &OwnerReference)> {
    metadata
        .owner_references
        .iter()
        .flatten()
        .enumerate()
        .find(|(_, owner)| owner.controller == Some(true))
        .filter(|(_, owner)| {
            owner.kind == "ApplicationSet" && owner.api_version.starts_with("argoproj.io/")
        })
}

/// Unconfirmed claims on an Application or `ApplicationSet`, its `ApplicationSet` owner first.
pub(super) fn claims(object: &DeliveryObjectRef, metadata: &ObjectMeta) -> Vec<DeliveryClaim> {
    let claim = |provider, kind: &str, name, namespace, evidence| DeliveryClaim {
        provider,
        kind: kind.to_string(),
        name,
        namespace,
        evidence,
        confirmation: DeliveryClaimConfirmation::Unknown,
    };
    let owner = application_set_owner(metadata).map(|(index, owner)| {
        claim(
            DeliveryProvider::Argo,
            "ApplicationSet",
            owner.name.clone(),
            object.namespace.clone(),
            evidence(
                DeliveryBasis::LiveObservation,
                object,
                &format!("metadata.ownerReferences[{index}]"),
            ),
        )
    });
    let declared = git_ops_claims(metadata, "argoproj.io", &object.kind)
        .claims
        .into_iter()
        .map(|found| {
            let evidence = evidence(DeliveryBasis::Declared, object, &found.field());
            claim(
                match found.provider {
                    "argo" => DeliveryProvider::Argo,
                    _ => DeliveryProvider::Flux,
                },
                found.kind,
                found.name,
                found.namespace,
                evidence,
            )
        });
    owner.into_iter().chain(declared).collect()
}

pub(in crate::commands::delivery) fn object_ref(
    cluster: &str,
    kind: &str,
    object: &DynamicObject,
) -> DeliveryObjectRef {
    DeliveryObjectRef {
        cluster: cluster.to_string(),
        // Items of a list carry no type of their own.
        api_version: Some(object.types.as_ref().map_or_else(
            || "argoproj.io/v1alpha1".to_string(),
            |types| types.api_version.clone(),
        )),
        kind: kind.to_string(),
        namespace: object.metadata.namespace.clone(),
        name: object.metadata.name.clone().unwrap_or_default(),
        uid: object.metadata.uid.clone(),
    }
}

/// The result of the first hook or resource that failed in the latest sync, by phase, then wave,
/// then the order Argo CD reported.
pub(super) struct FailedResult<'a> {
    pub(super) index: usize,
    pub(super) result: &'a Value,
    pub(super) phase: &'a str,
    /// Position in `status.resources` and the wave it reports.
    pub(super) wave: Option<(usize, i64)>,
}

pub(super) fn first_failure<'a>(report: &Report<'a>) -> Option<FailedResult<'a>> {
    items(report.data(), "/status/operationState/syncResult/resources")
        .iter()
        .enumerate()
        .filter(|(_, result)| {
            matches!(text(result, "/hookPhase"), Some("Failed" | "Error"))
                || text(result, "/status") == Some("SyncFailed")
        })
        .map(|(index, result)| FailedResult {
            index,
            result,
            phase: text(result, "/syncPhase")
                .or_else(|| text(result, "/hookType"))
                .unwrap_or("Sync"),
            // Argo CD leaves wave 0 out of the resource it reports.
            wave: report.managed_entry(result).map(|(position, resource)| {
                let wave = resource.get("syncWave").and_then(Value::as_i64);
                (position, wave.unwrap_or(0))
            }),
        })
        .min_by_key(|failure| {
            let phase = match failure.phase {
                "PreSync" => 0,
                "PostSync" => 2,
                "SyncFail" => 3,
                _ => 1,
            };
            (
                phase,
                failure.wave.map_or(0, |(_, wave)| wave),
                failure.index,
            )
        })
}
