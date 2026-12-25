//! Sends the reviewed writes one by one. Nothing is rendered, merged or decided again here, no write
//! is sent twice without proof that Kubernetes refused it, and nothing is rolled back.
use super::{
    ReviewedHelmOperation, crds,
    hooks::runs_first,
    items::KEPT,
    live,
    objects::is_kept,
    recheck::bound_client,
    run_hooks::HookRunner,
    run_record::LiveRecord,
    store::{Ending, RunHandle, Step, StepResult},
    write::{CHANGED, Change, Identity, Write, content},
};
use crate::models::{AppErrorKind, HelmOperationKind, PlanItemOutcomeState as Outcome};
use kube::Client;
use kubecove_kube::commands::helpers::write_outcome::{not_stored, plain_error, status_code};
use serde_json::Value;
use std::time::Duration;

/// A new namespace gets its default `ServiceAccount`, and a new CRD its API, a moment later.
const EARLY_TRIES: u32 = 10;
const EARLY_RETRY: Duration = Duration::from_secs(1);
/// A controller can update the status between the read and the write.
const CONFLICT_TRIES: u32 = 3;
const CRD_POLL: Duration = Duration::from_secs(1);
const CRD_TRIES: u32 = 60;

pub(super) const LOST: &str = "The answer from Kubernetes was lost, so the change may or may not be stored. KubeCove does not send it again.";

pub(super) async fn execute(reviewed: ReviewedHelmOperation, run: RunHandle) {
    let message = Box::pin(all(&reviewed, &run)).await;
    run.conclude(message);
}

async fn all(op: &ReviewedHelmOperation, run: &RunHandle) -> String {
    if let Err(ending) = Box::pin(items(op, run, true)).await {
        return match ending {
            Ending::Failed | Ending::HookFailed => {
                "The namespace was not created, so nothing else was started."
            }
            Ending::Unconfirmed => {
                "The namespace is unconfirmed, so nothing else was started. Check it before you start a new review."
            }
            Ending::Stopped => "Stopped before the release was recorded.",
            Ending::SessionEnded => "The session ended before the release was recorded.",
        }
        .into();
    }
    // The record comes first, because it keeps two clients from working on one release.
    let mut record = LiveRecord::new(op, run);
    if let Err(message) = Box::pin(record.open()).await {
        return message;
    }
    let mut hooks = HookRunner::new(op, run);
    let ended = Box::pin(steps(op, run, &mut hooks)).await;
    Box::pin(record.close(ended, &hooks.runs)).await
}

async fn steps(
    op: &ReviewedHelmOperation,
    run: &RunHandle,
    hooks: &mut HookRunner<'_>,
) -> Result<(), Ending> {
    if op.crds.iter().any(|crd| crd.write.is_some()) {
        run.say("Creating the CRDs.");
        create_crds(op, run).await?;
    }
    if op.hooks.iter().any(|hook| runs_first(hook.event)) {
        run.say("Running the hooks before the objects change.");
        Box::pin(hooks.run(true)).await?;
    }
    run.say(if op.operation == HelmOperationKind::Uninstall {
        "Deleting the objects."
    } else {
        "Changing the objects."
    });
    Box::pin(items(op, run, false)).await?;
    if op.hooks.iter().any(|hook| !runs_first(hook.event)) {
        run.say("Running the hooks after the objects changed.");
        Box::pin(hooks.run(false)).await?;
    }
    // A stop that nothing was left to obey does not change the result.
    if run.session_ended() {
        return Err(Ending::SessionEnded);
    }
    Ok(())
}

async fn items(
    op: &ReviewedHelmOperation,
    run: &RunHandle,
    before_record: bool,
) -> Result<(), Ending> {
    for (index, item) in op.items.iter().enumerate() {
        let Some(write) = &item.write else { continue };
        if item.before_record != before_record {
            continue;
        }
        let step = Step::Item(index);
        run.begin(step)?;
        let result = Box::pin(change(op, write, run)).await;
        settle(run, step, result)?;
    }
    Ok(())
}

/// Records the result and says whether the next step may start.
fn settle(run: &RunHandle, step: Step, result: StepResult) -> Result<(), Ending> {
    let state = result.state;
    run.settle(step, result);
    match state {
        Outcome::Failed => Err(Ending::Failed),
        Outcome::Unconfirmed => Err(Ending::Unconfirmed),
        _ => Ok(()),
    }
}

async fn create_crds(op: &ReviewedHelmOperation, run: &RunHandle) -> Result<(), Ending> {
    let mut created = Vec::new();
    let mut ended = Ok(());
    for (index, crd) in op.crds.iter().enumerate() {
        let Some(write) = &crd.write else { continue };
        let step = Step::Crd(index);
        ended = run.begin(step);
        if ended.is_err() {
            break;
        }
        let result = match crds::refusal(write) {
            Some(reason) => StepResult::failed(reason),
            None => Box::pin(change(op, write, run)).await,
        };
        if result.state == Outcome::Applied {
            run.progress(step, "Waiting for Kubernetes to serve the CRD.");
            created.push((step, write, result));
            continue;
        }
        ended = settle(run, step, result);
        if ended.is_err() {
            break;
        }
    }
    // Every created CRD gets its result, also when nothing needs its API any more.
    for (step, write, result) in created {
        let result = if ended.is_ok() {
            established(op, write, run).await
        } else {
            result
        };
        ended = ended.and(settle(run, step, result));
    }
    ended
}

