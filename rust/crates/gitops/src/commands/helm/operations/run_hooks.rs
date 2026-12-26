//! Runs hooks: remove what the last run left, create, wait for a Job or a Pod, clean up.
use super::{
    ReviewedHelmOperation,
    hooks::{ReviewedHook, Waits, runs_first},
    live,
    objects::{Key, text},
    record::now,
    run::{LOST, condition, connect, refusal},
    store::{Ending, RunHandle, Step, StepResult},
    write::Identity,
};
use crate::models::{AppError, PlanItemOutcomeState as Outcome};
use kube::{
    Client,
    api::{DeleteParams, Preconditions, PropagationPolicy},
};
use kubecove_kube::commands::helpers::write_outcome::{not_stored, status_code};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    time::Duration,
};
use tokio::time::Instant;

/// Helm's default.
pub(super) const TIMEOUT: Duration = Duration::from_mins(5);
const POLL: Duration = Duration::from_secs(2);

pub(super) struct HookRunner<'a> {
    op: &'a ReviewedHelmOperation,
    run: &'a RunHandle,
    /// Hook objects that this run created. One hook can run before and after the objects.
    created: HashMap<Key, String>,
    /// `last_run` by the hook's place in the release record.
    pub(super) runs: BTreeMap<usize, Value>,
}

/// How the wait for a hook ended.
enum Done {
    Succeeded,
    Failed(String),
    Unknown(String),
}

impl<'a> HookRunner<'a> {
    pub(super) fn new(op: &'a ReviewedHelmOperation, run: &'a RunHandle) -> Self {
        Self {
            op,
            run,
            created: HashMap::new(),
            runs: BTreeMap::new(),
        }
    }

    /// The hooks of one event, in their reviewed order.
    pub(super) async fn run(&mut self, first: bool) -> Result<(), Ending> {
        let op = self.op;
        let mut succeeded = Vec::new();
        let mut ended = Ok(());
        for (index, hook) in op.hooks.iter().enumerate() {
            if runs_first(hook.event) != first {
                continue;
            }
            let step = Step::Hook(index);
            if let Err(ending) = self.run.begin(step) {
                ended = Err(ending);
                break;
            }
            let started = now();
            let result = Box::pin(self.one(hook, step)).await;
            let phase = match result.state {
                Outcome::Applied => "Succeeded",
                Outcome::Failed => "Failed",
                _ => "Unknown",
            };
            self.runs.insert(
                hook.index,
                json!({ "started_at": started, "completed_at": now(), "phase": phase }),
            );
            let state = result.state;
            self.run.settle(step, result);
            match state {
                Outcome::Applied => succeeded.push((step, hook)),
                Outcome::Unconfirmed => return Err(Ending::Unconfirmed),
                _ => {
                    if hook.policies.failed {
                        self.clean_up(hook, step, Outcome::Failed).await?;
                    }
                    ended = Err(Ending::HookFailed);
                    break;
                }
            }
        }
        // Later hooks can need the objects of earlier ones, so they go together and last.
        for (step, hook) in succeeded.into_iter().rev() {
            if hook.policies.succeeded {
                self.clean_up(hook, step, Outcome::Applied).await?;
            }
        }
        ended
    }

    async fn one(&mut self, hook: &ReviewedHook, step: Step) -> StepResult {
        let client = match connect(self.op).await {
            Ok(client) => client,
            Err(result) => return result,
        };
        if hook.policies.before
            && let Err(result) = self.make_room(&client, hook, step).await
        {
            return result;
        }
        if self.run.session_ended() {
            return StepResult::failed("The session ended before the hook was created.");
        }
        let created = match hook.write.send(&client, None, false).await {
            Ok(created) => created,
            Err(error) if !not_stored(&error) => {
                return StepResult::new(Outcome::Unconfirmed, LOST);
            }
            Err(error) => {
                let message = self.op.sensitive.text(&hook.write.refusal(error));
                return StepResult::failed(message);
            }
        };
        let uid = created
            .and_then(|created| created.metadata.uid)
            .unwrap_or_default();
        self.created.insert(hook.write.target.key(), uid.clone());
        if hook.waits == Waits::Nothing {
            return StepResult::applied(None);
        }
        self.run.progress(step, "Waiting for the hook to finish.");
        match self.wait(&client, hook, &uid).await {
            Done::Succeeded => StepResult::applied(None),
            Done::Failed(reason) => {
                let objects = if runs_first(hook.event) {
                    "The objects were not changed."
                } else {
                    "The objects had already changed."
                };
                StepResult::failed(format!("{reason} {objects}"))
            }
            Done::Unknown(message) => StepResult::new(Outcome::Unconfirmed, message),
        }
    }

