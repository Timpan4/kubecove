//! The hooks that an operation runs. A review can show and check them, but not what they do.
use super::{
    access::{Access, Refusal},
    items::yaml,
    live::{self, Cluster},
    material::HookSource,
    objects::{
        CRD, READ_CONCURRENCY, Release, Target, is_own_hook, kind_of, located, named, parse_yaml,
        text,
    },
    record::StoredRecord,
    write::{Change, Identity, Verdict, Write, content},
};
use crate::commands::helm::sensitive::Sensitive;
use crate::models::{AppError, HelmHookEffect, HelmHookEvent, HelmOperationKind};
use futures_util::{StreamExt as _, TryStreamExt as _, stream};
use kube::{Client, api::DynamicObject};
use serde_json::Value;

pub(super) struct ReviewedHook {
    pub(super) id: String,
    pub(super) event: HelmHookEvent,
    /// Its place in `hooks` of the release record.
    pub(super) index: usize,
    pub(super) policies: Policies,
    pub(super) waits: Waits,
    /// The object of this release that an earlier run left under its name. The run deletes it.
    pub(super) existing: Option<Identity>,
    /// A stored revision of the release lists the existing object as a hook. The records are bound
    /// to the review, so this stays true until the run.
    pub(super) recorded: bool,
    pub(super) write: Write,
}

/// When Helm deletes the hook object.
pub(super) struct Policies {
    pub(super) before: bool,
    pub(super) succeeded: bool,
    pub(super) failed: bool,
}

/// What shows that the hook is done.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Waits {
    Job,
    Pod,
    /// Any other kind is done when it exists.
    Nothing,
}

/// The events before and after the objects change.
pub(super) fn events(operation: HelmOperationKind) -> [(HelmHookEvent, &'static str); 2] {
    match operation {
        HelmOperationKind::Install => [
            (HelmHookEvent::PreInstall, "pre-install"),
            (HelmHookEvent::PostInstall, "post-install"),
        ],
        HelmOperationKind::Upgrade => [
            (HelmHookEvent::PreUpgrade, "pre-upgrade"),
            (HelmHookEvent::PostUpgrade, "post-upgrade"),
        ],
        HelmOperationKind::Rollback => [
            (HelmHookEvent::PreRollback, "pre-rollback"),
            (HelmHookEvent::PostRollback, "post-rollback"),
        ],
        HelmOperationKind::Uninstall => [
            (HelmHookEvent::PreDelete, "pre-delete"),
            (HelmHookEvent::PostDelete, "post-delete"),
        ],
    }
}

pub(super) fn runs_first(event: HelmHookEvent) -> bool {
    matches!(
        event,
        HelmHookEvent::PreInstall
            | HelmHookEvent::PreUpgrade
            | HelmHookEvent::PreRollback
            | HelmHookEvent::PreDelete
    )
}

/// The hooks of both events in the order they run.
pub(super) fn selected(
    hooks: &[HookSource],
    operation: HelmOperationKind,
) -> Vec<(HelmHookEvent, &HookSource)> {
    let mut selected = Vec::new();
    for (event, name) in events(operation) {
        let mut of_event: Vec<_> = hooks
            .iter()
            .filter(|hook| strings(&hook.record, "events").any(|event| event == name))
            .collect();
        of_event.sort_by_key(|hook| (weight(hook), text(&hook.record, "/name")));
        selected.extend(of_event.into_iter().map(|hook| (event, hook)));
    }
    selected
}

fn strings<'a>(record: &'a Value, field: &str) -> impl Iterator<Item = &'a str> {
    record
        .get(field)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

fn weight(hook: &HookSource) -> i32 {
    hook.record
        .get("weight")
        .and_then(Value::as_i64)
        .and_then(|weight| i32::try_from(weight).ok())
        .unwrap_or_default()
}

fn policies(hook: &HookSource) -> Policies {
    let has = |name: &str| strings(&hook.record, "delete_policies").any(|policy| policy == name);
    if super::objects::kind_of(&hook.object) == CRD {
        // Helm never deletes a CRD hook, because that deletes every object of its kind.
        return Policies {
            before: false,
            succeeded: false,
            failed: false,
        };
    }
    let none = strings(&hook.record, "delete_policies").next().is_none();
    Policies {
        before: none || has("before-hook-creation"),
        succeeded: has("hook-succeeded"),
        failed: has("hook-failed"),
    }
}

