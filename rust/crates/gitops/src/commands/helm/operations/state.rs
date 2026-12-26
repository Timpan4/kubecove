//! What can be done with a release now, and why something cannot.
use super::{
    access::check_records,
    live::Cluster,
    objects::{parse_yaml, text},
    owners::{self, Owners},
    record::{RecordStore, StoredRecord, chart, config},
    renderer::Renderer,
    run_hooks,
    store::HelmRunRegistry,
};
use crate::commands::{
    ClusterAccess,
    helm::sensitive::Sensitive,
    helpers::{validate_namespace, validate_path_segment},
};
use crate::models::{
    AppError, AppErrorKind, HelmEngineStatus, HelmOperationAvailability, HelmOperationKind,
    HelmOperationState, HelmOperationStateRequest, HelmOperationTarget, HelmReleaseCondition,
    HelmReleaseRevision, HelmStorageKind,
};
use chrono::Utc;
use kube::Client;
use serde_json::Value;
use std::time::Duration;

/// Helm's own limit, which leaves room for the record's name.
const MAX_NAME: usize = 53;
const OBJECTS_LIMIT: Duration = Duration::from_hours(1);
/// Keeps a damaged record from blocking a rollback for years.
const MAX_HOOK_RUNS: u32 = 100;

pub(super) fn validate(target: &HelmOperationTarget) -> Result<(), AppError> {
    let invalid = |message: &str| Err(AppError::new(message, AppErrorKind::Validation));
    if target.cluster_context.trim().is_empty() {
        return invalid("Choose a cluster context.");
    }
    if target.namespace.is_empty() {
        return invalid("Enter the namespace of the release.");
    }
    validate_namespace(Some(&target.namespace))?;
    validate_path_segment(&target.name, "release name")?;
    let edge = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    let part = |part: &str| {
        part.bytes().next().is_some_and(edge)
            && part.bytes().last().is_some_and(edge)
            && part.bytes().all(|byte| edge(byte) || byte == b'-')
    };
    if target.name.len() > MAX_NAME || !target.name.split('.').all(part) {
        return invalid(
            "A release name has at most 53 lowercase letters, digits, dots and hyphens, and starts and ends with a letter or digit.",
        );
    }
    Ok(())
}

pub(super) fn is_pending(status: HelmReleaseCondition) -> bool {
    matches!(
        status,
        HelmReleaseCondition::PendingInstall
            | HelmReleaseCondition::PendingUpgrade
            | HelmReleaseCondition::PendingRollback
    )
}

fn unfinished(status: HelmReleaseCondition) -> &'static str {
    match status {
        HelmReleaseCondition::PendingInstall => "an unfinished install",
        HelmReleaseCondition::PendingRollback => "an unfinished rollback",
        _ => "an unfinished upgrade",
    }
}

/// How long any operation can go on: an hour for its objects and record, and for each run of a hook
/// the wait until its earlier object is gone and the wait for its result.
fn longest_operation(record: &StoredRecord) -> Duration {
    let release = record.release.as_ref().ok();
    let runs: usize = release
        .and_then(|release| release.get("hooks")?.as_array())
        .into_iter()
        .flatten()
        .map(|hook| hook["events"].as_array().map_or(1, Vec::len))
        .sum();
    let runs = u32::try_from(runs).unwrap_or(u32::MAX).min(MAX_HOOK_RUNS);
    OBJECTS_LIMIT + run_hooks::TIMEOUT * 2 * runs
}

/// Why a rollback cannot take over a release that an operation left unfinished. The age comes from
/// Kubernetes, because a record's own dates are written by whichever client made it.
fn takeover_blocks(latest: &StoredRecord, active: bool) -> Option<String> {
    let state = format!(
        "Revision {} is {}",
        latest.revision,
        unfinished(latest.status)
    );
    if active {
        return Some(format!(
            "{state}, and an operation of this session still works on it."
        ));
    }
    let Some(created) = latest.created else {
        return Some(format!("{state}, and it is not known since when."));
    };
    let free = created + longest_operation(latest);
    (Utc::now() < free).then(|| {
        format!(
            "{state}. A rollback is possible after {} UTC if it does not finish.",
            free.format("%Y-%m-%d %H:%M")
        )
    })
}

