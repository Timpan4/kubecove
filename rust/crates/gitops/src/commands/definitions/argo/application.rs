//! A new or changed Application: its project rules, namespace, destination and sources.
use super::super::live::{Reader, unread};
use super::super::{Reach, Subject, error_at, fact, target, title, warning};
use super::project::{Destination, permits_object};
use super::projects::{Found, Projects};
use super::{delivered, spec};
use crate::commands::delivery::argo::report::{items, same_as_written, text};
use crate::commands::delivery::argo::source::{Source, repository};
use crate::models::{
    AppError, DefinitionBasis, DefinitionDifference, DefinitionEffect, DefinitionIssue,
    DefinitionPartial, DefinitionPartialKind, DefinitionRelation, DefinitionTarget, PlanObjectRef,
};
use k8s_openapi::api::core::v1::Namespace;
use kube::Api;
use serde_json::Value;

/// Denied objects named in one warning.
const MAX_NAMED: usize = 5;

pub(super) async fn change(
    reader: &Reader,
    subject: &Subject,
    projects: &Projects,
    reach: &mut Reach,
) -> Result<(), AppError> {
    let reference = &subject.draft.reference;
    let new = spec(&subject.draft.object);
    let old = subject.live.as_ref().map(spec);
    let found = invalid(reference, new);
    let valid = found.is_empty();
    reach.issues.extend(found);
    if !valid {
        return Ok(());
    }
    let namespace = reference.namespace.as_deref().unwrap_or_default();
    reach
        .issues
        .extend(projects.check(reference, new, namespace));
    denied_objects(subject, projects, reach);
    missing_namespace(reader, reference, new, reach).await?;

    let wanted = Destination::of(new);
    let before = old.map(Destination::of);
    let moved = before.as_ref().filter(|before| {
        (before.server, before.name, before.namespace)
            != (wanted.server, wanted.name, wanted.namespace)
    });
    reach.described.push(DefinitionTarget {
        destination: Some(before.as_ref().unwrap_or(&wanted).label()),
        new_destination: moved.map(|_| wanted.label()),
        reason: moved.map(|before| left_behind(before, &wanted)),
        ..target(
            DefinitionEffect::Unknown,
            DefinitionRelation::Definition,
            reference.clone(),
        )
    });

    let sources = Source::all(new);
    for source in &sources {
        reach.inputs.push(fact(&source.field(), describe(source)));
    }
    let same_content = old.is_some_and(|old| {
        moved.is_none()
            && ["source", "sources", "sourceHydrator"].iter().all(|field| {
                same_as_written(
                    old.get(field).unwrap_or(&Value::Null),
                    new.get(field).unwrap_or(&Value::Null),
                )
            })
    });
    if !same_content {
        reach.partial.push(DefinitionPartial {
            kind: DefinitionPartialKind::NeedsServer,
            message: format!(
                "Argo CD renders the content of {}. The objects it would add, change or prune are not compared.",
                title(reference)
            ),
            object: Some(reference.clone()),
        });
        reach.partial.extend(unrenderable(reference, new, &sources));
    }
    if let Some(live) = &subject.live
        && text(&live.data, "/status/sync/status") == Some("OutOfSync")
    {
        reach.differences.push(DefinitionDifference {
            basis: DefinitionBasis::ControllerReported,
            object: reference.clone(),
            before_yaml: None,
            after_yaml: None,
            withheld_reason: Some(
                "Argo CD already reports this Application as OutOfSync, before this change.".into(),
            ),
        });
    }
    let automated = new.pointer("/syncPolicy/automated").filter(|automated| {
        automated.is_object() && automated.get("enabled") != Some(&false.into())
    });
    reach.steps.push(match automated {
        Some(automated) if automated.get("prune") == Some(&true.into()) => format!(
            "Argo CD syncs {} by itself after the change, and prunes.",
            title(reference)
        ),
        Some(_) => format!(
            "Argo CD syncs {} by itself after the change.",
            title(reference)
        ),
        None => format!("Sync {} to deliver the change.", title(reference)),
    });
    Ok(())
}

/// What `ValidatePermissions` and the CRD ask of every Application.
pub(super) fn invalid(object: &PlanObjectRef, spec: &Value) -> Vec<DefinitionIssue> {
    let mut issues = Vec::new();
    let mut add = |field: &str, message: &str| {
        issues.push(error_at(object, field, message.to_owned()));
    };
    if text(spec, "/project").is_none() {
        add("spec.project", "Name an AppProject.");
    }
    match (
        text(spec, "/destination/server"),
        text(spec, "/destination/name"),
    ) {
        (None, None) => add(
            "spec.destination",
            "Set the server or the name of the cluster.",
        ),
        (Some(_), Some(_)) => add(
            "spec.destination",
            "Set the server or the name of the cluster, not both.",
        ),
        _ => {}
    }
    let sources = Source::all(spec);
    if sources.is_empty() {
        add("spec.source", "Set a source.");
    }
    for source in sources {
        let field = source.field();
        if source.repo().is_empty() {
            add(&format!("{field}.repoURL"), "Set a repository.");
        }
        if source.path().is_empty() && source.chart().is_empty() && !is_reference(spec, &field) {
            add(&field, "Set a path or a chart.");
        }
    }
    issues
}

