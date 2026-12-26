//! A new or changed `ApplicationSet`: the Applications it generates beside the ones it owns. The
//! comparison follows `createOrUpdateInCluster` and `deleteInCluster` of the Argo CD v3.4 controller.
use super::super::draft::shown;
use super::super::live::{Reader, unread};
use super::super::{Reach, Server, Subject, error_at, plan_ref, target, title, warning};
use super::generate::{Generated, generate};
use super::project::Destination;
use super::projects::Projects;
use super::{GROUP, application::invalid, deletes_resources, spec};
use crate::commands::delivery::argo::report::{
    application_set_owner, items, same_as_written, text,
};
use crate::models::{
    AppError, DefinitionBasis, DefinitionDifference, DefinitionEffect, DefinitionEvaluator,
    DefinitionPartial, DefinitionPartialKind, DefinitionRelation, DefinitionTarget, PlanObjectRef,
};
use kube::api::DynamicObject;
use kubecove_kube::commands::helpers::resource_json_value;
use serde_json::{Map, Value, json};

/// Applications whose YAML is shown. The target list still names every one.
const MAX_SHOWN: usize = 50;
/// Annotations and finalizers that the controller keeps on a generated Application.
const KEPT_ANNOTATIONS: [&str; 3] = [
    "notified.notifications.argoproj.io",
    "argocd.argoproj.io/refresh",
    "argocd.argoproj.io/hydrate",
];
const KEPT_FINALIZERS: [&str; 2] = [
    "pre-delete-finalizer.argocd.argoproj.io",
    "post-delete-finalizer.argocd.argoproj.io",
];

pub(super) const POLICY_FIELD: &str = "spec.syncPolicy.applicationsSync";
/// The controller's `--policy`. It also applies when the definition sets no policy.
pub(super) const CONTROLLER_POLICY: &str = "The ApplicationSet controller can have its own policy, which decides instead of the one in the definition. KubeCove does not read it.";

/// `spec.syncPolicy.applicationsSync`.
pub(super) struct Policy<'a> {
    pub(super) name: &'a str,
    pub(super) updates: bool,
    pub(super) deletes: bool,
}

impl<'a> Policy<'a> {
    pub(super) fn of(set: &'a DynamicObject) -> Self {
        let name = text(spec(set), "/syncPolicy/applicationsSync").unwrap_or("sync");
        Self {
            name,
            updates: matches!(name, "sync" | "create-update"),
            deletes: matches!(name, "sync" | "create-delete"),
        }
    }
}

