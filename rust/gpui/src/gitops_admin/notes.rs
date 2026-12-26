//! The quiet lines below a row: project access, ResourceSet inputs and outputs, and times. They are
//! not part of the row's accessible name. Texts match `admin-rows.ts` and `flux-rows.ts`.

use super::model::{count, object_label};
use kubecove_lib::models::{
    ArgoAdminProject, ArgoProjectRole, FluxInstanceSummary, FluxReconciliationLatency,
    FluxResourceSetSummary,
};

const MAX_LINES: usize = 5;

/// At most five lines, and how many are left out.
fn listed(lines: impl ExactSizeIterator<Item = String>, noun: &str) -> Vec<String> {
    let more = lines.len().saturating_sub(MAX_LINES);
    lines
        .take(MAX_LINES)
        .chain((more > 0).then(|| count(more, &format!("more {noun}"))))
        .collect()
}

/// `p, proj:shop:deployer, applications, sync, shop/*, allow` reads `sync applications shop/*`.
fn policy(line: &str) -> String {
    let mut fields = line.split(',').map(str::trim).skip(2);
    let mut next = || fields.next().unwrap_or_default();
    let (resource, action, object, effect) = (next(), next(), next(), next());
    if resource.is_empty() || action.is_empty() {
        return line.to_owned();
    }
    let not = if effect == "deny" { "not " } else { "" };
    let object = if object.is_empty() {
        String::new()
    } else {
        format!(" {object}")
    };
    format!("{not}{action} {resource}{object}")
}

fn role(role: &ArgoProjectRole) -> String {
    let policies: Vec<_> = role.policies.iter().map(|line| policy(line)).collect();
    let policies = if policies.is_empty() {
        "no policy".to_owned()
    } else {
        policies.join(", ")
    };
    let mut text = format!("Role {}: {policies}", role.name);
    if !role.groups.is_empty() {
        text += &format!(" · groups {}", role.groups.join(", "));
    }
    if role.tokens > 0 {
        text += &format!(" · {}", count(role.tokens, "token"));
    }
    text
}

pub(super) fn project(entry: &ArgoAdminProject) -> Vec<String> {
    let reporting = entry.orphans.reporting;
    let description = entry.description.clone().filter(|text| !text.is_empty());
    let hidden = entry.dependents.hidden.as_ref();
    description
        .into_iter()
        .chain(listed(entry.roles.iter().map(role), "role"))
        .chain((reporting > 0).then(|| {
            format!(
                "{} with orphaned resources",
                count(reporting, "Application")
            )
        }))
        .chain(hidden.map(|hidden| hidden.message.clone()))
        .collect()
}

pub(super) fn latency(
    entry: &FluxReconciliationLatency,
    time: &impl Fn(&str) -> String,
) -> Vec<String> {
    vec![entry.last_reconciled_at.as_deref().map_or_else(
        || "No finished reconciliation reported".to_owned(),
        |at| format!("Last finished {}", time(at)),
    )]
}

/// What an object that is not ready says about itself.
fn not_ready(ready: Option<bool>, message: Option<&String>) -> Option<String> {
    message.filter(|_| ready != Some(true)).cloned()
}

pub(super) fn instance(entry: &FluxInstanceSummary) -> Vec<String> {
    let sync = entry.sync.as_ref().map(|sync| format!("Syncs from {sync}"));
    not_ready(entry.ready, entry.message.as_ref())
        .into_iter()
        .chain(sync)
        .collect()
}

pub(super) fn resource_set(entry: &FluxResourceSetSummary) -> Vec<String> {
    let inline = entry.inline_inputs;
    let providers = entry.input_providers.iter();
    let generated = entry.generated.iter();
    not_ready(entry.ready, entry.message.as_ref())
        .into_iter()
        .chain((inline > 0).then(|| count(inline, "inline input")))
        .chain(listed(
            providers.map(|object| format!("Reads inputs from {}", object_label(object))),
            "input provider",
        ))
        .chain(listed(
            generated.map(|object| format!("Generates {}", object_label(object))),
            "generated object",
        ))
        .collect()
}
