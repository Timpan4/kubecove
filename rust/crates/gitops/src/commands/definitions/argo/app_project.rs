//! A new or changed `AppProject`: the Applications it governs, under the old and the new rules.
use super::super::live::Reader;
use super::super::{Reach, Subject, plan_ref, target, warning};
use super::application::{denied_by, named};
use super::project::{Destination, Verdict, permits, serves};
use super::{applications, delivered, spec};
use crate::commands::delivery::argo::report::{same_as_written, text};
use crate::models::{AppError, DefinitionEffect, DefinitionRelation, DefinitionTarget};
use kube::api::DynamicObject;
use kubecove_kube::commands::helpers::resource_json_value;
use serde_json::{Value, json};

pub(super) async fn change(
    reader: &Reader,
    subject: &Subject,
    reach: &mut Reach,
) -> Result<(), AppError> {
    let reference = &subject.draft.reference;
    let new = resource_json_value(&subject.draft.object)?;
    let old = subject.live.as_ref().map(resource_json_value).transpose()?;
    let found = applications(
        reader,
        reference.namespace.as_deref(),
        "Applications in other namespaces",
        reference,
        reach,
    )
    .await?;
    let windows = old.as_ref().is_some_and(|old| {
        let of = |project: &Value| {
            project
                .pointer("/spec/syncWindows")
                .cloned()
                .unwrap_or(Value::Null)
        };
        !same_as_written(
            &json!({ "windows": of(old) }),
            &json!({ "windows": of(&new) }),
        )
    });
    for application in &found.items {
        if !uses(&new, old.as_ref(), application) {
            continue;
        }
        let Consequence {
            effect,
            reason,
            blocks,
        } = consequence(old.as_ref(), &new, windows, application);
        if blocks && let Some(reason) = &reason {
            reach
                .issues
                .push(warning(&plan_ref(application), "", format!("{reason}.")));
        }
        reach.pinned.push(json!([
            application.metadata.uid,
            spec(application),
            delivered(application)
        ]));
        reach.targets.push(DefinitionTarget {
            uid: application.metadata.uid.clone(),
            destination: Some(Destination::of(spec(application)).label()),
            reason,
            ..target(effect, DefinitionRelation::Consumer, plan_ref(application))
        });
    }
    Ok(())
}

/// Applications that name the project from a namespace that it serves, before or after.
fn uses(new: &Value, old: Option<&Value>, application: &DynamicObject) -> bool {
    let namespace = application
        .metadata
        .namespace
        .as_deref()
        .unwrap_or_default();
    let project = text(spec(application), "/project").unwrap_or("default");
    text(new, "/metadata/name") == Some(project)
        && (serves(new, namespace) || old.is_some_and(|old| serves(old, namespace)))
}

struct Consequence {
    effect: DefinitionEffect,
    reason: Option<String>,
    /// The change stops syncs that work now.
    blocks: bool,
}

fn consequence(
    old: Option<&Value>,
    new: &Value,
    windows: bool,
    application: &DynamicObject,
) -> Consequence {
    use DefinitionEffect::{Changed, Unchanged, Unknown};
    let namespace = application
        .metadata
        .namespace
        .as_deref()
        .unwrap_or_default();
    let verdict = |project| permits(project, spec(application), namespace);
    let before = old.map(verdict);
    let objects = delivered(application).unwrap_or_default();
    let known = old.map_or_else(Vec::new, |old| denied_by(old, &objects));
    let mut newly = denied_by(new, &objects);
    newly.retain(|object| !known.contains(object));
    let (effect, reason, blocks) = match (before, verdict(new)) {
        (Some(Verdict::Denied(_)), Verdict::Denied(why)) => (
            Unchanged,
            Some(format!("Still blocked: {}", bare(&why))),
            false,
        ),
        (_, Verdict::Denied(why)) => (
            Changed,
            Some(format!("Blocked from syncing: {}", bare(&why))),
            true,
        ),
        (_, Verdict::Unknown(why)) => (Unknown, Some(bare(&why).to_owned()), false),
        (_, Verdict::Allowed) if !newly.is_empty() => {
            let objects = named(&newly);
            let reason =
                format!("Blocked from syncing objects that are no longer allowed: {objects}");
            (Changed, Some(reason), true)
        }
        (Some(Verdict::Denied(_)) | None, Verdict::Allowed) => (
            Changed,
            Some("The project allows it after the change".into()),
            false,
        ),
        (_, Verdict::Allowed) if windows => {
            (Changed, Some("The sync windows change".into()), false)
        }
        (_, Verdict::Allowed) => (Unchanged, None, false),
    };
    Consequence {
        effect,
        reason,
        blocks,
    }
}

/// Reasons stand in the middle of a line, without a full stop.
fn bare(sentence: &str) -> &str {
    sentence.trim_end_matches('.')
}
