//! Retiring one Flux definition: with everything it delivered, or without. Whether delivered
//! objects stay depends on the policy of the definition, so the other way first changes it.
use super::super::live::Reader;
use super::super::{Reach, RetireWrite, Retired, fact, plan_ref, target, warning};
use super::catalogue::Catalogue;
use super::delivered::{self, Deliveries, cleans_up, keeps_all};
use super::impact;
use super::links::{self, Role, remote};
use super::lookups::{Lookup, Lookups};
use super::{Key, automation, is_workload, joined, set, text};
use crate::models::{
    AppError, DefinitionEffect, DefinitionFact, DefinitionRelation, DefinitionRetirement,
    DefinitionRetirementMode as Mode, DefinitionRetirementOutcome, DefinitionTarget,
};
use kube::api::{DynamicObject, PropagationPolicy};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

const MAX_NAMED: usize = 5;

/// One way to retire the definition.
struct Way {
    write: RetireWrite,
    effect: String,
    blocked: Option<String>,
}

pub(in super::super) async fn retire(
    reader: &Reader,
    live: &DynamicObject,
    mode: Mode,
) -> Result<Retired, AppError> {
    let own = Key::of(live);
    let workload = is_workload(&own.kind);
    let catalogue = Catalogue::read(reader, std::slice::from_ref(&own)).await?;
    let deliveries = if workload {
        delivered::read(reader, &catalogue, live).await?
    } else {
        Deliveries::default()
    };
    let mut reach = Reach::default();
    let hindrance = if workload {
        hindrance(reader, live, &mut reach).await?
    } else {
        None
    };

    let mut gone = BTreeSet::from([own.clone()]);
    if mode == Mode::Cascade && !remote(live) {
        gone.extend(
            deliveries
                .objects
                .iter()
                .filter(|delivered| delivered.kept.is_none())
                .map(|delivered| Key::from(&delivered.object)),
        );
    }
    let users = users(&catalogue, &own, &gone, &mut reach);
    let (cascade, orphan) = if workload {
        (cascade(live, hindrance), orphan(live))
    } else {
        settings(&own, &users)
    };

    let objects = |removed: bool| {
        deliveries
            .objects
            .iter()
            .filter(|delivered| delivered.kept.is_none() == removed)
            .map(|delivered| delivered.object.clone())
            .collect::<Vec<_>>()
    };
    let complete = deliveries.gaps.is_empty();
    let outcomes = vec![
        DefinitionRetirementOutcome {
            mode: Mode::Cascade,
            effect: cascade.effect,
            blocked_reason: cascade.blocked,
            removed: objects(true),
            retained: objects(false),
            complete,
        },
        DefinitionRetirementOutcome {
            mode: Mode::Orphan,
            effect: orphan.effect,
            blocked_reason: orphan.blocked,
            removed: Vec::new(),
            retained: deliveries
                .objects
                .iter()
                .map(|delivered| delivered.object.clone())
                .collect(),
            complete,
        },
    ];
    let write = match mode {
        Mode::Cascade => cascade.write,
        Mode::Orphan => orphan.write,
    };
    let policy_only = matches!(write, RetireWrite::Patch { .. });

    if workload {
        reach.steps = steps(&own.title(), mode, policy_only);
    }
    reach.targets = delivered_targets(&deliveries, mode, policy_only);
    if !users.is_empty() {
        reach.issues.push(warning(
            &plan_ref(live),
            "",
            format!(
                "Flux definitions that need what goes away: {}.",
                users.len()
            ),
        ));
    }
    let facts = facts(&catalogue, live, &users);
    for (key, reason) in &users {
        let Some(object) = catalogue.get(key) else {
            continue;
        };
        let (effect, reason) = if policy_only {
            let reason = format!("Not by this step. After the deletion: {reason}");
            (DefinitionEffect::Unchanged, reason)
        } else {
            (DefinitionEffect::Changed, reason.clone())
        };
        reach.targets.push(DefinitionTarget {
            uid: object.metadata.uid.clone(),
            reason: Some(reason),
            ..target(effect, DefinitionRelation::Consumer, plan_ref(object))
        });
    }
    // Keeping everything does not depend on an exact list.
    reach.incomplete |= (mode == Mode::Cascade && !complete) || !catalogue.gaps.is_empty();
    reach.partial.extend(deliveries.gaps);
    reach.partial.extend(catalogue.gaps);
    Ok(Retired {
        reach,
        retirement: DefinitionRetirement {
            mode,
            outcomes,
            finalizers: live.metadata.finalizers.clone().unwrap_or_default(),
            // The route of the object knows a parent that recreates it.
            regeneration: None,
            facts,
        },
        write,
    })
}

