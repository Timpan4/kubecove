//! The findings and certificates of the Fleet page: one row per object, what a list leaves out, and
//! the detail a row opens.

use super::model::{Slot, coverage, missing, plural};
use crate::ui::Tone;
use kubecove_lib::commands::builtin_kinds::builtin_kind;
use kubecove_lib::models::{
    DeliveryObjectRef, FleetArea, FleetCertificate, FleetCertificateSource, FleetCertificateState,
    FleetContextReport, FleetCoverageState, FleetOwner, FleetSeverity, ResourceFields,
    ResourceSummary,
};

pub(super) fn object_name(kind: &str, namespace: Option<&str>, name: &str) -> String {
    match namespace {
        Some(namespace) => format!("{kind} {namespace}/{name}"),
        None => format!("{kind} {name}"),
    }
}

fn owner_text(owner: &FleetOwner) -> String {
    object_name(&owner.kind, owner.namespace.as_deref(), &owner.name)
}

/// `Deployment payments/api on production`.
pub(super) fn object_title(object: &DeliveryObjectRef) -> String {
    let name = object_name(&object.kind, object.namespace.as_deref(), &object.name);
    format!("{name} on {}", object.cluster)
}

/// One object of a list. `state` and `details` follow the object in the accessible name.
pub(super) struct Row<'a> {
    pub id: String,
    pub object: &'a DeliveryObjectRef,
    pub tone: Tone,
    pub state: &'static str,
    pub details: Vec<String>,
}

impl Row<'_> {
    pub(super) fn label(&self) -> String {
        let mut label = format!("Open {} · {}", object_title(self.object), self.state);
        for detail in &self.details {
            label += " · ";
            label += detail;
        }
        label
    }
}

/// The first `limit` findings: critical first, then in the order of the contexts.
pub(super) fn finding_rows<'a>(reports: &[&'a FleetContextReport], limit: usize) -> Vec<Row<'a>> {
    let mut findings: Vec<_> = reports
        .iter()
        .flat_map(|report| {
            let rows = report.findings.iter().enumerate();
            rows.map(move |(index, finding)| (report.cluster.as_str(), index, finding))
        })
        .collect();
    findings.sort_by_key(|(.., finding)| finding.severity);
    findings.truncate(limit);
    findings
        .into_iter()
        .map(|(cluster, index, finding)| {
            let (tone, state) = match finding.severity {
                FleetSeverity::Critical => (Tone::Error, "Critical"),
                FleetSeverity::Warning => (Tone::Warning, "Warning"),
            };
            let mut details = vec![finding.message.clone()];
            details.extend(finding.owner.as_ref().map(owner_text));
            Row {
                id: format!("fleet-finding:{cluster}:{index}"),
                object: &finding.object,
                tone,
                state,
                details,
            }
        })
        .collect()
}

fn end_text(certificate: &FleetCertificate) -> Option<String> {
    let days = certificate.days_left?;
    let count = plural(days.unsigned_abs() as usize, "day");
    Some(match days {
        ..0 => format!("Ended {count} ago"),
        0 if certificate.state == FleetCertificateState::Expired => "Ended today".into(),
        0 => "Ends today".into(),
        _ => format!("Ends in {count}"),
    })
}

/// The first `limit` certificates: soonest end first, and those without a date last.
pub(super) fn certificate_rows<'a>(
    reports: &[&'a FleetContextReport],
    limit: usize,
) -> Vec<Row<'a>> {
    let mut certificates: Vec<_> = reports
        .iter()
        .flat_map(|report| {
            let rows = report.certificates.iter().enumerate();
            rows.map(move |(index, certificate)| (report.cluster.as_str(), index, certificate))
        })
        .collect();
    certificates.sort_by_key(|(.., certificate)| certificate.days_left.unwrap_or(i64::MAX));
    certificates.truncate(limit);
    certificates
        .into_iter()
        .map(|(cluster, index, certificate)| {
            let (tone, state) = match certificate.state {
                FleetCertificateState::Valid => (Tone::Success, "Valid"),
                FleetCertificateState::Expiring => (Tone::Warning, "Expiring"),
                FleetCertificateState::Expired => (Tone::Error, "Expired"),
                FleetCertificateState::Unreadable => (Tone::Neutral, "No readable date"),
            };
            let source = match certificate.source {
                FleetCertificateSource::CertManager => "cert-manager",
                FleetCertificateSource::CaBundle => "CA bundle",
                FleetCertificateSource::TlsSecret => "TLS Secret",
            };
            let mut details = Vec::with_capacity(4);
            details.extend(end_text(certificate));
            details.push(source.into());
            details.extend(certificate.entry.clone());
            details.extend(certificate.owner.as_ref().map(owner_text));
            Row {
                id: format!("fleet-certificate:{cluster}:{index}"),
                object: &certificate.object,
                tone,
                state,
                details,
            }
        })
        .collect()
}

