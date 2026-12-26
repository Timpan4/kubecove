//! Retiring an Argo CD definition: what goes and what stays, with and without its finalizer.
use super::super::live::Reader;
use super::super::{Reach, RetireWrite, Retired, fact, plan_ref, target, title, warning};
use super::application_set::{CONTROLLER_POLICY, POLICY_FIELD, Policy, owned_by};
use super::generate::RESOURCES_FINALIZER;
use super::project::{Destination, serves};
use super::{MAX_LISTED, applications, deletes_resources, delivered, is_resources_finalizer, spec};
use crate::commands::delivery::argo::report::text;
use crate::models::{
    AppError, DefinitionEffect, DefinitionFact, DefinitionPartial, DefinitionPartialKind,
    DefinitionRelation, DefinitionRetirement, DefinitionRetirementMode,
    DefinitionRetirementOutcome, DefinitionTarget, PlanObjectRef,
};
use kube::api::{DynamicObject, PropagationPolicy};
use kubecove_kube::commands::helpers::resource_json_value;
use serde_json::{Value, json};

use DefinitionRetirementMode::{Cascade, Orphan};

pub(in crate::commands::definitions) async fn retire(
    reader: &Reader,
    live: &DynamicObject,
    mode: DefinitionRetirementMode,
) -> Result<Retired, AppError> {
    match plan_ref(live).kind.as_str() {
        "Application" => Ok(application(live, mode)),
        "ApplicationSet" => application_set(reader, live, mode).await,
        _ => app_project(reader, live, mode).await,
    }
}

fn outcome(
    mode: DefinitionRetirementMode,
    effect: impl Into<String>,
    removed: Vec<PlanObjectRef>,
    retained: Vec<PlanObjectRef>,
) -> DefinitionRetirementOutcome {
    DefinitionRetirementOutcome {
        mode,
        effect: effect.into(),
        blocked_reason: None,
        removed,
        retained,
        complete: true,
    }
}

fn comparison(
    live: &DynamicObject,
    mode: DefinitionRetirementMode,
    outcomes: Vec<DefinitionRetirementOutcome>,
    facts: Vec<DefinitionFact>,
) -> DefinitionRetirement {
    DefinitionRetirement {
        mode,
        outcomes,
        finalizers: live.metadata.finalizers.clone().unwrap_or_default(),
        regeneration: None,
        facts,
    }
}

/// Argo CD keeps an object with the sync option `Delete=false`, and only the object itself says so.
fn keep_option_not_read(object: PlanObjectRef) -> DefinitionPartial {
    DefinitionPartial {
        kind: DefinitionPartialKind::Unreadable,
        message: "KubeCove did not read the sync option Delete=false on the delivered objects. Argo CD keeps an object that sets it."
            .into(),
        object: Some(object),
    }
}

/// `None` in `delivered`, which is not the same as nothing.
fn not_reported(object: PlanObjectRef, what: &str) -> DefinitionPartial {
    DefinitionPartial {
        kind: DefinitionPartialKind::Unreadable,
        message: format!("Argo CD has not reported what {what} delivered."),
        object: Some(object),
    }
}

fn truncated(object: PlanObjectRef, count: usize) -> DefinitionPartial {
    DefinitionPartial {
        kind: DefinitionPartialKind::Truncated,
        message: format!("Only the first {MAX_LISTED} of {count} delivered objects are listed."),
        object: Some(object),
    }
}