pub(super) async fn change(
    reader: &Reader,
    server: Option<&Server>,
    subject: &Subject,
    projects: &Projects,
    reach: &mut Reach,
) -> Result<(), AppError> {
    let reference = &subject.draft.reference;
    let set = &subject.draft.object;
    let namespace = reference.namespace.as_deref().unwrap_or_default();
    let Generated {
        generation,
        children,
        partial,
        error,
    } = generate(set, reference, server).await?;
    // With several ApplicationSets, the one that is not known decides.
    if reach
        .generation
        .as_ref()
        .is_none_or(|known| known.evaluator != DefinitionEvaluator::NeedsServer)
    {
        reach.generation = Some(generation.clone());
    }
    reach.partial.extend(partial);
    if let Some(error) = error {
        reach.issues.push(error_at(reference, "spec", error));
    }
    let live = match reader.list(GROUP, "Application", Some(namespace)).await {
        Ok(live) => live,
        Err(error) => {
            let what = format!("Applications in {namespace}");
            reach
                .partial
                .push(unread(error, &what, Some(reference.clone()))?);
            reach.incomplete = true;
            return Ok(());
        }
    };
    let uid = subject
        .live
        .as_ref()
        .and_then(|live| live.metadata.uid.as_deref());
    let owned = owned_by(&live, uid);
    let Some(children) = children else {
        reach.incomplete = true;
        for child in owned {
            pin(child, reach);
            reach.targets.push(DefinitionTarget {
                uid: child.metadata.uid.clone(),
                destination: Some(Destination::of(spec(child)).label()),
                reason: Some("The new set of Applications is not known".into()),
                ..target(
                    DefinitionEffect::Unknown,
                    DefinitionRelation::Child,
                    plan_ref(child),
                )
            });
        }
        reach.differences.push(DefinitionDifference {
            basis: DefinitionBasis::LocalRender,
            object: reference.clone(),
            before_yaml: None,
            after_yaml: None,
            withheld_reason: Some(
                "The generated Applications are not known, so they are not compared.".into(),
            ),
        });
        return Ok(());
    };
    let set = Set {
        reference,
        object: set,
        uid,
        policy: Policy::of(set),
        basis: match generation.evaluator {
            DefinitionEvaluator::ArgoServer => DefinitionBasis::ControllerReported,
            _ => DefinitionBasis::LocalRender,
        },
    };
    if !items(spec(set.object), "/ignoreApplicationDifferences").is_empty() {
        reach.partial.push(DefinitionPartial {
            kind: DefinitionPartialKind::NeedsServer,
            message: "Argo CD can keep differences that spec.ignoreApplicationDifferences covers. They are shown as changes here.".into(),
            object: Some(reference.clone()),
        });
    }
    let first = reach.targets.len();
    for child in &children {
        generated(&set, child, &live, projects, reach)?;
    }
    for child in owned {
        let name = child.metadata.name.as_deref();
        if !children
            .iter()
            .any(|new| text(new, "/metadata/name") == name)
        {
            no_longer_generated(&set, child, reach)?;
        }
    }
    // Every policy creates. Only a change or removal of a live Application depends on it.
    let depends = reach.targets[first..].iter().any(|target| {
        target.uid.is_some()
            && (target.effect != DefinitionEffect::Unchanged || target.reason.is_some())
    });
    if depends || text(spec(set.object), "/syncPolicy/applicationsSync").is_some() {
        reach
            .issues
            .push(warning(reference, POLICY_FIELD, CONTROLLER_POLICY.into()));
    }
    if children.is_empty() {
        reach.issues.push(warning(
            reference,
            "spec.generators",
            "The generators produce no Application.".into(),
        ));
    }
    withhold_the_rest(reference, reach);
    Ok(())
}

struct Set<'a> {
    reference: &'a PlanObjectRef,
    object: &'a DynamicObject,
    /// Absent for a new `ApplicationSet`.
    uid: Option<&'a str>,
    policy: Policy<'a>,
    basis: DefinitionBasis,
}

pub(super) fn owned_by<'a>(
    applications: &'a [DynamicObject],
    uid: Option<&str>,
) -> Vec<&'a DynamicObject> {
    applications
        .iter()
        .filter(|application| {
            uid.is_some()
                && application_set_owner(&application.metadata)
                    .is_some_and(|(_, owner)| Some(owner.uid.as_str()) == uid)
        })
        .collect()
}

/// Its content decides what the change does, so it must not change before the Plan starts.
fn pin(child: &DynamicObject, reach: &mut Reach) {
    reach.pinned.push(super::super::pin(child));
}

