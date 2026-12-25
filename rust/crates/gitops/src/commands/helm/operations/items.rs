//! The objects of the release manifest: what happens to each one, compared with the cluster.
use super::{
    ReviewedItem,
    access::Refusal,
    live::Cluster,
    material::Material,
    objects::{
        CRD, Key, Marks, READ_CONCURRENCY, Release, Target, is_kept, kind_of, marked, marks, named,
        sort_for_uninstall, text, title,
    },
    renderer::Renderer,
    write::{Change, Expected, Identity, Live, Verdict, Write, content},
};
use crate::commands::helm::{engine::PatchInput, sensitive::Sensitive};
use crate::models::{
    AppError, PlanItem, PlanItemReviewState as Review, PlanObjectRef, PlanOperation,
};
use futures_util::{StreamExt as _, TryStreamExt as _, stream};
use kube::{Client, api::DynamicObject};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

const SECRET_NOTE: &str = "The values of a Secret are not shown.";
const EARLY_NOTE: &str = "The server can check it only after an earlier step of this operation.";
const NO_CHANGE: &str = "The dry run changes nothing.";

/// One object with everything that is known about it before the server checks the write.
struct Draft {
    operation: PlanOperation,
    target: PlanObjectRef,
    /// The manifest, for an object that was not read.
    shown: Value,
    before: Option<Value>,
    identity: Option<Identity>,
    notices: Vec<String>,
    next: Next,
}

enum Next {
    Done(Review, String),
    Send(Box<Write>),
}

pub(super) struct Context<'a> {
    pub(super) client: &'a Client,
    pub(super) cluster: &'a Cluster,
    pub(super) material: &'a Material,
    pub(super) release: Release<'a>,
    /// Namespaces that this operation creates before their objects.
    pub(super) new_namespaces: BTreeSet<String>,
    pub(super) sensitive: &'a Sensitive,
    /// The Flux or Argo CD object that can overwrite the change.
    pub(super) owner: Option<PlanObjectRef>,
}

#[derive(Default)]
pub(super) struct Items {
    pub(super) shown: Vec<PlanItem>,
    pub(super) reviewed: Vec<ReviewedItem>,
}

/// In the order they run: the objects of the new manifest, then those that it no longer has.
pub(super) async fn review(
    context: &Context<'_>,
    renderer: &dyn Renderer,
) -> Result<Items, AppError> {
    let mut drafts = wanted(context, renderer).await?;
    drafts.extend(unwanted(context)?);
    let results: Vec<_> = stream::iter(drafts.into_iter().enumerate())
        .map(|(index, draft)| finish(context, format!("object-{}", index + 1), draft))
        .buffered(READ_CONCURRENCY)
        .try_collect()
        .await?;
    let (shown, reviewed) = results.into_iter().unzip();
    Ok(Items { shown, reviewed })
}

/// Every object that the review read, also those that it leaves alone.
pub(super) fn expected(context: &Context<'_>) -> Result<Vec<Expected>, AppError> {
    let mut seen = BTreeSet::new();
    let mut expected = Vec::new();
    let objects = context
        .material
        .desired
        .iter()
        .chain(&context.material.base);
    for target in objects.filter_map(|object| context.cluster.target(object).ok()) {
        if !seen.insert(target.key()) {
            continue;
        }
        let Ok(live) = context.cluster.find(&target) else {
            continue;
        };
        expected.push(Expected {
            identity: live.map(Identity::of).transpose()?,
            target,
        });
    }
    Ok(expected)
}