/// A source that only gives other sources their values files.
fn is_reference(spec: &Value, field: &str) -> bool {
    items(spec, "/sources")
        .iter()
        .enumerate()
        .any(|(index, source)| {
            field == format!("spec.sources[{index}]") && text(source, "/ref").is_some()
        })
}

/// Objects it delivers now that its project, or a new one, does not allow.
fn denied_objects(subject: &Subject, projects: &Projects, reach: &mut Reach) {
    let new = spec(&subject.draft.object);
    let Some(live) = &subject.live else {
        return;
    };
    let name = text(new, "/project").unwrap_or("default");
    let namespace = live.metadata.namespace.as_deref().unwrap_or_default();
    let Found::One(project) = projects.find(name, namespace) else {
        return;
    };
    let objects = delivered(live).unwrap_or_default();
    let denied = denied_by(project, &objects);
    if !denied.is_empty() {
        reach.issues.push(warning(
            &subject.draft.reference,
            "spec.project",
            format!(
                "AppProject {name} does not allow objects it delivers now: {}.",
                named(&denied)
            ),
        ));
    }
}

pub(super) fn denied_by<'a>(
    project: &Value,
    objects: &'a [PlanObjectRef],
) -> Vec<&'a PlanObjectRef> {
    objects
        .iter()
        .filter(|object| {
            let group = object
                .api_version
                .split_once('/')
                .map_or("", |(group, _)| group);
            !permits_object(
                project,
                group,
                &object.kind,
                &object.name,
                object.namespace.is_some(),
            )
        })
        .collect()
}

pub(super) fn named(objects: &[&PlanObjectRef]) -> String {
    let mut names: Vec<String> = objects
        .iter()
        .take(MAX_NAMED)
        .map(|object| title(object))
        .collect();
    if objects.len() > MAX_NAMED {
        names.push(format!("{} more", objects.len() - MAX_NAMED));
    }
    names.join(", ")
}

/// Only the cluster that Argo CD runs in can be looked at here.
async fn missing_namespace(
    reader: &Reader,
    object: &PlanObjectRef,
    spec: &Value,
    reach: &mut Reach,
) -> Result<(), AppError> {
    let destination = Destination::of(spec);
    let creates = items(spec, "/syncPolicy/syncOptions")
        .iter()
        .any(|option| option == "CreateNamespace=true");
    if creates || !destination.local() || destination.namespace.is_empty() {
        return Ok(());
    }
    let namespace = destination.namespace;
    match Api::<Namespace>::all(reader.client.clone())
        .get_opt(namespace)
        .await
    {
        Ok(Some(_)) => {}
        Ok(None) => reach.issues.push(warning(
            object,
            "spec.destination.namespace",
            format!(
                "The namespace {namespace} does not exist. A sync fails unless the source creates it or the sync option CreateNamespace=true is set."
            ),
        )),
        Err(error) => reach.partial.push(unread(
            error.into(),
            &format!("The namespace {namespace}"),
            Some(object.clone()),
        )?),
    }
    Ok(())
}

fn left_behind(before: &Destination<'_>, after: &Destination<'_>) -> String {
    let same_cluster = before.server.is_some() && before.server == after.server
        || before.name.is_some() && before.name == after.name;
    if same_cluster {
        "What it delivered to the old namespace stays until a sync prunes it".into()
    } else {
        "What it delivered to the old cluster stays there, and Argo CD no longer tracks it".into()
    }
}

fn describe(source: &Source<'_>) -> String {
    let mut parts = vec![repository(source.repo())];
    if !source.path().is_empty() {
        parts.push(format!("path {}", source.path()));
    }
    if !source.chart().is_empty() {
        parts.push(format!("chart {}", source.chart()));
    }
    parts.push(match source.target() {
        "" => "default revision".into(),
        target => format!("revision {target}"),
    });
    parts.join(", ")
}

fn unrenderable(
    object: &PlanObjectRef,
    spec: &Value,
    sources: &[Source<'_>],
) -> Vec<DefinitionPartial> {
    let mut partial = Vec::new();
    let mut add = |kind, message: String| {
        partial.push(DefinitionPartial {
            kind,
            message,
            object: Some(object.clone()),
        });
    };
    let plugin = |value: &Value| value.get("plugin").is_some_and(Value::is_object);
    if spec.get("source").is_some_and(plugin) || items(spec, "/sources").iter().any(plugin) {
        add(
            DefinitionPartialKind::UnsupportedPlugin,
            "A config management plugin renders this source. KubeCove never runs plugins.".into(),
        );
    }
    for source in sources.iter().filter(|source| !source.chart().is_empty()) {
        if !is_exact(source.target()) {
            add(
                DefinitionPartialKind::UndeclaredChartInput,
                format!(
                    "The chart {} has no exact version, so Argo CD picks one when it renders.",
                    source.chart()
                ),
            );
        }
    }
    partial
}

/// `1.2.3`, with a pre-release or build part or not, and no range.
fn is_exact(version: &str) -> bool {
    let core = version
        .strip_prefix('v')
        .unwrap_or(version)
        .split(['-', '+'])
        .next()
        .unwrap_or_default();
    let parts: Vec<&str> = core.split('.').collect();
    parts.len() == 3
        && parts.iter().all(|part| {
            !part.is_empty() && part.chars().all(|character| character.is_ascii_digit())
        })
        && !version.contains([' ', ',', '|'])
}
