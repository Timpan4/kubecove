//! Runs a confirmed Plan item by item. Each item is checked again against its review and then sent
//! once. Only an eviction that Kubernetes refused is tried again.

use super::{
    ReviewedPlan,
    checks::is_secret,
    sealed,
    store::{ItemResult, RunHandle},
    write::{Change, Permission, Write},
};
use crate::commands::{
    ClusterAccess, address_secrets,
    helpers::write_outcome::{not_stored, plain_error, status_code},
};
use crate::models::{
    AppError, AppErrorKind, PlanFailurePolicy, PlanItemOutcomeState as Outcome, PlanOperation,
};
use kube::{
    Client,
    api::{DynamicObject, ObjectMeta},
};
use std::time::Duration;
use tokio::time::Instant;

const EVICTION_RETRY: Duration = Duration::from_secs(5);
const POD_POLL: Duration = Duration::from_secs(2);
/// A new namespace gets its default `ServiceAccount` a moment after it is created.
const NEW_NAMESPACE_TRIES: u32 = 10;
const NEW_NAMESPACE_RETRY: Duration = Duration::from_secs(1);

/// `Err` ends the item before its write.
type Step<T> = Result<T, ItemResult>;

pub(super) async fn execute(plan: ReviewedPlan, run: RunHandle) {
    for (index, item) in plan.items.iter().enumerate() {
        let Some(write) = &item.write else { continue };
        if !run.begin_item(index) {
            break;
        }
        let step = Box::pin(async {
            match &write.change {
                Change::Evict {
                    uid, pod_timeout, ..
                } => evict(&plan, write, uid, *pod_timeout, &run, index).await,
                _ => change(&plan, write, item.operation, &run).await,
            }
        });
        let mut result = step.await.unwrap_or_else(|ended| ended);
        result.message = result.message.map(|message| {
            address_secrets::hide_in_error(&item.target.api_version, &item.target.kind, message)
        });
        let stops = result.stops_plan
            || result.state == Outcome::Unconfirmed
            || (result.state == Outcome::Failed
                && (item.required || plan.on_failure == PlanFailurePolicy::Stop));
        run.settle(index, result);
        if stops {
            break;
        }
    }
    // Dropping `run` finishes it.
}

async fn change(
    plan: &ReviewedPlan,
    write: &Write,
    operation: PlanOperation,
    run: &RunHandle,
) -> Step<ItemResult> {
    let client = connect(plan).await?;
    check_live(&client, write).await?;
    let after = dry_run(&client, write, run).await?;
    if operation == PlanOperation::Cordon && !super::cordoned(after.as_ref()) {
        return Err(failed("The server dry run did not cordon the Node."));
    }
    if let (Some(reviewed), Some(after)) = (write.reviewed_after(), &after) {
        let value = write
            .after_value(after)
            .map_err(|error| failed(error.message))?;
        if value != *reviewed {
            return Err(failed(
                "The server dry run changed since the review. Review the Plan again.",
            ));
        }
    }
    if !write.spares_other_managers(after.as_ref()) {
        return Err(failed(
            "Another field manager owns fields that this change sets. Review the Plan again.",
        ));
    }
    authorize(&client, write, run).await?;
    let sent = if let Change::Sealed(sealed) = &write.change {
        let body = (sealed.build)(client.clone())
            .await
            .and_then(|values| sealed.body(values))
            .map_err(|error| failed(error.message))?;
        // Reading the credential took a moment.
        session_lives(run)?;
        sealed.write(&client, write, &body).await
    } else {
        let object = write.send(&client, false).await;
        if operation == PlanOperation::Cordon
            && let Ok(node) = &object
            && !super::cordoned(node.as_ref())
        {
            return Err(failed(
                "Kubernetes accepted the patch but did not cordon the Node. No Pods were evicted.",
            ));
        }
        object.map(|object| object.and_then(|object| object.metadata.uid))
    };
    match sent {
        Ok(uid) => Ok(ItemResult {
            uid,
            message: matches!(write.change, Change::Delete { .. })
                .then(|| "Kubernetes accepted the deletion. Finalizers can delay it.".into()),
            ..ended(Outcome::Applied, None)
        }),
        Err(error) => Err(refused(error, &write.change)),
    }
}

/// Builds a client for this item alone, bound to the reviewed connection.
async fn connect(plan: &ReviewedPlan) -> Step<Client> {
    bound_client(plan).await.map_err(|error| ItemResult {
        stops_plan: true,
        ..failed(error.message)
    })
}