impl Policies {
    fn cleanup(&self) -> String {
        let times: Vec<_> = [
            (self.before, "before the next run"),
            (self.succeeded, "after it succeeds"),
            (self.failed, "after it fails"),
        ]
        .into_iter()
        .filter_map(|(set, time)| set.then_some(time))
        .collect();
        match times.as_slice() {
            [] => "It stays in the cluster.".into(),
            [rest @ .., last] if !rest.is_empty() => {
                format!("Deleted {} and {last}.", rest.join(", "))
            }
            [only, ..] => format!("Deleted {only}."),
        }
    }

    fn any(&self) -> bool {
        self.before || self.succeeded || self.failed
    }
}

/// Without a reviewed hook when Kubernetes would refuse it.
pub(super) async fn review(
    client: &Client,
    cluster: &Cluster,
    selected: &[(HelmHookEvent, &HookSource)],
    release: Release<'_>,
    records: &[StoredRecord],
    starts_later: bool,
    sensitive: &Sensitive,
) -> Result<Vec<(HelmHookEffect, Option<ReviewedHook>)>, AppError> {
    stream::iter(0..selected.len())
        .map(|index| async move {
            let (event, source) = selected[index];
            let id = format!("hook-{}", index + 1);
            let checked = prepare(
                client,
                cluster,
                &id,
                event,
                source,
                release,
                records,
                starts_later,
            )
            .await?;
            let (reviewed, reason) = match checked {
                Ok(reviewed) => (Some(reviewed), None),
                Err(reason) => (None, Some(sensitive.text(&reason))),
            };
            let time = if runs_first(event) {
                "before the objects change"
            } else {
                "after the objects changed"
            };
            let effect = HelmHookEffect {
                id,
                event,
                target: reviewed.as_ref().map_or_else(
                    || named(&source.object, release.namespace),
                    |hook| hook.write.target.reference(),
                ),
                weight: weight(source),
                cleanup: cleanup(source, reviewed.as_ref()),
                effect: effect(&source.object, time),
                manifest_yaml: yaml(&sensitive.object(&source.object))?,
                blocked_reason: reason,
            };
            Ok::<_, AppError>((effect, reviewed))
        })
        .buffered(READ_CONCURRENCY)
        .try_collect()
        .await
}

/// Every deletion that the policies of the hook can cause.
fn cleanup(source: &HookSource, reviewed: Option<&ReviewedHook>) -> String {
    let later = policies(source).cleanup();
    match reviewed.filter(|hook| hook.existing.is_some()) {
        Some(hook) => format!(
            "Deletes the existing {} of this release first. {}",
            hook.write.target.title(),
            later.replacen("Deleted", "The new object is deleted", 1)
        ),
        None => later,
    }
}

fn effect(object: &Value, time: &str) -> String {
    if waits(object) == Waits::Nothing {
        format!("Created {time}.")
    } else {
        format!("Runs {time}. What its containers do is not known before they run.")
    }
}

fn waits(object: &Value) -> Waits {
    match (text(object, "/apiVersion"), super::objects::kind_of(object)) {
        ("batch/v1", "Job") => Waits::Job,
        ("v1", "Pod") => Waits::Pod,
        _ => Waits::Nothing,
    }
}

/// Whether a stored revision of the release has a hook with this group, kind, namespace and name.
fn is_recorded(records: &[StoredRecord], target: &Target, release: Release<'_>) -> bool {
    let is_target = |object: &Value| {
        let group = text(object, "/apiVersion")
            .split_once('/')
            .map_or("", |(group, _)| group);
        let namespace = match text(object, "/metadata/namespace") {
            "" => release.namespace,
            namespace => namespace,
        };
        group == target.resource.group
            && kind_of(object) == target.resource.kind
            && text(object, "/metadata/name") == target.name
            && target
                .namespace
                .as_deref()
                .is_none_or(|wanted| wanted == namespace)
    };
    records
        .iter()
        .filter_map(|record| record.release.as_ref().ok()?.get("hooks")?.as_array())
        .flatten()
        // A hook that cannot be read proves nothing.
        .filter_map(|hook| parse_yaml(text(hook, "/manifest")).ok())
        .flatten()
        .any(|object| is_target(&object))
}