/// What a rollback has to say about the revision that it takes over.
pub(super) fn pending_notice(latest: &StoredRecord) -> Option<String> {
    is_pending(latest.status).then(|| {
        format!(
            "Revision {} is {}. Another Helm client can still be working on it. Roll back only when you know that none is.",
            latest.revision,
            unfinished(latest.status)
        )
    })
}

/// Why the history of the release rules the operation out. `active` says that a run of this session
/// still works on it.
pub(super) fn history_blocks(
    operation: HelmOperationKind,
    records: &[StoredRecord],
    target: &HelmOperationTarget,
    active: bool,
) -> Option<String> {
    let place = format!("{}/{}", target.namespace, target.name);
    let Some(latest) = records.last() else {
        return (operation != HelmOperationKind::Install)
            .then(|| format!("Release {place} does not exist."));
    };
    if operation == HelmOperationKind::Install {
        return Some(format!("Release {place} already exists."));
    }
    let revision = latest.revision;
    if let Err(reason) = &latest.release {
        return Some(format!(
            "The record of revision {revision} cannot be read. {reason}"
        ));
    }
    if operation == HelmOperationKind::Uninstall {
        return None;
    }
    if operation == HelmOperationKind::Rollback && records.len() < 2 {
        return Some("This release has no earlier revision.".into());
    }
    if is_pending(latest.status) {
        if operation == HelmOperationKind::Rollback {
            return takeover_blocks(latest, active);
        }
        return Some(format!(
            "Revision {revision} is {}. Wait for it, or check who started it.",
            unfinished(latest.status)
        ));
    }
    if latest.status == HelmReleaseCondition::Uninstalling {
        return Some(format!(
            "Revision {revision} is being uninstalled. Finish the uninstall first."
        ));
    }
    if operation == HelmOperationKind::Upgrade && latest.status == HelmReleaseCondition::Uninstalled
    {
        return Some(
            "This release is uninstalled and only its history is left. Roll back to an earlier revision, or remove the history.".into(),
        );
    }
    None
}

/// Why this record is no rollback target.
pub(super) fn target_blocks(record: &StoredRecord, current: i32) -> Option<String> {
    if record.revision == current {
        return Some("This is the current revision.".into());
    }
    if let Err(reason) = &record.release {
        return Some(format!("Its record cannot be read. {reason}"));
    }
    (is_pending(record.status)).then(|| format!("It is {}.", unfinished(record.status)))
}

pub(super) fn engine_blocks(
    operation: HelmOperationKind,
    engine: &HelmEngineStatus,
) -> Option<String> {
    (operation != HelmOperationKind::Uninstall && !engine.available)
        .then(|| "The Helm engine is not installed, so KubeCove can only uninstall.".into())
}

/// The record writes that the operation needs.
pub(super) fn record_verbs(operation: HelmOperationKind) -> &'static [&'static str] {
    match operation {
        HelmOperationKind::Uninstall => &["update", "delete"],
        _ => &["create", "update"],
    }
}

pub(super) async fn read(
    request: HelmOperationStateRequest,
    renderer: &dyn Renderer,
    runs: &HelmRunRegistry,
) -> Result<HelmOperationState, AppError> {
    let HelmOperationStateRequest {
        target,
        storage_kind,
        kubeconfig_env_var,
    } = request;
    validate(&target)?;
    let client = ClusterAccess::resolve(kubeconfig_env_var.as_deref())?
        .read_client(&target.cluster_context)
        .await?;
    let store = RecordStore::new(&client, storage_kind, &target);
    let (records, engine) = tokio::join!(store.list(), renderer.status());
    let records = records?;
    let latest = records.last();
    let release = latest.and_then(|latest| latest.release.as_ref().ok());
    let (owners, sensitive) = evidence(&client, release, &target.namespace).await?;
    let operations = availability(
        &client,
        &target,
        storage_kind,
        &records,
        &engine,
        runs.works_on(&target),
    )
    .await;
    let current = latest.map(|latest| latest.revision);
    Ok(HelmOperationState {
        status: latest.map_or(HelmReleaseCondition::NotInstalled, |latest| latest.status),
        status_message: latest.and_then(status_message),
        current_revision: current,
        revisions: records
            .iter()
            .rev()
            .map(|record| revision(record, current.unwrap_or_default(), sensitive.as_ref()))
            .collect(),
        values: release
            .zip(sensitive.as_ref())
            .map_or_else(Vec::new, |(release, sensitive)| {
                sensitive.list(&config(release))
            }),
        owners: owners.found,
        owners_gap: owners.gap,
        operations,
        engine,
        storage_kind,
        target,
    })
}