/// The namespace of a new release, which no chart renders and no uninstall deletes.
pub(super) async fn namespace(
    client: &Client,
    name: &str,
) -> Result<(PlanItem, ReviewedItem), AppError> {
    let manifest = json!({
        "apiVersion": "v1",
        "kind": "Namespace",
        "metadata": { "name": name, "labels": { "name": name } },
    });
    let target = namespace_target(name);
    let write = Write {
        target,
        change: Change::Create(manifest.clone()),
        live: None,
        after: None,
        checked: true,
    };
    let reference = write.target.reference();
    let (review, reason, after, write) = match write.examine(client).await? {
        Verdict::Ready(after) => (Review::Ready, None, after, Some(write)),
        Verdict::Refused(refusal) => (refusal.state, Some(refusal.reason), None, None),
    };
    let id = "namespace".to_owned();
    Ok((
        PlanItem {
            id: id.clone(),
            operation: PlanOperation::Create,
            effect: format!("Create {}.", title(&reference)),
            target: reference.clone(),
            review,
            reason: reason.clone(),
            uid: None,
            resource_version: None,
            before_yaml: None,
            after_yaml: Some(yaml(after.as_ref().unwrap_or(&manifest))?),
            partial_reason: None,
            managed_by: None,
            origin: None,
            notices: vec![
                "It is not part of the release, so an uninstall leaves it in place.".into(),
            ],
        },
        ReviewedItem {
            id,
            operation: PlanOperation::Create,
            target: reference,
            review,
            reason,
            before_record: true,
            write,
        },
    ))
}

pub(super) fn namespace_target(name: &str) -> Target {
    Target {
        resource: kube::api::ApiResource::erase::<k8s_openapi::api::core::v1::Namespace>(&()),
        namespace: None,
        name: name.to_owned(),
    }
}

/// One object that must exist, before its three-way patch is known.
struct Wanted<'a> {
    target: Target,
    manifest: Value,
    live: &'a DynamicObject,
    content: Value,
    original: Value,
    notices: Vec<String>,
}

async fn wanted(context: &Context<'_>, renderer: &dyn Renderer) -> Result<Vec<Draft>, AppError> {
    let base = by_key(context, &context.material.base);
    let mut seen = BTreeSet::new();
    let mut slots = Vec::new();
    let mut merges = Vec::new();
    for object in &context.material.desired {
        let slot = match place(context, object, &base, &mut seen)? {
            Placed::Draft(draft) => Some(*draft),
            Placed::Merge(wanted) => {
                merges.push((slots.len(), *wanted));
                None
            }
        };
        slots.push(slot);
    }
    if !merges.is_empty() {
        let lives = merges
            .iter()
            .map(|(_, wanted)| crate::commands::helpers::resource_json_value(wanted.live))
            .collect::<Result<Vec<_>, _>>()?;
        let inputs: Vec<_> = merges
            .iter()
            .zip(&lives)
            .map(|((_, wanted), current)| PatchInput {
                original: &wanted.original,
                modified: &wanted.manifest,
                current,
            })
            .collect();
        let patches = renderer.three_way_patches(&inputs).await?;
        drop(inputs);
        for ((slot, wanted), patch) in merges.into_iter().zip(patches) {
            let next = match patch {
                Ok(patch) if patch.patch.as_object().is_some_and(Map::is_empty) => {
                    Err((Review::Unchanged, NO_CHANGE.to_owned()))
                }
                Ok(patch) => Ok(Change::Patch {
                    patch: patch.patch,
                    strategic: patch.strategic,
                }),
                Err(error) => Err((Review::Blocked, error.message)),
            };
            slots[slot] = Some(update(wanted, next)?);
        }
    }
    Ok(slots.into_iter().flatten().collect())
}

fn by_key<'a>(context: &Context<'_>, objects: &'a [Value]) -> BTreeMap<Key, &'a Value> {
    objects
        .iter()
        .filter_map(|object| Some((context.cluster.target(object).ok()?.key(), object)))
        .collect()
}

enum Placed<'a> {
    Draft(Box<Draft>),
    /// Needs a patch from the engine.
    Merge(Box<Wanted<'a>>),
}