fn application(live: &DynamicObject, mode: DefinitionRetirementMode) -> Retired {
    let own = plan_ref(live);
    let mut reach = Reach::default();
    let reported = delivered(live);
    let compared = reported.is_some();
    let mut objects = reported.unwrap_or_default();
    let count = objects.len();
    objects.truncate(MAX_LISTED);
    if !compared {
        reach
            .partial
            .push(not_reported(own.clone(), "this Application"));
    }
    if count > MAX_LISTED {
        reach.partial.push(truncated(own.clone(), count));
    }
    if count > 0 {
        reach.partial.push(keep_option_not_read(own.clone()));
    }
    reach.pinned.push(json!(objects));

    let cascades = deletes_resources(live);
    let finalizers = live.metadata.finalizers.clone().unwrap_or_default();
    let write = match (mode, cascades) {
        (Cascade, true) => RetireWrite::Delete {
            propagation: PropagationPolicy::Background,
            effect: "Delete the Application. Argo CD then deletes what it delivered.".into(),
        },
        (Orphan, false) => RetireWrite::Delete {
            propagation: PropagationPolicy::Background,
            effect: "Delete the Application. What it delivered stays.".into(),
        },
        (Cascade, false) => {
            let mut wanted = finalizers;
            wanted.push(RESOURCES_FINALIZER.into());
            RetireWrite::Patch {
                patch: json!({ "metadata": { "finalizers": wanted } }),
                effect: "Add the resources finalizer, so that a deletion also deletes what the Application delivered.".into(),
            }
        }
        (Orphan, true) => {
            let mut wanted = finalizers;
            wanted.retain(|finalizer| !is_resources_finalizer(finalizer));
            RetireWrite::Patch {
                patch: json!({ "metadata": { "finalizers": wanted } }),
                effect: "Remove the resources finalizer, so that a deletion keeps what the Application delivered.".into(),
            }
        }
    };
    let (effect, reason) = match (&write, mode) {
        (RetireWrite::Patch { .. }, _) => (
            DefinitionEffect::Unchanged,
            "This step only changes the finalizer",
        ),
        (_, Cascade) => (DefinitionEffect::Removed, "Argo CD deletes it"),
        (_, Orphan) => (
            DefinitionEffect::Preserved,
            "The Application has no resources finalizer",
        ),
    };
    if matches!(write, RetireWrite::Patch { .. }) {
        reach.steps = vec![
            "Apply this review. It changes only the finalizer and deletes nothing.".into(),
            "Preview the retirement again, then review the deletion.".into(),
        ];
    }
    let destination = Destination::of(spec(live)).label();
    reach.targets = objects
        .iter()
        .map(|object| DefinitionTarget {
            destination: Some(destination.clone()),
            reason: Some(reason.into()),
            ..target(effect, DefinitionRelation::Delivered, object.clone())
        })
        .collect();

    let mut facts = vec![fact(
        "Resources finalizer",
        if cascades { "Present" } else { "Absent" },
    )];
    let nested = objects
        .iter()
        .filter(|object| {
            object.api_version.starts_with("argoproj.io/")
                && matches!(object.kind.as_str(), "Application" | "ApplicationSet")
        })
        .count();
    if nested > 0 {
        facts.push(fact(
            "Nested definitions",
            format!("{nested}. Removing them can also delete what they delivered."),
        ));
    }
    let mut cascade = outcome(
        Cascade,
        "Argo CD deletes the Application and what it delivered.",
        [vec![own.clone()], objects.clone()].concat(),
        Vec::new(),
    );
    cascade.complete = compared && count == 0;
    let mut orphan = outcome(
        Orphan,
        "Only the Application goes. What it delivered keeps running without it.",
        vec![own],
        objects,
    );
    orphan.complete = compared && count <= MAX_LISTED;
    Retired {
        reach,
        retirement: comparison(live, mode, vec![cascade, orphan], facts),
        write,
    }
}