pub(super) async fn bound_client(plan: &ReviewedPlan) -> Result<Client, AppError> {
    let access = ClusterAccess::resolve(plan.kubeconfig_env_var.as_deref())?;
    if access.source_key() != plan.source_key {
        return Err(AppError::new(
            "The kubeconfig source changed since the review. Review the Plan again.",
            AppErrorKind::Validation,
        ));
    }
    access
        .confirmed_operation_client_bound(&plan.cluster_context, &plan.connection_fingerprint)
        .await
}

/// The object must still be the reviewed one. A create is not bound to a live object.
async fn check_live(client: &Client, write: &Write) -> Step<()> {
    let Some(identity) = write.identity() else {
        return Ok(());
    };
    let Some(live) = read(client, write).await? else {
        return Err(if matches!(write.change, Change::Delete { .. }) {
            ended(
                Outcome::Unchanged,
                Some("The object was already gone. Nothing was sent."),
            )
        } else {
            failed("The object no longer exists.")
        });
    };
    if live.uid.as_deref() != Some(identity.uid.as_str()) {
        return Err(failed(
            "Another object with this name replaced the reviewed one.",
        ));
    }
    if live.resource_version.as_deref() != Some(identity.resource_version.as_str()) {
        return Err(failed(CHANGED));
    }
    if let Change::Delete {
        registration: Some(reviewed),
        ..
    } = &write.change
        && sealed::registration(&live) != Some(reviewed.as_str())
    {
        return Err(failed(
            "The Secret no longer registers the reviewed repository or cluster in Argo CD.",
        ));
    }
    Ok(())
}

/// Reads the metadata only, so the values of a Secret stay on the server.
async fn read(client: &Client, write: &Write) -> Step<Option<ObjectMeta>> {
    let live = if is_secret(&write.resource) {
        sealed::metadata(client, write).await
    } else {
        let live = write.api(client).get_metadata_opt(&write.name).await;
        live.map(|live| live.map(|live| live.metadata))
    };
    live.map_err(|error| failed(plain_error(error).message))
}

async fn dry_run(client: &Client, write: &Write, run: &RunHandle) -> Step<Option<DynamicObject>> {
    // The review could not check an object in a namespace that this Plan creates.
    let unchecked = matches!(write.change, Change::Create { after: None, .. });
    let mut tries = if unchecked { NEW_NAMESPACE_TRIES } else { 1 };
    loop {
        tries -= 1;
        match write.send(client, true).await {
            Ok(after) => return Ok(after),
            Err(error) => {
                let too_early = tries > 0 && matches!(status_code(&error), Some(403 | 404));
                let reason = refusal(error, &write.change);
                if !too_early || !run.pause(NEW_NAMESPACE_RETRY).await {
                    return Err(failed(reason));
                }
            }
        }
    }
}

/// The last checks before the write: permission, and that the session still lives.
async fn authorize(client: &Client, write: &Write, run: &RunHandle) -> Step<()> {
    match write.permission(client).await {
        Permission::Allowed => {}
        Permission::Denied(reason) | Permission::Unknown(reason) => return Err(failed(reason)),
    }
    session_lives(run)
}

fn session_lives(run: &RunHandle) -> Step<()> {
    if run.session_ended() {
        return Err(failed("The session ended before the change was sent."));
    }
    Ok(())
}

enum Eviction {
    Accepted,
    /// Kubernetes refused it for now, so it may be tried again.
    Refused(String),
    /// Something else already deletes the Pod. Nothing was sent.
    AlreadyTerminating,
}