/// Without the stored objects nothing says which values are secret, so `Sensitive` is then absent and
/// no value is shown.
async fn evidence(
    client: &Client,
    release: Option<&Value>,
    namespace: &str,
) -> Result<(Owners, Option<Sensitive>), AppError> {
    let Some(release) = release else {
        return Ok((Owners::default(), None));
    };
    let objects = parse_yaml(text(release, "/manifest"))
        .and_then(|stored| hook_objects(release).map(|hooks| (stored, hooks)));
    let (stored, hooks) = match objects {
        Ok(objects) => objects,
        Err(error) => {
            let gap = format!(
                "{} So its owner and its values are not known.",
                error.message
            );
            let owners = Owners {
                found: Vec::new(),
                gap: Some(gap),
            };
            return Ok((owners, None));
        }
    };
    let named: Vec<&Value> = stored.iter().collect();
    let cluster = Cluster::read(client, &named, &[], namespace).await?;
    let live = cluster.values()?;
    let config = config(release);
    let sensitive = Sensitive::collect([&config], stored.iter().chain(&live).chain(&hooks));
    let gap = cluster.gap().map(|gap| sensitive.text(&gap));
    let owners = owners::find(client, stored.iter().chain(&live), gap).await;
    Ok((owners, Some(sensitive)))
}

/// A hook can be a Secret too.
fn hook_objects(release: &Value) -> Result<Vec<Value>, AppError> {
    let hooks = release.get("hooks").and_then(Value::as_array);
    let mut objects = Vec::new();
    for hook in hooks.into_iter().flatten() {
        objects.extend(parse_yaml(text(hook, "/manifest"))?);
    }
    Ok(objects)
}

async fn availability(
    client: &Client,
    target: &HelmOperationTarget,
    storage: HelmStorageKind,
    records: &[StoredRecord],
    engine: &HelmEngineStatus,
    active: bool,
) -> Vec<HelmOperationAvailability> {
    let operations: &[HelmOperationKind] = if records.is_empty() {
        &[HelmOperationKind::Install]
    } else {
        &[
            HelmOperationKind::Upgrade,
            HelmOperationKind::Rollback,
            HelmOperationKind::Uninstall,
        ]
    };
    let mut answers = Vec::new();
    for &operation in operations {
        let reason = match history_blocks(operation, records, target, active)
            .or_else(|| engine_blocks(operation, engine))
        {
            Some(reason) => Some(reason),
            None => check_records(client, record_verbs(operation), storage, &target.namespace)
                .await
                .err()
                .map(|refusal| refusal.reason),
        };
        answers.push(HelmOperationAvailability {
            operation,
            available: reason.is_none(),
            blocked_reason: reason,
        });
    }
    answers
}

fn status_message(latest: &StoredRecord) -> Option<String> {
    let revision = latest.revision;
    match latest.status {
        status if is_pending(status) => Some(format!(
            "Revision {revision} is {}. Another client can still be working on it.",
            unfinished(status)
        )),
        HelmReleaseCondition::Uninstalling => Some(format!(
            "The uninstall of revision {revision} did not finish. Another client can still be working on it."
        )),
        HelmReleaseCondition::Uninstalled => {
            Some("The objects are uninstalled and the history was kept.".into())
        }
        HelmReleaseCondition::Failed => Some(format!(
            "Revision {revision} failed, so some of its objects can be missing or old."
        )),
        _ => None,
    }
}

fn revision(
    record: &StoredRecord,
    current: i32,
    sensitive: Option<&Sensitive>,
) -> HelmReleaseRevision {
    let release = record.release.as_ref().ok();
    let known = |pointer: &str| {
        release
            .map(|release| text(release, pointer))
            .filter(|text| !text.is_empty())
    };
    HelmReleaseRevision {
        revision: record.revision,
        status: record.status,
        chart: release.and_then(chart),
        updated_at: known("/info/last_deployed").map(str::to_owned),
        description: known("/info/description")
            .zip(sensitive)
            .map(|(text, sensitive)| sensitive.text(text)),
        rollback_blocked_reason: target_blocks(record, current),
    }
}