    /// Deletes the reviewed object of an earlier run or one that this run created, and nothing else
    /// that has its name.
    async fn make_room(
        &self,
        client: &Client,
        hook: &ReviewedHook,
        step: Step,
    ) -> Result<(), StepResult> {
        let failed = |error: AppError| StepResult::failed(self.op.sensitive.text(&error.message));
        let target = &hook.write.target;
        let Some(live) = live::get(client, target).await.map_err(failed)? else {
            return Ok(());
        };
        let uid = Identity::of(&live).map_err(failed)?.uid;
        let known = self.created.get(&target.key()) == Some(&uid)
            || hook.is_reviewed(&live, self.op.release()).map_err(failed)?;
        if !known {
            return Err(StepResult::failed(
                "The object with the hook's name is not the reviewed one of this release. It was not deleted.",
            ));
        }
        if self.run.session_ended() {
            return Err(StepResult::failed(
                "The session ended before the hook was created.",
            ));
        }
        if let Err(error) = self.delete(client, hook, &uid).await {
            return Err(if not_stored(&error) {
                StepResult::failed(refusal(self.op, error))
            } else {
                StepResult::new(Outcome::Unconfirmed, LOST)
            });
        }
        self.run
            .progress(step, "Waiting until the earlier hook object is gone.");
        let deadline = Instant::now() + TIMEOUT;
        loop {
            if let Ok(live) = live::get(client, target).await
                && live.is_none_or(|live| live.metadata.uid.as_ref() != Some(&uid))
            {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(StepResult::failed(
                    "The earlier hook object was still there after 5 minutes, so the hook was not created.",
                ));
            }
            if !self.run.pause(POLL).await {
                return Err(StepResult::failed(
                    "The session ended before the hook was created.",
                ));
            }
        }
    }

    /// An object that is already gone is no error.
    async fn delete(
        &self,
        client: &Client,
        hook: &ReviewedHook,
        uid: &str,
    ) -> Result<(), kube::Error> {
        let target = &hook.write.target;
        let params = DeleteParams {
            propagation_policy: Some(PropagationPolicy::Background),
            preconditions: Some(Preconditions {
                uid: Some(uid.to_owned()),
                resource_version: None,
            }),
            ..DeleteParams::default()
        };
        match target.api(client).delete(&target.name, &params).await {
            Err(error) if status_code(&error) != Some(404) => Err(error),
            _ => Ok(()),
        }
    }

    /// A refused cleanup preserves the hook result. An unknown deletion stops the run.
    async fn clean_up(
        &self,
        hook: &ReviewedHook,
        step: Step,
        state: Outcome,
    ) -> Result<(), Ending> {
        let Some(uid) = self.created.get(&hook.write.target.key()) else {
            return Ok(());
        };
        if uid.is_empty() || self.run.session_ended() {
            return Ok(());
        }
        let problem = match connect(self.op).await {
            Ok(client) => match self.delete(&client, hook, uid).await {
                Ok(()) => return Ok(()),
                Err(error) if not_stored(&error) => refusal(self.op, error),
                Err(_) => {
                    self.run.amend(
                        step,
                        Outcome::Unconfirmed,
                        &format!("Hook cleanup is unconfirmed. {LOST}"),
                    );
                    return Err(Ending::Unconfirmed);
                }
            },
            Err(result) => result.message.unwrap_or_default(),
        };
        self.run.amend(
            step,
            state,
            &format!("Its object was not deleted: {problem}"),
        );
        Ok(())
    }

    /// Looks for the exact UID. A failed read proves nothing, so it is tried again.
    async fn wait(&self, client: &Client, hook: &ReviewedHook, uid: &str) -> Done {
        let kind = &hook.write.target.resource.kind;
        let deadline = Instant::now() + TIMEOUT;
        loop {
            if let Ok(live) = live::get(client, &hook.write.target).await {
                let Some(live) = live.filter(|live| live.metadata.uid.as_deref() == Some(uid))
                else {
                    return Done::Failed(format!("{kind} was deleted before it finished."));
                };
                if let Some(done) = result(hook.waits, &live.data) {
                    return match done {
                        Ok(()) => Done::Succeeded,
                        Err(reason) => {
                            Done::Failed(self.op.sensitive.text(&format!("{kind} failed{reason}.")))
                        }
                    };
                }
            }
            if Instant::now() >= deadline {
                return Done::Failed(format!(
                    "{kind} did not finish within 5 minutes and can still be running."
                ));
            }
            if !self.run.pause(POLL).await {
                return Done::Unknown(format!(
                    "The session ended before {kind} finished. It can still be running."
                ));
            }
        }
    }
}

/// `None` while it runs. The reason is a word from Kubernetes and not a message of a container.
fn result(waits: Waits, data: &Value) -> Option<Result<(), String>> {
    let named = |reason: &str| {
        if reason.is_empty() {
            String::new()
        } else {
            format!(": {reason}")
        }
    };
    match waits {
        Waits::Nothing => Some(Ok(())),
        Waits::Job => {
            if let Some(reason) = condition(data, "Failed") {
                return Some(Err(named(reason)));
            }
            condition(data, "Complete").map(|_| Ok(()))
        }
        Waits::Pod => match text(data, "/status/phase") {
            "Succeeded" => Some(Ok(())),
            "Failed" => Some(Err(named(text(data, "/status/reason")))),
            _ => None,
        },
    }
}