pub(super) const FINDING_AREAS: &[FleetArea] = &[
    FleetArea::Workloads,
    FleetArea::Nodes,
    FleetArea::Certificates,
    FleetArea::CaBundles,
    FleetArea::TlsSecrets,
];
pub(super) const CERTIFICATE_AREAS: &[FleetArea] = &[
    FleetArea::Certificates,
    FleetArea::CaBundles,
    FleetArea::TlsSecrets,
];

/// `start` ends with what separates it from the names.
fn note<'a>(start: &str, contexts: impl Iterator<Item = &'a str>) -> Option<String> {
    let contexts: Vec<_> = contexts.collect();
    (!contexts.is_empty()).then(|| format!("{start}{}.", contexts.join(", ")))
}

/// What a list of `areas` cannot say. An empty list with a note is no clean result.
pub(super) fn missing_notes(
    slots: &[&Slot<FleetContextReport>],
    areas: &[FleetArea],
) -> Vec<String> {
    let reading = slots.iter().filter(|slot| slot.pending());
    let incomplete = slots.iter().filter(|slot| {
        slot.failure().is_some()
            || slot.report().is_some_and(|report| {
                let mut entries = report.coverage.iter();
                entries.any(|entry| areas.contains(&entry.area) && missing(entry.state))
            })
    });
    [
        note("Still reading ", reading.map(|slot| slot.context.as_str())),
        note(
            "Not read completely: ",
            incomplete.map(|slot| slot.context.as_str()),
        ),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// Which certificates were not looked for, and why.
pub(super) fn certificate_notes(
    slots: &[&Slot<FleetContextReport>],
    reading_tls: impl Fn(&Slot<FleetContextReport>) -> bool,
) -> Vec<String> {
    let settled: Vec<_> = slots.iter().filter(|slot| !reading_tls(slot)).collect();
    let having = |area, state| {
        settled.iter().filter_map(move |slot| {
            let entry = coverage(&slot.report()?.coverage, area)?;
            (entry.state == state).then_some(slot.context.as_str())
        })
    };
    let mut notes = missing_notes(slots, CERTIFICATE_AREAS);
    notes.extend(note(
        "cert-manager is not installed: ",
        having(FleetArea::Certificates, FleetCoverageState::NotInstalled),
    ));
    notes.extend(note(
        "TLS Secrets not read: ",
        having(FleetArea::TlsSecrets, FleetCoverageState::NotRequested),
    ));
    notes
}

/// The resource name of a kind, by the rule Kubernetes uses for its own kinds.
fn plural_of(kind: &str) -> String {
    let name = kind.to_lowercase();
    if name == "endpoints" {
        name
    } else if name.ends_with('s') {
        name + "es"
    } else if let Some(stem) = name.strip_suffix('y') {
        format!("{stem}ies")
    } else {
        name + "s"
    }
}

/// The detail to open for an object of a report, in the context it was read from.
pub(super) fn object_resource(object: &DeliveryObjectRef) -> ResourceSummary {
    let version = object.api_version.as_deref();
    // A custom resource can have the name of a built-in kind, and a built-in kind can be reported
    // through a version its typed read does not use.
    let builtin = builtin_kind(&object.kind).filter(|known| {
        known.table && version.is_none_or(|version| version == known.api_version())
    });
    let dynamic = version
        .filter(|_| builtin.is_none())
        .map(|version| version.split_once('/').unwrap_or(("", version)));
    ResourceSummary::from(ResourceFields {
        kind: object.kind.clone(),
        cluster: object.cluster.clone(),
        name: object.name.clone(),
        namespace: object.namespace.clone(),
        age: String::new(),
        api_version: object
            .api_version
            .clone()
            .or_else(|| builtin.map(|known| known.api_version())),
        group: dynamic.map(|(group, _)| group.to_owned()),
        version: dynamic.map(|(_, version)| version.to_owned()),
        plural: dynamic.map(|_| plural_of(&object.kind)),
        namespaced: dynamic.map(|_| object.namespace.is_some()),
        dynamic: dynamic.map(|_| true),
        health: Default::default(),
        health_assessment: Default::default(),
        created_at: None,
        status: None,
        ready: None,
        restarts: None,
        owner_ref: None,
        uid: object.uid.clone(),
        controller_owner: None,
        argo_app: None,
        helm_release: None,
        git_ops_ownership_partial: false,
        git_ops_owner: None,
        printer: None,
    })
}