fn generated(
    set: &Set<'_>,
    child: &Value,
    live: &[DynamicObject],
    projects: &Projects,
    reach: &mut Reach,
) -> Result<(), AppError> {
    let reference = PlanObjectRef {
        name: text(child, "/metadata/name").unwrap_or_default().to_owned(),
        api_version: "argoproj.io/v1alpha1".into(),
        kind: "Application".into(),
        namespace: set.reference.namespace.clone(),
    };
    let new = child.get("spec").unwrap_or(&Value::Null);
    let issues = invalid(&reference, new);
    if issues.is_empty() {
        let namespace = reference.namespace.as_deref().unwrap_or_default();
        reach
            .issues
            .extend(projects.check(&reference, new, namespace));
    }
    reach.issues.extend(issues);
    let wanted = Destination::of(new);
    let group = rollout_group(set.object, child);
    let existing = live
        .iter()
        .find(|known| known.metadata.name.as_deref() == Some(reference.name.as_str()));
    let base = DefinitionTarget {
        destination: Some(wanted.label()),
        rollout_group: group,
        ..target(
            DefinitionEffect::Added,
            DefinitionRelation::Child,
            reference.clone(),
        )
    };
    let Some(existing) = existing else {
        reach.targets.push(base);
        return difference(set.basis, reference, None, Some(child), reach);
    };
    pin(existing, reach);
    let owner = existing
        .metadata
        .owner_references
        .iter()
        .flatten()
        .find(|owner| owner.controller == Some(true));
    let ours = owner.is_some_and(|owner| Some(owner.uid.as_str()) == set.uid);
    if let Some(owner) = owner.filter(|_| !ours) {
        reach.issues.push(error_at(
            &reference,
            "metadata.name",
            format!(
                "{} {} already generates an Application with this name.",
                owner.kind, owner.name
            ),
        ));
    }
    let before = Destination::of(spec(existing));
    let moved = before.label() != wanted.label();
    let same = ours && same_application(set.object, existing, child)?;
    let (effect, reason) = if same {
        (DefinitionEffect::Unchanged, None)
    } else if owner.is_some() && !ours {
        let reason = "Another controller owns it".to_owned();
        (DefinitionEffect::Unknown, Some(reason))
    } else if !ours {
        let reason = "It exists already, and the ApplicationSet takes it over".to_owned();
        (DefinitionEffect::Changed, Some(reason))
    } else if set.policy.updates {
        let reason =
            moved.then(|| "What it delivered to the old destination can stay behind".into());
        (DefinitionEffect::Changed, reason)
    } else {
        let reason = format!("The policy {} does not update it", set.policy.name);
        (DefinitionEffect::Unchanged, Some(reason))
    };
    let changes = effect == DefinitionEffect::Changed;
    reach.targets.push(DefinitionTarget {
        effect,
        uid: existing.metadata.uid.clone(),
        destination: Some(before.label()),
        new_destination: (changes && moved).then(|| wanted.label()),
        reason,
        ..base
    });
    if changes {
        difference(set.basis, reference, Some(existing), Some(child), reach)?;
    }
    Ok(())
}

fn no_longer_generated(
    set: &Set<'_>,
    child: &DynamicObject,
    reach: &mut Reach,
) -> Result<(), AppError> {
    pin(child, reach);
    let reference = plan_ref(child);
    let (effect, reason) = if !set.policy.deletes {
        (
            DefinitionEffect::Preserved,
            format!(
                "The policy {} keeps an Application that is no longer generated",
                set.policy.name
            ),
        )
    } else if deletes_resources(child) {
        (
            DefinitionEffect::Removed,
            "Argo CD also deletes what it delivered".into(),
        )
    } else {
        (
            DefinitionEffect::Removed,
            "What it delivered stays, because it has no resources finalizer".into(),
        )
    };
    let removed = effect == DefinitionEffect::Removed;
    reach.targets.push(DefinitionTarget {
        uid: child.metadata.uid.clone(),
        destination: Some(Destination::of(spec(child)).label()),
        rollout_group: rollout_group(set.object, &resource_json_value(child)?),
        reason: Some(reason),
        ..target(effect, DefinitionRelation::Child, reference.clone())
    });
    if removed {
        difference(
            DefinitionBasis::ObservedLive,
            reference,
            Some(child),
            None,
            reach,
        )?;
    }
    Ok(())
}

/// Whether the controller would leave the Application as it is.
fn same_application(
    set: &DynamicObject,
    live: &DynamicObject,
    child: &Value,
) -> Result<bool, AppError> {
    let live = resource_json_value(live)?;
    let empty = Map::new();
    let same = |field: &str, kept: &[&str]| {
        let of = |value: &'_ Value| -> Map<String, Value> {
            value
                .pointer(&format!("/metadata/{field}"))
                .and_then(Value::as_object)
                .unwrap_or(&empty)
                .clone()
        };
        let (mut before, mut after) = (of(&live), of(child));
        let preserved = items(spec(set), &format!("/preservedFields/{field}"))
            .iter()
            .filter_map(Value::as_str);
        for key in preserved.chain(kept.iter().copied()) {
            before.remove(key);
            after.remove(key);
        }
        before == after
    };
    let finalizers = |value: &Value| -> Vec<String> {
        items(value, "/metadata/finalizers")
            .iter()
            .filter_map(Value::as_str)
            .filter(|finalizer| {
                !KEPT_FINALIZERS
                    .iter()
                    .any(|kept| finalizer.starts_with(kept))
            })
            .map(str::to_owned)
            .collect()
    };
    let null = Value::Null;
    Ok(same("labels", &[])
        && same("annotations", &KEPT_ANNOTATIONS)
        && finalizers(&live) == finalizers(child)
        && same_as_written(
            live.get("spec").unwrap_or(&null),
            child.get("spec").unwrap_or(&null),
        ))
}

