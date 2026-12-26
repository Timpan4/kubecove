//! What a change or retirement of Flux definitions reaches. Nothing here writes or renders.
//!
//! `catalogue` reads the Flux objects of the context once, `links` finds what each one names, and
//! `impact` follows those links. `inputs` pins what a comparison rests on, `steps` orders the
//! reconciles, and `retire` with `delivered` tells what a deletion removes and keeps.
mod automation;
mod catalogue;
mod delivered;
mod impact;
mod inputs;
mod links;
mod lookups;
mod retire;
mod steps;
#[cfg(test)]
mod tests;
mod validate;

pub(super) use retire::retire;

use super::live::{Reader, unread};
use super::{Reach, Subject, error_at, fact, plan_ref, target, warning};
use crate::commands::controllers::flux_versions;
use crate::commands::flux::inventory;
use crate::models::{
    AppError, DefinitionEffect, DefinitionPartialKind, DefinitionRelation, DefinitionTarget,
    PlanObjectRef,
};
use catalogue::Catalogue;
use impact::Impact;
use inputs::Inputs;
use kube::api::DynamicObject;
use links::Role;
use lookups::Lookups;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// One Flux object, or an object that one names, in the context under review.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Key {
    kind: String,
    namespace: String,
    name: String,
}

impl Key {
    fn new(kind: &str, namespace: &str, name: &str) -> Self {
        Self {
            kind: kind.into(),
            namespace: namespace.into(),
            name: name.into(),
        }
    }

    fn of(object: &DynamicObject) -> Self {
        Self::from(&plan_ref(object))
    }

    fn title(&self) -> String {
        if self.namespace.is_empty() {
            format!("{} {}", self.kind, self.name)
        } else {
            format!("{} {}/{}", self.kind, self.namespace, self.name)
        }
    }
}

impl From<&PlanObjectRef> for Key {
    fn from(object: &PlanObjectRef) -> Self {
        Self::new(
            &object.kind,
            object.namespace.as_deref().unwrap_or_default(),
            &object.name,
        )
    }
}

/// A non-blank string at `pointer`.
fn text<'a>(value: &'a Value, pointer: &str) -> Option<&'a str> {
    value
        .pointer(pointer)?
        .as_str()
        .filter(|text| !text.trim().is_empty())
}

fn array<'a>(value: &'a Value, pointer: &str) -> &'a [Value] {
    value
        .pointer(pointer)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

/// Whether the switch at `pointer` is on.
fn set(object: &DynamicObject, pointer: &str) -> bool {
    object.data.pointer(pointer) == Some(&Value::Bool(true))
}

fn joined<T: AsRef<str>>(items: impl IntoIterator<Item = T>) -> String {
    let mut text = String::new();
    for item in items {
        if !text.is_empty() {
            text.push_str(", ");
        }
        text.push_str(item.as_ref());
    }
    text
}

fn is_workload(kind: &str) -> bool {
    matches!(kind, "Kustomization" | "HelmRelease")
}