/// Why Flux could not remove the delivered objects although the policy asks for it.
async fn hindrance(
    reader: &Reader,
    live: &DynamicObject,
    reach: &mut Reach,
) -> Result<Option<String>, AppError> {
    let needed: Vec<_> = links::of(live)
        .into_iter()
        .filter(|link| {
            link.field == "spec.serviceAccountName" || link.field.starts_with("spec.kubeConfig")
        })
        .map(|link| link.target)
        .collect();
    let lookups = Lookups::read(reader, needed.iter().cloned().collect()).await?;
    let mut found = None;
    for key in needed {
        let reason = match lookups.get(&key) {
            Some(Lookup::Missing) => format!(
                "{} does not exist. Flux needs it to remove the objects, and would keep them.",
                key.title()
            ),
            Some(Lookup::Unread(gap)) => {
                reach.partial.push(gap.clone());
                format!(
                    "{} could not be checked, so it is not known whether Flux can remove the objects.",
                    key.title()
                )
            }
            Some(Lookup::Found { .. }) | None => continue,
        };
        found.get_or_insert(reason);
    }
    Ok(found)
}

fn delete(effect: &str) -> RetireWrite {
    RetireWrite::Delete {
        // Flux removes the delivered objects itself, through its finalizer.
        propagation: PropagationPolicy::Background,
        effect: effect.into(),
    }
}

fn patch(spec: &Value, effect: &str) -> RetireWrite {
    RetireWrite::Patch {
        patch: json!({ "spec": spec }),
        effect: effect.into(),
    }
}

fn cascade(live: &DynamicObject, hindrance: Option<String>) -> Way {
    let title = Key::of(live).title();
    let blocked = if set(live, "/spec/suspend") {
        Some(format!(
            "{title} is suspended, so Flux would keep everything it delivered. Resume it first."
        ))
    } else if cleans_up(live) {
        hindrance
    } else {
        Some(format!(
            "{title} has no Flux finalizer, so nothing would remove what it delivered."
        ))
    };
    if blocked.is_none() && keeps_all(live).is_some() {
        let effect = "Sets the deletion policy to Delete. Nothing is deleted yet. Preview again to delete it.";
        return Way {
            write: patch(&json!({ "deletionPolicy": "Delete" }), effect),
            effect: effect.into(),
            blocked,
        };
    }
    let effect = if Key::of(live).kind == "HelmRelease" {
        "Deletes the definition. Flux then uninstalls the Helm release."
    } else {
        "Deletes the definition. Flux then removes the objects it delivered."
    };
    Way {
        write: delete(effect),
        effect: effect.into(),
        blocked,
    }
}

fn orphan(live: &DynamicObject) -> Way {
    let (write, effect) = if let Some(reason) = keeps_all(live) {
        let effect = format!("Deletes only the definition. What it delivered stays: {reason}.");
        (delete(&effect), effect)
    } else if Key::of(live).kind == "HelmRelease" {
        let effect = "Suspends the definition, so that deleting it does not uninstall the Helm release. Nothing is deleted yet. Preview again to delete it.";
        (patch(&json!({ "suspend": true }), effect), effect.into())
    } else {
        let effect = "Sets the deletion policy to Orphan. Nothing is deleted yet. Preview again to delete it.";
        (
            patch(&json!({ "deletionPolicy": "Orphan" }), effect),
            effect.into(),
        )
    };
    Way {
        write,
        effect,
        blocked: None,
    }
}