/// The first step of a rolling sync that selects the Application by its labels.
fn rollout_group(set: &DynamicObject, child: &Value) -> Option<String> {
    let strategy = spec(set).get("strategy")?;
    if text(strategy, "/type") != Some("RollingSync") {
        return None;
    }
    let label = |key: &str| {
        child
            .pointer("/metadata/labels")
            .and_then(|labels| labels.get(key))
            .and_then(Value::as_str)
    };
    let selects = |expression: &Value| {
        let listed = |value: &str| {
            items(expression, "/values")
                .iter()
                .any(|known| known == value)
        };
        let value = label(text(expression, "/key").unwrap_or_default());
        match text(expression, "/operator") {
            Some("In") => value.is_some_and(listed),
            Some("NotIn") => value.is_none_or(|value| !listed(value)),
            // Argo CD ignores an unknown operator when the label is absent.
            _ => value.is_none(),
        }
    };
    let step = items(strategy, "/rollingSync/steps")
        .iter()
        .position(|step| items(step, "/matchExpressions").iter().all(selects));
    Some(step.map_or_else(
        || "In no rollout step".into(),
        |step| format!("Step {}", step + 1),
    ))
}

fn difference(
    basis: DefinitionBasis,
    object: PlanObjectRef,
    before: Option<&DynamicObject>,
    after: Option<&Value>,
    reach: &mut Reach,
) -> Result<(), AppError> {
    if reach.differences.len() >= MAX_SHOWN {
        return Ok(());
    }
    let before = before
        .map(resource_json_value)
        .transpose()?
        .map(|value| view(&value));
    reach.differences.push(DefinitionDifference {
        basis,
        object,
        before_yaml: before
            .as_ref()
            .map(|value| shown(value, None))
            .transpose()?,
        after_yaml: after
            .map(|value| shown(&view(value), before.as_ref()))
            .transpose()?,
        withheld_reason: None,
    });
    Ok(())
}

/// The fields that the controller writes.
fn view(application: &Value) -> Value {
    let mut metadata = Map::new();
    for field in ["name", "namespace", "labels", "annotations", "finalizers"] {
        if let Some(value) = application
            .pointer(&format!("/metadata/{field}"))
            .filter(|value| !value.is_null())
        {
            metadata.insert(field.into(), value.clone());
        }
    }
    if let Some(annotations) = metadata
        .get_mut("annotations")
        .and_then(Value::as_object_mut)
    {
        annotations.remove("kubectl.kubernetes.io/last-applied-configuration");
    }
    json!({
        "apiVersion": "argoproj.io/v1alpha1",
        "kind": "Application",
        "metadata": metadata,
        "spec": application.get("spec"),
    })
}

fn withhold_the_rest(reference: &PlanObjectRef, reach: &mut Reach) {
    let differing = reach
        .targets
        .iter()
        .filter(|target| {
            target.relation == DefinitionRelation::Child
                && matches!(
                    target.effect,
                    DefinitionEffect::Added | DefinitionEffect::Changed | DefinitionEffect::Removed
                )
        })
        .count();
    if differing > MAX_SHOWN {
        reach.partial.push(DefinitionPartial {
            kind: DefinitionPartialKind::Truncated,
            message: format!(
                "{} changes {differing} Applications. The YAML of the first {MAX_SHOWN} is shown.",
                title(reference)
            ),
            object: Some(reference.clone()),
        });
    }
}