async fn application_set(
    reader: &Reader,
    live: &DynamicObject,
    mode: DefinitionRetirementMode,
) -> Result<Retired, AppError> {
    let own = plan_ref(live);
    let namespace = live.metadata.namespace.as_deref();
    let mut reach = Reach::default();
    let found = match reader.list(super::GROUP, "Application", namespace).await {
        Ok(items) => items,
        Err(error) => {
            let what = "The generated Applications";
            reach
                .partial
                .push(super::unread(error, what, Some(own.clone()))?);
            reach.incomplete = true;
            Vec::new()
        }
    };
    let children = owned_by(&found, live.metadata.uid.as_deref());
    let mut objects = Vec::new();
    let mut unreported = false;
    for child in &children {
        reach.pinned.push(super::super::pin(child));
        let cascades = deletes_resources(child);
        if cascades {
            let reported = delivered(child);
            if mode == Cascade {
                reach.pinned.push(json!(reported));
            }
            if let Some(reported) = reported {
                objects.extend(reported);
            } else {
                unreported = true;
                if mode == Cascade {
                    let child = plan_ref(child);
                    let what = title(&child);
                    reach.partial.push(not_reported(child, &what));
                }
            }
        }
        let (effect, reason) = match (mode, cascades) {
            (Cascade, true) => (
                DefinitionEffect::Removed,
                "Argo CD also deletes what it delivered",
            ),
            (Cascade, false) => (
                DefinitionEffect::Removed,
                "What it delivered stays, because it has no resources finalizer",
            ),
            (Orphan, _) => (
                DefinitionEffect::Preserved,
                "It stays and is no longer generated",
            ),
        };
        reach.targets.push(DefinitionTarget {
            uid: child.metadata.uid.clone(),
            destination: Some(Destination::of(spec(child)).label()),
            reason: Some(reason.into()),
            ..target(effect, DefinitionRelation::Child, plan_ref(child))
        });
    }
    let count = objects.len();
    objects.truncate(MAX_LISTED);
    if mode == Cascade && count > 0 {
        reach.partial.push(keep_option_not_read(own.clone()));
        if count > MAX_LISTED {
            reach.partial.push(truncated(own.clone(), count));
        }
    }
    let policy = Policy::of(live);
    // With its finalizer, the controller sees the deletion first and applies these settings.
    let finalizer = deletes_resources(live);
    let reversed = text(spec(live), "/strategy/deletionOrder")
        .is_some_and(|order| order.eq_ignore_ascii_case("Reverse"));
    let applications: Vec<_> = children.iter().map(|child| plan_ref(child)).collect();
    let known = !reach.incomplete;
    let mut cascade = outcome(
        Cascade,
        "Kubernetes deletes the ApplicationSet and its Applications. Argo CD deletes what an Application with the resources finalizer delivered.",
        [vec![own.clone()], applications.clone(), objects].concat(),
        Vec::new(),
    );
    cascade.complete = known && !unreported && count == 0;
    if finalizer && !policy.deletes {
        cascade.blocked_reason = Some(format!(
            "The policy {} makes Argo CD keep the Applications. Change the policy first, or keep what it delivered.",
            policy.name
        ));
    }
    let mut orphan = outcome(
        Orphan,
        "Only the ApplicationSet goes. Its Applications and what they delivered stay, and nothing updates the Applications anymore.",
        vec![own],
        applications,
    );
    orphan.complete = known;
    if finalizer && reversed {
        orphan.blocked_reason = Some(
            "The deletion order Reverse makes Argo CD delete the Applications itself. Remove it from the ApplicationSet first."
                .into(),
        );
    }
    // Without the finalizer Kubernetes alone decides, and no policy applies.
    if finalizer && !children.is_empty() {
        reach.issues.push(warning(
            &plan_ref(live),
            POLICY_FIELD,
            CONTROLLER_POLICY.into(),
        ));
    }
    let facts = vec![
        fact("Applications policy in the definition", policy.name),
        fact(
            "Preserve resources on deletion",
            match spec(live).pointer("/syncPolicy/preserveResourcesOnDeletion") {
                Some(Value::Bool(true)) => "Yes",
                _ => "No",
            },
        ),
    ];
    let write = match mode {
        Cascade => RetireWrite::Delete {
            propagation: PropagationPolicy::Background,
            effect: "Delete the ApplicationSet. Its Applications go with it.".into(),
        },
        Orphan => RetireWrite::Delete {
            propagation: PropagationPolicy::Orphan,
            effect: "Delete the ApplicationSet and keep its Applications.".into(),
        },
    };
    Ok(Retired {
        reach,
        retirement: comparison(live, mode, vec![cascade, orphan], facts),
        write,
    })
}

async fn app_project(
    reader: &Reader,
    live: &DynamicObject,
    mode: DefinitionRetirementMode,
) -> Result<Retired, AppError> {
    let own = plan_ref(live);
    let project = resource_json_value(live)?;
    let mut reach = Reach::default();
    let found = applications(
        reader,
        own.namespace.as_deref(),
        "Applications in other namespaces",
        &own,
        &mut reach,
    )
    .await?;
    let users: Vec<&DynamicObject> = found
        .items
        .iter()
        .filter(|application| {
            let namespace = application
                .metadata
                .namespace
                .as_deref()
                .unwrap_or_default();
            text(spec(application), "/project").unwrap_or("default") == own.name
                && serves(&project, namespace)
        })
        .collect();
    reach.targets = users
        .iter()
        .map(|application| DefinitionTarget {
            uid: application.metadata.uid.clone(),
            destination: Some(Destination::of(spec(application)).label()),
            reason: Some("Without its project, Argo CD stops syncing it".into()),
            ..target(
                DefinitionEffect::Changed,
                DefinitionRelation::Consumer,
                plan_ref(application),
            )
        })
        .collect();
    let mut cascade = outcome(
        Cascade,
        "The AppProject goes. It delivers nothing itself.",
        vec![own.clone()],
        Vec::new(),
    );
    cascade.complete = !found.incomplete;
    if !users.is_empty() {
        cascade.blocked_reason = Some(format!(
            "{} Applications still use this AppProject. Move them to another project first.",
            users.len()
        ));
    }
    let mut orphan = cascade.clone();
    orphan.mode = Orphan;
    orphan.blocked_reason =
        Some("An AppProject delivers nothing, so there is nothing to keep.".into());
    Ok(Retired {
        reach,
        retirement: comparison(
            live,
            mode,
            vec![cascade, orphan],
            vec![fact("Applications that use it", users.len().to_string())],
        ),
        write: RetireWrite::Delete {
            propagation: PropagationPolicy::Background,
            effect: "Delete the AppProject.".into(),
        },
    })
}