/// Consumers, dependencies, inputs and steps of the drafts. Every definition has its live object
/// and its own dry run already.
pub(super) async fn change(reader: &Reader, subjects: &[Subject]) -> Result<Reach, AppError> {
    let starts: Vec<(Key, DefinitionEffect)> = subjects
        .iter()
        .map(|subject| {
            (
                Key::from(&subject.draft.reference),
                impact::effect(subject.live.as_ref(), &subject.draft.object),
            )
        })
        .collect();
    let own: Vec<Key> = starts.iter().map(|(key, _)| key.clone()).collect();
    let mut catalogue = Catalogue::read(reader, &own).await?;
    let earlier = impact::follow(&catalogue, &starts);
    catalogue.lay_over(subjects);
    let mut impact = impact::follow(&catalogue, &starts);
    impact.merge(earlier);

    // What Flux last reported about these is about their old definition.
    let stale: BTreeSet<Key> = starts
        .iter()
        .map(|(key, effect)| (key, *effect))
        .chain(
            impact
                .affected
                .iter()
                .filter(|(key, _)| !is_workload(&key.kind))
                .map(|(key, found)| (key, found.effect)),
        )
        .filter(|(_, effect)| *effect == DefinitionEffect::Changed)
        .map(|(key, _)| key.clone())
        .collect();
    let lookups = Lookups::read(reader, wanted(&catalogue, subjects, &impact)).await?;
    let mut reach = Reach::default();
    for subject in subjects {
        let object = &subject.draft.object;
        let reference = &subject.draft.reference;
        reach.issues.extend(validate::check(reference, object));
        reach.described.push(own_target(subject));
        moved(subject, &mut reach);
        automation::describe(&catalogue, object, &mut reach);
    }
    let inputs = Inputs {
        catalogue: &catalogue,
        lookups: &lookups,
        stale: &stale,
    };
    for subject in subjects {
        inputs.references(&subject.draft.reference, &subject.draft.object, &mut reach);
    }
    let mut renderers = BTreeSet::new();
    for (key, object) in compared(&catalogue, &starts, &impact) {
        renderers.insert(renderer(&key.kind));
        let subject = subjects
            .iter()
            .find(|subject| Key::from(&subject.draft.reference) == *key);
        inputs.workload(object, subject, &mut reach);
    }
    pin_renderers(reader, &renderers, &mut reach).await?;

    let everything: BTreeSet<Key> = own.iter().chain(impact.affected.keys()).cloned().collect();
    let ranks = match impact::ranks(&catalogue, &everything) {
        Ok(ranks) => ranks,
        Err(cycle) => {
            if let Some(subject) = subjects.first() {
                reach.issues.push(error_at(
                    &subject.draft.reference,
                    "spec.dependsOn",
                    format!("These wait for each other and never reconcile: {cycle}."),
                ));
            }
            BTreeMap::new()
        }
    };
    for described in &mut reach.described {
        described.rollout_group = ranks
            .get(&Key::from(&described.object))
            .map(|rank| format!("Step {rank}"));
    }
    reach.steps = steps::describe(&catalogue, &stale, &ranks);
    add_targets(&catalogue, impact, &ranks, &mut reach);
    reach.incomplete |= !catalogue.gaps.is_empty();
    reach.partial.extend(catalogue.gaps);
    Ok(reach)
}

/// The workloads whose content can change, drafts first.
fn compared<'a>(
    catalogue: &'a Catalogue,
    starts: &'a [(Key, DefinitionEffect)],
    impact: &'a Impact,
) -> Vec<(&'a Key, &'a DynamicObject)> {
    starts
        .iter()
        .map(|(key, effect)| (key, *effect))
        .chain(
            impact
                .affected
                .iter()
                .map(|(key, found)| (key, found.effect)),
        )
        .filter(|(key, effect)| *effect != DefinitionEffect::Unchanged && is_workload(&key.kind))
        .filter_map(|(key, _)| Some((key, catalogue.get(key)?)))
        .collect()
}

/// Every account, Secret and `ConfigMap` that the comparison needs.
fn wanted(catalogue: &Catalogue, subjects: &[Subject], impact: &Impact) -> BTreeSet<Key> {
    let mut wanted = BTreeSet::new();
    let mut add = |object: &DynamicObject, roles: &[Role]| {
        wanted.extend(
            links::of(object)
                .into_iter()
                .filter(|link| roles.contains(&link.role))
                .map(|link| link.target),
        );
    };
    let values = [Role::Values, Role::Substitution];
    for subject in subjects {
        let object = &subject.draft.object;
        add(object, &[Role::Account, Role::Credential]);
        add(object, &values);
        if let Some(live) = &subject.live {
            add(live, &values);
        }
        let own = Key::from(&subject.draft.reference);
        if own.kind == "Kustomization" {
            for sibling in impact::overlay_siblings(catalogue, &own, object) {
                add(sibling, &values);
            }
        }
    }
    for (key, found) in &impact.affected {
        if found.effect != DefinitionEffect::Unchanged
            && let Some(object) = catalogue.get(key)
        {
            add(object, &values);
        }
    }
    wanted
}

fn renderer(kind: &str) -> &'static str {
    if kind == "Kustomization" {
        "kustomize-controller"
    } else {
        "helm-controller"
    }
}