async fn evict(
    plan: &ReviewedPlan,
    write: &Write,
    uid: &str,
    timeout: Duration,
    run: &RunHandle,
    index: usize,
) -> Step<ItemResult> {
    let seconds = timeout.as_secs();
    let deadline = Instant::now() + timeout;
    let (client, eviction) = loop {
        let client = connect(plan).await?;
        match try_evict(&client, write, uid, run).await? {
            Eviction::Refused(reason) => {
                if Instant::now() + EVICTION_RETRY > deadline {
                    return Err(failed(format!(
                        "The Pod was not evicted. Kubernetes refused it for {seconds} seconds: {reason}"
                    )));
                }
                run.progress(index, format!("Waiting to evict the Pod. {reason}"));
                if !run.pause(EVICTION_RETRY).await {
                    return Err(failed(format!(
                        "The Pod was not evicted. The Plan was stopped while Kubernetes refused it: {reason}"
                    )));
                }
            }
            eviction => break (client, eviction),
        }
    };

    run.progress(index, "Waiting for the Pod to stop.".into());
    let gone = wait_until_gone(&client, write, uid, timeout, run).await;
    Ok(match (eviction, gone) {
        (Eviction::AlreadyTerminating, true) => ended(
            Outcome::Unchanged,
            Some("The Pod was already being deleted and is gone now. Nothing was sent."),
        ),
        (Eviction::AlreadyTerminating, false) => failed(format!(
            "The Pod was already being deleted, but it was still there after {seconds} seconds."
        )),
        (_, true) => ended(Outcome::Applied, Some("The Pod was evicted and is gone.")),
        (_, false) if run.session_ended() => ended(
            Outcome::Unconfirmed,
            Some("Kubernetes accepted the eviction. The session ended before the Pod was gone."),
        ),
        (_, false) => unconfirmed(format!(
            "Kubernetes accepted the eviction, but the Pod was not seen to stop within {seconds} seconds. KubeCove does not send it again."
        )),
    })
}

/// One attempt with every check of its own, because a refused eviction can wait for a long time.
async fn try_evict(client: &Client, write: &Write, uid: &str, run: &RunHandle) -> Step<Eviction> {
    let live = read(client, write).await?;
    let Some(pod) = live.filter(|pod| pod.uid.as_deref() == Some(uid)) else {
        return Err(pod_gone());
    };
    if pod.deletion_timestamp.is_some() {
        return Ok(Eviction::AlreadyTerminating);
    }
    match write.send(client, true).await {
        Ok(_) => {}
        Err(error) if status_code(&error) == Some(429) => {
            return Ok(Eviction::Refused(plain_error(error).message));
        }
        Err(error) => return Err(failed(refusal(error, &write.change))),
    }
    authorize(client, write, run).await?;
    match write.send(client, false).await {
        Ok(_) => Ok(Eviction::Accepted),
        Err(error) if status_code(&error) == Some(429) => {
            Ok(Eviction::Refused(plain_error(error).message))
        }
        Err(error) if status_code(&error) == Some(404) => Err(pod_gone()),
        Err(error) => Err(refused(error, &write.change)),
    }
}

/// Looks for the exact UID, because a `StatefulSet` reuses the name. A failed read proves nothing.
async fn wait_until_gone(
    client: &Client,
    write: &Write,
    uid: &str,
    timeout: Duration,
    run: &RunHandle,
) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if let Ok(live) = write.api(client).get_opt(&write.name).await
            && live.is_none_or(|pod| pod.metadata.uid.as_deref() != Some(uid))
        {
            return true;
        }
        if Instant::now() >= deadline || !run.pause_in_flight(POD_POLL).await {
            return false;
        }
    }
}

const CHANGED: &str = "The object changed since the review. Review the Plan again.";

/// What the error on a live write leaves open.
fn refused(error: kube::Error, change: &Change) -> ItemResult {
    if not_stored(&error) {
        failed(refusal(error, change))
    } else {
        unconfirmed(
            "The answer from Kubernetes was lost, so this change may or may not be stored. KubeCove does not send it again. Check the object before you start a new Plan.",
        )
    }
}

fn refusal(error: kube::Error, change: &Change) -> String {
    let conflict = status_code(&error) == Some(409);
    let error = plain_error(error);
    if !conflict || error.kind == AppErrorKind::FieldManagerConflict {
        return error.message;
    }
    if change.creates() {
        "An object with this name exists now. It was not changed.".into()
    } else {
        CHANGED.into()
    }
}

fn pod_gone() -> ItemResult {
    ended(
        Outcome::Unchanged,
        Some("The reviewed Pod no longer exists, so there was nothing to evict."),
    )
}

fn failed(message: impl Into<String>) -> ItemResult {
    ItemResult {
        message: Some(message.into()),
        ..ended(Outcome::Failed, None)
    }
}

fn unconfirmed(message: impl Into<String>) -> ItemResult {
    ItemResult {
        message: Some(message.into()),
        ..ended(Outcome::Unconfirmed, None)
    }
}

fn ended(state: Outcome, message: Option<&str>) -> ItemResult {
    ItemResult {
        state,
        message: message.map(str::to_owned),
        uid: None,
        stops_plan: false,
    }
}