/// Sources, image and notification definitions deliver nothing themselves.
fn settings(own: &Key, users: &BTreeMap<Key, String>) -> (Way, Way) {
    let title = own.title();
    let effect = format!("Deletes {title}. It delivers no objects itself.");
    let named = joined(users.keys().take(MAX_NAMED).map(Key::title));
    let more = users.len().saturating_sub(MAX_NAMED);
    let blocked = (!users.is_empty()).then(|| {
        let more = if more > 0 {
            format!(" and {more} more")
        } else {
            String::new()
        };
        format!("{title} is still used by {named}{more}. Move or retire them first.")
    });
    (
        Way {
            write: delete(&effect),
            effect: effect.clone(),
            blocked,
        },
        Way {
            write: delete(&effect),
            effect,
            blocked: Some(format!(
                "{title} delivers no objects, so there is nothing to keep."
            )),
        },
    )
}

/// Every Flux object that needs something in `gone`, with what it loses.
fn users(
    catalogue: &Catalogue,
    own: &Key,
    gone: &BTreeSet<Key>,
    reach: &mut Reach,
) -> BTreeMap<Key, String> {
    let mut users = BTreeMap::new();
    for object in catalogue.objects() {
        let key = Key::of(object);
        if gone.contains(&key) {
            continue;
        }
        for link in links::of(object) {
            if !gone.contains(&link.target) || link.optional {
                continue;
            }
            let lost = link.target.title();
            let reason = match link.role {
                Role::Content => format!("Loses its source {lost} and stops updating."),
                Role::Dependency => format!("Waits for {lost} and stops reconciling without it."),
                Role::Account => format!("Acts as {lost} and fails without it."),
                Role::Credential => {
                    format!("Signs in or verifies with {lost} and fails without it.")
                }
                Role::Values | Role::Substitution => {
                    format!("Reads {lost} and fails without it.")
                }
                Role::Uses => format!("Uses {lost} and fails without it."),
            };
            users.entry(key.clone()).or_insert(reason);
        }
    }
    if own.kind == "ImagePolicy"
        && let Some(policy) = catalogue.get(own)
    {
        for found in catalogue.of_kind("ImageUpdateAutomation") {
            if automation::covers(found, policy) != Some(false) {
                users
                    .entry(Key::of(found))
                    .or_insert_with(|| format!("No longer updates the tag of {}.", own.title()));
            }
        }
    }
    if !is_workload(&own.kind) {
        // Also those that reach it through a chart or another generated source.
        let found = impact::follow(catalogue, &[(own.clone(), DefinitionEffect::Changed)]);
        reach.incomplete |= !found.gaps.is_empty();
        reach.partial.extend(found.gaps);
        for (key, affected) in found.affected {
            if affected.effect == DefinitionEffect::Changed {
                users
                    .entry(key)
                    .or_insert_with(|| format!("Depends on {} indirectly.", own.title()));
            }
        }
    }
    users
}

fn delivered_targets(
    deliveries: &Deliveries,
    mode: Mode,
    policy_only: bool,
) -> Vec<DefinitionTarget> {
    deliveries
        .objects
        .iter()
        .map(|delivered| {
            let (effect, reason) = match (&delivered.kept, mode) {
                _ if policy_only => (
                    DefinitionEffect::Unchanged,
                    Some("This step only changes the policy of its definition.".to_owned()),
                ),
                (_, Mode::Orphan) => (
                    DefinitionEffect::Preserved,
                    Some("Flux leaves it in the cluster without a definition.".to_owned()),
                ),
                (Some(kept), Mode::Cascade) => {
                    (DefinitionEffect::Preserved, Some(format!("{kept}.")))
                }
                (None, Mode::Cascade) => (DefinitionEffect::Removed, None),
            };
            DefinitionTarget {
                uid: delivered.uid.clone(),
                reason,
                ..target(
                    effect,
                    DefinitionRelation::Delivered,
                    delivered.object.clone(),
                )
            }
        })
        .collect()
}