/// Another controller version can render the same input differently.
async fn pin_renderers(
    reader: &Reader,
    renderers: &BTreeSet<&'static str>,
    reach: &mut Reach,
) -> Result<(), AppError> {
    if renderers.is_empty() {
        return Ok(());
    }
    let versions = match flux_versions(&reader.client).await {
        Ok(versions) => versions,
        Err(error) => {
            let gap = unread(error, "The versions of the Flux controllers", None)?;
            reach.partial.push(gap);
            return Ok(());
        }
    };
    for renderer in renderers {
        let found: Vec<&str> = versions
            .iter()
            .filter(|(component, _)| component == renderer)
            .filter_map(|(_, version)| version.as_deref())
            .collect();
        if found.is_empty() {
            reach.partial.push(crate::models::DefinitionPartial {
                kind: DefinitionPartialKind::Unreadable,
                message: format!("The version of {renderer} is not known, so it is not pinned."),
                object: None,
            });
        } else {
            reach
                .inputs
                .push(fact(&format!("Renderer {renderer}"), joined(found)));
        }
    }
    Ok(())
}

/// Cluster and namespace that a workload delivers to, when the definition says so.
fn destination(object: &DynamicObject) -> Option<String> {
    let own = Key::of(object);
    let namespace = text(&object.data, "/spec/targetNamespace")
        .map(str::to_owned)
        .or_else(|| (own.kind == "HelmRelease").then_some(own.namespace))?;
    let cluster = if links::remote(object) {
        "another cluster"
    } else {
        "in-cluster"
    };
    Some(format!("{cluster} / {namespace}"))
}

/// Says what the change does to objects that were already delivered.
fn moved(subject: &Subject, reach: &mut Reach) {
    let own = &subject.draft.reference;
    let object = &subject.draft.object;
    let Some(live) = subject.live.as_ref().filter(|_| is_workload(&own.kind)) else {
        return;
    };
    if impact::effect(Some(live), object) == DefinitionEffect::Unchanged {
        return;
    }
    let count = inventory(&live.data).len();
    if count > 0 && set(object, "/spec/prune") {
        reach.issues.push(warning(
            own,
            "spec.prune",
            format!("Flux delivered {count} objects. It removes those that the new definition does not produce."),
        ));
    }
    let release = |object: &DynamicObject| {
        ["releaseName", "targetNamespace", "storageNamespace"]
            .map(|field| object.data.pointer(&format!("/spec/{field}")).cloned())
    };
    if own.kind == "HelmRelease" && release(live) != release(object) {
        reach.issues.push(warning(
            own,
            "spec.releaseName",
            "Flux uninstalls the current release and installs a new one, because its name or namespace changes.".into(),
        ));
    }
}

/// Where a definition delivers now, and where it would after the change.
fn own_target(subject: &Subject) -> DefinitionTarget {
    let reference = &subject.draft.reference;
    let place = |object: &DynamicObject| {
        is_workload(&reference.kind)
            .then(|| destination(object))
            .flatten()
    };
    let after = place(&subject.draft.object);
    let before = subject.live.as_ref().map_or_else(|| after.clone(), place);
    DefinitionTarget {
        new_destination: (before != after)
            .then(|| after.unwrap_or_else(|| "Namespaces in its source".into())),
        destination: before,
        // Only the place and the step of it are used.
        ..target(
            DefinitionEffect::Unknown,
            DefinitionRelation::Definition,
            reference.clone(),
        )
    }
}

fn add_targets(
    catalogue: &Catalogue,
    impact: Impact,
    ranks: &BTreeMap<Key, usize>,
    reach: &mut Reach,
) {
    let mut found: Vec<(usize, DefinitionTarget)> = Vec::new();
    for (key, affected) in impact.affected {
        let Some(object) = catalogue.get(&key) else {
            continue;
        };
        let rank = ranks.get(&key).copied();
        reach
            .pinned
            .push(json!([key.title(), object.data.get("spec")]));
        found.push((
            rank.unwrap_or(usize::MAX),
            DefinitionTarget {
                uid: object.metadata.uid.clone(),
                destination: is_workload(&key.kind)
                    .then(|| destination(object))
                    .flatten(),
                rollout_group: rank.map(|rank| format!("Step {rank}")),
                reason: Some(affected.reason),
                ..target(
                    affected.effect,
                    DefinitionRelation::Consumer,
                    plan_ref(object),
                )
            },
        ));
    }
    found.sort_by_key(|(rank, _)| *rank);
    reach
        .targets
        .extend(found.into_iter().map(|(_, target)| target));
    reach.incomplete |= !impact.gaps.is_empty();
    reach.partial.extend(impact.gaps);
}
