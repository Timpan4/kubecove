//! What the Fleet page says about one context and a Kubernetes version. Whether an API version is
//! served, whether its kind is installed, how many objects are stored and who used the version are
//! four facts, and none stands for another.

use super::model::{Fact, NOT_READ, complete, fact, plural};
use super::rows::object_name;
use kubecove_lib::models::{
    FleetApi, FleetApiChange, FleetApiEvidence, FleetApiEvidenceBasis, FleetApiReport,
    FleetApiServed,
};

pub(super) fn api_summary(report: &FleetApiReport) -> String {
    let target = &report.target_version;
    if !report.apis.is_empty() {
        let count = plural(report.apis.len(), "API version");
        return format!(
            "Kubernetes {target} changes {count} that this context serves or has evidence for."
        );
    }
    if complete(&report.coverage, report.gaps.len()) {
        format!("Nothing that Kubernetes {target} changes is served or has evidence here.")
    } else {
        format!("Nothing that Kubernetes {target} changes was found in what could be read.")
    }
}

fn minor(version: &str) -> Option<u32> {
    version.split('.').nth(1)?.parse().ok()
}

/// Removals after the bundled table are unknown, not absent.
pub(super) fn table_note(report: &FleetApiReport) -> Option<String> {
    let table = &report.table_version;
    (minor(&report.target_version)? > minor(table)?)
        .then(|| format!("The bundled table ends at {table}, so later removals are not listed."))
}

pub(super) fn api_facts(api: &FleetApi, target: &str) -> Vec<Fact> {
    let change = match api.change {
        FleetApiChange::Removed => "Removed",
        FleetApiChange::Deprecated => "Deprecated",
    };
    let served = match api.served {
        FleetApiServed::Served => "Served",
        FleetApiServed::NotServed => "Not served",
        FleetApiServed::Unknown => "Unknown",
    };
    let installed = match api.kind_installed {
        Some(true) => "Installed",
        Some(false) => "Not installed",
        None => "Unknown",
    };
    let read = if api.objects_complete { "" } else { " read" };
    let stored = api.stored_objects.map_or_else(
        || NOT_READ.to_owned(),
        |count| format!("{count}{read}, through any version"),
    );
    vec![
        fact(format!("In {target}"), change),
        fact(
            "Move to",
            api.replacement.as_deref().unwrap_or("No replacement named"),
        ),
        fact("API version", served),
        fact("Kind", installed),
        fact("Stored objects", stored),
    ]
}

pub(super) fn evidence_line(evidence: &FleetApiEvidence) -> String {
    let object = &evidence.object;
    let name = object_name(&object.kind, object.namespace.as_deref(), &object.name);
    match evidence.basis {
        FleetApiEvidenceBasis::LastApplied => {
            format!("{name}: last applied from a manifest with this version")
        }
        FleetApiEvidenceBasis::ManagedFields => {
            let mut line = format!("{name}: last written through this version");
            if let Some(manager) = &evidence.manager {
                line += &format!(" by {manager}");
            }
            if let Some(date) = evidence.recorded_at.as_deref() {
                line += &format!(", {}", date.get(..10).unwrap_or(date));
            }
            line
        }
    }
}

/// What the evidence list leaves out, or why it is empty.
pub(super) fn evidence_note(api: &FleetApi) -> Option<String> {
    let omitted = api.evidence_objects.saturating_sub(api.evidence.len());
    if omitted > 0 {
        let count = plural(omitted, "more object");
        let verb = if omitted == 1 { "is" } else { "are" };
        return Some(format!("{count} with evidence {verb} not listed."));
    }
    if !api.evidence.is_empty() {
        return None;
    }
    let read = api.objects_complete && api.stored_objects.is_some();
    Some(
        if read {
            "No evidence of use was found."
        } else {
            "No evidence of use was found in what could be read."
        }
        .into(),
    )
}