fn steps(title: &str, mode: Mode, policy_only: bool) -> Vec<String> {
    let mut steps = Vec::new();
    if policy_only {
        steps.push(format!("Change the policy of {title} in this review."));
        steps.push(format!(
            "Preview the retirement again, then delete {title} in a second review."
        ));
    } else {
        steps.push(format!("Delete {title}."));
    }
    if mode == Mode::Cascade {
        steps.push("Check that the listed objects are gone. Flux removes them after the definition, so an accepted deletion does not prove it.".into());
    } else {
        steps.push("Kept objects still carry the labels and records of Flux or Helm. Let the new owner adopt them before anything else changes them.".into());
        steps.push(
            "Suspending alone does not transfer ownership: a resumed definition applies its content again.".into(),
        );
    }
    steps
}

/// Other definitions that take content from the same source, so it must outlive this one.
fn sharing(catalogue: &Catalogue, live: &DynamicObject) -> Option<DefinitionFact> {
    let source = |object: &DynamicObject| {
        links::of(object)
            .into_iter()
            .find(|link| link.role == Role::Content)
            .map(|link| link.target)
    };
    let (own, shared) = (Key::of(live), source(live)?);
    let others: Vec<String> = catalogue
        .objects()
        .iter()
        .filter(|other| source(other).as_ref() == Some(&shared))
        .map(Key::of)
        .filter(|other| *other != own)
        .map(|other| other.title())
        .collect();
    let value = if others.is_empty() {
        "No other Flux definition that was read".into()
    } else {
        let more = others.len().saturating_sub(MAX_NAMED);
        let named = joined(others.iter().take(MAX_NAMED));
        if more > 0 {
            format!("{named} and {more} more")
        } else {
            named
        }
    };
    Some(fact(&format!("{} also feeds", shared.title()), value))
}

fn facts(
    catalogue: &Catalogue,
    live: &DynamicObject,
    users: &BTreeMap<Key, String>,
) -> Vec<DefinitionFact> {
    let mut facts = Vec::new();
    let switch = |on: bool| if on { "On" } else { "Off" };
    let own = Key::of(live);
    match own.kind.as_str() {
        "Kustomization" => {
            facts.push(fact("Prune", switch(set(live, "/spec/prune"))));
            facts.push(fact(
                "Deletion policy",
                text(&live.data, "/spec/deletionPolicy").unwrap_or("MirrorPrune (default)"),
            ));
        }
        "HelmRelease" => {
            facts.push(fact(
                "Uninstall hooks",
                if set(live, "/spec/uninstall/disableHooks") {
                    "Skipped"
                } else {
                    "Run"
                },
            ));
            facts.push(fact(
                "Release history",
                if set(live, "/spec/uninstall/keepHistory") {
                    "Kept"
                } else {
                    "Removed with an uninstall"
                },
            ));
            facts.push(fact(
                "Uninstall waits for deletion",
                if set(live, "/spec/uninstall/disableWait") {
                    "No"
                } else {
                    "Yes"
                },
            ));
            facts.push(fact(
                "Deletion propagation",
                text(&live.data, "/spec/uninstall/deletionPropagation")
                    .unwrap_or("background (default)"),
            ));
            facts.push(fact(
                "CRDs from the crds directory",
                "Kept, because Helm never deletes them",
            ));
            if let Some(chart) = text(&live.data, "/status/helmChart") {
                facts.push(fact("Generated HelmChart", format!("{chart} goes with it")));
            }
        }
        _ => {}
    }
    if live.data.pointer("/spec/suspend").is_some() || is_workload(&own.kind) {
        facts.push(fact("Suspended", switch(set(live, "/spec/suspend"))));
    }
    facts.extend(sharing(catalogue, live));
    facts.push(fact(
        "Still used by",
        if users.is_empty() {
            "No Flux definition that was read".to_owned()
        } else {
            format!("{} Flux definitions", users.len())
        },
    ));
    facts
}