fn place<'a>(
    context: &Context<'a>,
    object: &Value,
    base: &BTreeMap<Key, &Value>,
    seen: &mut BTreeSet<Key>,
) -> Result<Placed<'a>, AppError> {
    let stopped = |operation, target, state, reason| {
        Placed::Draft(Box::new(Draft {
            operation,
            target,
            shown: object.clone(),
            before: None,
            identity: None,
            notices: Vec::new(),
            next: Next::Done(state, reason),
        }))
    };
    let target = match context.cluster.target(object) {
        Ok(target) => target,
        Err(reason) => {
            let state = if context.cluster.is_missing(object) {
                Review::Blocked
            } else {
                Review::Unavailable
            };
            let reference = named(object, context.release.namespace);
            return Ok(stopped(PlanOperation::Create, reference, state, reason));
        }
    };
    let reference = target.reference();
    if !seen.insert(target.key()) {
        let reason = "The chart renders this object more than once.".to_owned();
        return Ok(stopped(
            PlanOperation::Apply,
            reference,
            Review::Blocked,
            reason,
        ));
    }
    let live = match context.cluster.find(&target) {
        Ok(live) => live,
        Err(reason) => {
            return Ok(stopped(
                PlanOperation::Apply,
                reference,
                Review::Unavailable,
                reason,
            ));
        }
    };
    let manifest = marked(object, &target, context.release);
    let server_side = context.material.server_side;
    let Some(live) = live else {
        let write = Write {
            checked: !starts_later(context, object, &target),
            change: if server_side {
                Change::Apply(manifest.clone())
            } else {
                Change::Create(manifest.clone())
            },
            target,
            live: None,
            after: None,
        };
        return Ok(Placed::Draft(Box::new(Draft {
            operation: PlanOperation::Create,
            target: reference,
            shown: manifest,
            before: None,
            identity: None,
            notices: Vec::new(),
            next: Next::Send(Box::new(write)),
        })));
    };

    let current = content(live)?;
    let stored = base.get(&target.key());
    let mut notices = Vec::new();
    let refusal = match marks(&current, context.release) {
        Marks::Ours => None,
        Marks::Other(release) => Some(format!("It belongs to Helm release {release}.")),
        Marks::Absent if stored.is_none() => Some(
            "It already exists and does not belong to this release. Helm does not take it over."
                .to_owned(),
        ),
        Marks::Absent => {
            notices.push(
                "It lost the ownership marks of this release, and this restores them.".into(),
            );
            None
        }
    };
    if let Some(reason) = refusal {
        return Ok(Placed::Draft(Box::new(Draft {
            operation: PlanOperation::Apply,
            target: reference,
            shown: manifest,
            before: Some(current),
            identity: Some(Identity::of(live)?),
            notices,
            next: Next::Done(Review::Blocked, reason),
        })));
    }
    let wanted = Wanted {
        // Without a stored version nothing is removed from the object.
        original: stored.map_or_else(
            || manifest.clone(),
            |stored| marked(stored, &target, context.release),
        ),
        target,
        live,
        content: current,
        notices,
        manifest,
    };
    if server_side {
        let change = Change::Apply(wanted.manifest.clone());
        return update(wanted, Ok(change)).map(|draft| Placed::Draft(Box::new(draft)));
    }
    Ok(Placed::Merge(Box::new(wanted)))
}

fn update(wanted: Wanted<'_>, next: Result<Change, (Review, String)>) -> Result<Draft, AppError> {
    let identity = Identity::of(wanted.live)?;
    Ok(Draft {
        operation: PlanOperation::Apply,
        target: wanted.target.reference(),
        shown: wanted.manifest,
        before: Some(wanted.content.clone()),
        identity: Some(identity.clone()),
        notices: wanted.notices,
        next: match next {
            Ok(change) => Next::Send(Box::new(Write {
                target: wanted.target,
                change,
                live: Some(Live {
                    identity,
                    content: wanted.content,
                }),
                after: None,
                checked: true,
            })),
            Err((state, reason)) => Next::Done(state, reason),
        },
    })
}