async fn prepare(
    client: &Client,
    cluster: &Cluster,
    id: &str,
    event: HelmHookEvent,
    source: &HookSource,
    release: Release<'_>,
    records: &[StoredRecord],
    starts_later: bool,
) -> Result<Result<ReviewedHook, String>, AppError> {
    let target = match cluster.target(&source.object) {
        Ok(target) => target,
        Err(reason) => return Ok(Err(reason)),
    };
    let live = match cluster.find(&target) {
        Ok(live) => live,
        Err(reason) => return Ok(Err(reason)),
    };
    let existing = live.map(Identity::of).transpose()?;
    let policies = policies(source);
    if existing.is_some() && !policies.before {
        return Ok(Err(format!(
            "{} already exists, and the chart does not delete it before it runs again.",
            target.title()
        )));
    }
    let recorded = live.is_some() && is_recorded(records, &target, release);
    if let Some(live) = live
        && !is_own_hook(&content(live)?, &target, release, recorded)
    {
        return Ok(Err(format!(
            "{} already exists, and its labels and annotations do not show that it is from this release. The hook would delete it.",
            target.title()
        )));
    }
    let hook = ReviewedHook {
        id: id.to_owned(),
        event,
        index: source.index,
        policies,
        waits: waits(&source.object),
        write: Write {
            change: match &source.yaml {
                Some(yaml) => Change::CreateYaml(yaml.clone()),
                None => Change::Create(located(&source.object, &target)),
            },
            live: None,
            after: None,
            // Its name is taken until the run deletes the earlier object. A post hook can need
            // objects that this operation creates, and a Pod its ServiceAccount.
            checked: existing.is_none()
                && !starts_later
                && !cluster.is_planned(&source.object)
                && runs_first(event)
                && text(&source.object, "/spec/serviceAccountName").is_empty(),
            target,
        },
        existing,
        recorded,
    };
    Ok(match hook.examine(client).await? {
        Ok(()) => Ok(hook),
        Err(refusal) => Err(refusal.reason),
    })
}

impl ReviewedHook {
    /// Permission for all that the run does with the hook, and the dry run where one is possible.
    pub(super) async fn examine(&self, client: &Client) -> Result<Result<(), Refusal>, AppError> {
        let mut verbs = Vec::new();
        if self.policies.any() {
            verbs.push("delete");
        }
        if self.waits != Waits::Nothing || self.policies.any() {
            verbs.push("get");
        }
        for verb in verbs {
            let access = Access::new(verb, &self.write.target);
            if let Err(mut refusal) = access.check(client).await {
                refusal.reason.push('.');
                return Ok(Err(refusal));
            }
        }
        Ok(match self.write.examine(client).await? {
            Verdict::Ready(_) => Ok(()),
            Verdict::Refused(refusal) => Err(refusal),
        })
    }

    /// The object under the hook's name must still be the one from the review.
    pub(super) async fn is_as_reviewed(
        &self,
        client: &Client,
        release: Release<'_>,
    ) -> Result<bool, AppError> {
        match live::get(client, &self.write.target).await? {
            Some(live) => self.is_reviewed(&live, release),
            None => Ok(self.existing.is_none()),
        }
    }

    /// Whether `live` is the reviewed object and still shows that it is from the release. A Job of
    /// an earlier run can still get status updates, so its `resourceVersion` does not count.
    pub(super) fn is_reviewed(
        &self,
        live: &DynamicObject,
        release: Release<'_>,
    ) -> Result<bool, AppError> {
        let uid = Identity::of(live)?.uid;
        Ok(self.existing.as_ref().is_some_and(|known| known.uid == uid)
            && is_own_hook(&content(live)?, &self.write.target, release, self.recorded))
    }
}