async fn established(op: &ReviewedHelmOperation, write: &Write, run: &RunHandle) -> StepResult {
    let client = match connect(op).await {
        Ok(client) => client,
        Err(result) => return result,
    };
    for _ in 0..CRD_TRIES {
        if let Ok(Some(live)) = live::get(&client, &write.target).await
            && condition(&live.data, "Established").is_some()
        {
            return StepResult::applied(live.metadata.uid);
        }
        if !run.pause(CRD_POLL).await {
            return StepResult::new(
                Outcome::Unconfirmed,
                "The CRD was created. The session ended before Kubernetes served it.",
            );
        }
    }
    StepResult::failed("The CRD was created, but Kubernetes did not serve it within 60 seconds.")
}

/// The reason of a condition that is true.
pub(super) fn condition<'a>(data: &'a Value, kind: &str) -> Option<&'a str> {
    data.pointer("/status/conditions")?
        .as_array()?
        .iter()
        .find(|condition| condition["type"] == kind && condition["status"] == "True")
        .map(|condition| condition["reason"].as_str().unwrap_or_default())
}

/// A client for this step alone, bound to the reviewed connection.
pub(super) async fn connect(op: &ReviewedHelmOperation) -> Result<Client, StepResult> {
    bound_client(op)
        .await
        .map_err(|error| StepResult::failed(op.sensitive.text(&error.message)))
}

async fn change(op: &ReviewedHelmOperation, write: &Write, run: &RunHandle) -> StepResult {
    let client = match connect(op).await {
        Ok(client) => client,
        Err(result) => return result,
    };
    let mut early = if write.checked { 1 } else { EARLY_TRIES };
    let mut conflicts = CONFLICT_TRIES;
    loop {
        let identity = match current(op, write, &client).await {
            Ok(identity) => identity,
            Err(result) => return result,
        };
        if run.session_ended() {
            return StepResult::failed("The session ended before the change was sent.");
        }
        let error = match write.send(&client, identity.as_ref(), false).await {
            Ok(object) => {
                let mut result = StepResult::applied(object.and_then(|object| object.metadata.uid));
                if matches!(write.change, Change::Delete) {
                    result.message =
                        Some("Kubernetes accepted the deletion. Finalizers can delay it.".into());
                }
                return result;
            }
            Err(error) => error,
        };
        if !not_stored(&error) {
            return StepResult::new(Outcome::Unconfirmed, LOST);
        }
        // From here on Kubernetes refused the request, so another one is no repeated write.
        let code = status_code(&error);
        if matches!(write.change, Change::Delete) && code == Some(404) {
            return StepResult::new(Outcome::Unchanged, GONE);
        }
        if early > 1 && matches!(code, Some(403 | 404)) {
            early -= 1;
            if run.pause(EARLY_RETRY).await {
                continue;
            }
            return StepResult::failed("The session ended before the change was sent.");
        }
        if write.live.is_some()
            && conflicts > 1
            && code == Some(409)
            && !matches!(write.change, Change::Delete)
            && !is_ownership_conflict(&error)
        {
            conflicts -= 1;
            continue;
        }
        return StepResult::failed(op.sensitive.text(&write.refusal(error)));
    }
}

const GONE: &str = "The object was already gone. Nothing was sent.";

fn is_ownership_conflict(error: &kube::Error) -> bool {
    crate::models::kube_error_kind(error) == AppErrorKind::FieldManagerConflict
}

/// The object must still be what the review showed. Its status may have moved on. `Ok` carries the
/// identity that the write is bound to.
async fn current(
    op: &ReviewedHelmOperation,
    write: &Write,
    client: &Client,
) -> Result<Option<Identity>, StepResult> {
    let hidden = |message: &str| StepResult::failed(op.sensitive.text(message));
    let Some(reviewed) = &write.live else {
        // An apply would change an object that someone created in the meantime.
        if matches!(write.change, Change::Apply(_)) {
            let live = live::get(client, &write.target)
                .await
                .map_err(|error| hidden(&error.message))?;
            if live.is_some() {
                return Err(StepResult::failed(
                    "An object with this name exists now. It was not changed.",
                ));
            }
        }
        return Ok(None);
    };
    let live = live::get(client, &write.target)
        .await
        .map_err(|error| hidden(&error.message))?;
    let is_delete = matches!(write.change, Change::Delete);
    let Some(live) = live else {
        return Err(if is_delete {
            StepResult::new(Outcome::Unchanged, GONE)
        } else {
            StepResult::failed("The object no longer exists. It was not created again.")
        });
    };
    let identity = Identity::of(&live).map_err(|error| hidden(&error.message))?;
    if identity.uid != reviewed.identity.uid {
        return Err(StepResult::failed(
            "Another object with this name replaced the reviewed one. It was not changed.",
        ));
    }
    let content = content(&live).map_err(|error| hidden(&error.message))?;
    if is_delete {
        if is_kept(&content) {
            return Err(StepResult::new(Outcome::Excluded, KEPT));
        }
        return Ok(Some(identity));
    }
    if content != reviewed.content {
        return Err(StepResult::failed(CHANGED));
    }
    Ok(Some(identity))
}

/// The sentence for a refused request that is no object of the manifest.
pub(super) fn refusal(op: &ReviewedHelmOperation, error: kube::Error) -> String {
    op.sensitive.text(&plain_error(error).message)
}