/// The server refuses its dry run until this operation created what the object needs.
fn starts_later(context: &Context<'_>, object: &Value, target: &Target) -> bool {
    if context.cluster.is_planned(object)
        || target
            .namespace
            .as_ref()
            .is_some_and(|namespace| context.new_namespaces.contains(namespace))
    {
        return true;
    }
    let account = text(object, "/spec/serviceAccountName");
    kind_of(object) == "Pod"
        && !account.is_empty()
        && context.material.desired.iter().any(|other| {
            kind_of(other) == "ServiceAccount"
                && text(other, "/metadata/name") == account
                && context
                    .cluster
                    .target(other)
                    .is_ok_and(|other| matches!(context.cluster.find(&other), Ok(None)))
        })
}

fn unwanted(context: &Context<'_>) -> Result<Vec<Draft>, AppError> {
    let kept = by_key(context, &context.material.desired);
    let mut objects = context.material.base.clone();
    sort_for_uninstall(&mut objects);
    let mut seen = BTreeSet::new();
    let mut drafts = Vec::new();
    for object in objects {
        match context.cluster.target(&object) {
            Ok(target) => {
                if !kept.contains_key(&target.key()) && seen.insert(target.key()) {
                    drafts.push(removal(context, object, target)?);
                }
            }
            Err(reason) => {
                let missing = context.cluster.is_missing(&object);
                drafts.push(Draft {
                    operation: PlanOperation::Delete,
                    target: named(&object, context.release.namespace),
                    shown: object,
                    before: None,
                    identity: None,
                    notices: Vec::new(),
                    next: if missing {
                        Next::Done(
                            Review::Unchanged,
                            "The cluster no longer serves this kind, so nothing is left to delete."
                                .into(),
                        )
                    } else {
                        Next::Done(Review::Unavailable, reason)
                    },
                });
            }
        }
    }
    Ok(drafts)
}

fn removal(context: &Context<'_>, object: Value, target: Target) -> Result<Draft, AppError> {
    let reference = target.reference();
    let mut draft = Draft {
        operation: PlanOperation::Delete,
        target: reference,
        shown: object,
        before: None,
        identity: None,
        notices: Vec::new(),
        next: Next::Done(Review::Unchanged, "It is already gone.".into()),
    };
    let live = match context.cluster.find(&target) {
        Ok(Some(live)) => live,
        Ok(None) => return Ok(draft),
        Err(reason) => {
            draft.next = Next::Done(Review::Unavailable, reason);
            return Ok(draft);
        }
    };
    let current = content(live)?;
    let identity = Identity::of(live)?;
    let marks = marks(&current, context.release);
    draft.before = Some(current.clone());
    draft.identity = Some(identity.clone());
    if is_kept(&draft.shown) || is_kept(&current) {
        draft.next = Next::Done(Review::Excluded, KEPT.into());
        return Ok(draft);
    }
    if let Marks::Other(release) = marks {
        let reason = format!("It belongs to Helm release {release} now, so it stays in place.");
        draft.next = Next::Done(Review::Excluded, reason);
        return Ok(draft);
    }
    if marks == Marks::Absent {
        draft
            .notices
            .push("It no longer has the ownership marks of this release.".into());
    }
    draft
        .notices
        .extend(loss(&target.resource.kind).map(str::to_owned));
    draft.next = Next::Send(Box::new(Write {
        target,
        change: Change::Delete,
        live: Some(Live {
            identity,
            content: current,
        }),
        after: None,
        checked: true,
    }));
    Ok(draft)
}

pub(super) const KEPT: &str =
    "Its helm.sh/resource-policy annotation is keep, so Helm leaves it in place.";

fn loss(kind: &str) -> Option<&'static str> {
    match kind {
        CRD => Some("This also deletes every object of its kind in the cluster."),
        "Namespace" => Some("This also deletes everything in the namespace."),
        "PersistentVolumeClaim" => Some("This can delete the data of the volume."),
        _ => None,
    }
}

async fn finish(
    context: &Context<'_>,
    id: String,
    draft: Draft,
) -> Result<(PlanItem, ReviewedItem), AppError> {
    let sensitive = context.sensitive;
    let mut after = None;
    let mut unchecked = false;
    let (review, reason, write) = match draft.next {
        Next::Done(review, reason) => (review, Some(sensitive.text(&reason)), None),
        Next::Send(mut write) => match write.examine(context.client).await? {
            Verdict::Refused(Refusal { state, reason }) => {
                (state, Some(sensitive.text(&reason)), None)
            }
            Verdict::Ready(answer) => {
                unchecked = !write.checked;
                if write.live.is_some() {
                    write.after.clone_from(&answer);
                }
                after = answer;
                if after.is_some() && after == draft.before {
                    (Review::Unchanged, Some(NO_CHANGE.to_owned()), None)
                } else {
                    if after.is_none() && draft.operation == PlanOperation::Create {
                        after = Some(draft.shown.clone());
                    }
                    (Review::Ready, None, Some(*write))
                }
            }
        },
    };
    let mut notices = draft.notices;
    let is_secret = draft.target.kind == "Secret" && draft.target.api_version == "v1";
    let redacted = |value: &Option<Value>| value.as_ref().map(|value| sensitive.object(value));
    let (hidden_before, hidden_after) = (redacted(&draft.before), redacted(&after));
    if review == Review::Ready
        && let (Some(before), Some(changed)) = (&draft.before, &after)
    {
        if is_secret {
            notices.extend(changed_keys(before, changed));
        } else if hidden_before == hidden_after {
            notices.push("Only values that are not shown change.".into());
        }
    }
    let shown = |value: &Option<Value>| value.as_ref().filter(|_| !is_secret).map(yaml).transpose();
    let partial_reason = if is_secret {
        Some(SECRET_NOTE)
    } else {
        unchecked.then_some(EARLY_NOTE)
    };
    let title = title(&draft.target);
    let item = PlanItem {
        id: id.clone(),
        operation: draft.operation,
        target: draft.target.clone(),
        review,
        reason: reason.clone(),
        effect: match draft.operation {
            PlanOperation::Create => format!("Create {title}."),
            PlanOperation::Delete => format!("Delete {title}."),
            _ => format!("Update {title}."),
        },
        uid: draft.identity.as_ref().map(|live| live.uid.clone()),
        resource_version: draft.identity.map(|live| live.resource_version),
        before_yaml: shown(&hidden_before)?,
        after_yaml: shown(&hidden_after)?,
        partial_reason: partial_reason.map(str::to_owned),
        managed_by: context.owner.clone(),
        origin: None,
        notices,
    };
    let reviewed = ReviewedItem {
        id,
        operation: draft.operation,
        target: draft.target,
        review,
        reason,
        before_record: false,
        write,
    };
    Ok((item, reviewed))
}

/// Names the keys of a Secret that change, and none of its values.
fn changed_keys(before: &Value, after: &Value) -> Option<String> {
    let data = |object: &Value| {
        object
            .get("data")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default()
    };
    let (before, after) = (data(before), data(after));
    let keys: BTreeSet<&str> = before
        .keys()
        .chain(after.keys())
        .filter(|key| before.get(*key) != after.get(*key))
        .map(String::as_str)
        .collect();
    let keys: Vec<_> = keys.into_iter().collect();
    (!keys.is_empty()).then(|| format!("Keys that change: {}.", keys.join(", ")))
}

pub(super) fn yaml(value: &Value) -> Result<String, AppError> {
    crate::commands::helpers::serialize_resource_value(
        value.clone(),
        crate::models::YamlViewMode::ApplyClean,
        crate::models::YamlEncoding::Yaml,
    )
}
