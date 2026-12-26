//! The release record during a run: pending before the first change, its final status after the last.
use super::{
    ReviewedHelmOperation,
    objects::text,
    record::{RecordEnd, RecordStore, StoredRecord, parse_status, set_status, status_text},
    run::{LOST, connect, refusal},
    store::{Ending, RunHandle},
    write::Identity,
};
use crate::models::{
    HelmOperationKind, HelmReleaseCondition as Status, PlanItemOutcomeState as Outcome,
};
use kube::Client;
use kubecove_kube::commands::helpers::write_outcome::{not_stored, status_code};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(super) struct LiveRecord<'a> {
    op: &'a ReviewedHelmOperation,
    run: &'a RunHandle,
    release: Value,
    /// The record that this run wrote last.
    identity: Option<Identity>,
}

/// Why a write of a record did not succeed.
enum Trouble {
    Refused(Option<u16>, String),
    Unconfirmed,
}

impl<'a> LiveRecord<'a> {
    pub(super) fn new(op: &'a ReviewedHelmOperation, run: &'a RunHandle) -> Self {
        Self {
            op,
            run,
            release: op.record.release.clone(),
            identity: op.record.identity.clone(),
        }
    }

    /// Claims the release. `Err` is the last message of a run that changed no object.
    pub(super) async fn open(&mut self) -> Result<(), String> {
        self.run.say("Writing the release record.");
        match self.run.may_start() {
            Ok(()) => {}
            Err(Ending::Stopped) => return Err("Stopped before anything was written.".into()),
            Err(_) => return Err("The session ended before anything was written.".into()),
        }
        let revision = self.op.record.revision;
        let creates = self.identity.is_none();
        self.run.record(|record| record.state = Outcome::Running);
        let trouble = match self.store().await {
            Ok(()) => {
                let status = parse_status(text(&self.release, "/info/status"));
                self.run.record(|record| {
                    record.status = status;
                    record.state = Outcome::Applied;
                });
                return Ok(());
            }
            Err(trouble) => trouble,
        };
        let (state, message, conclusion) = match trouble {
            Trouble::Refused(Some(409), _) => (
                Outcome::Failed,
                if creates {
                    format!("Another client recorded revision {revision} first.")
                } else {
                    format!("Another client changed the record of revision {revision} first.")
                },
                "Another client works on this release, so no object was changed. Review it again.",
            ),
            Trouble::Refused(_, message) => (
                Outcome::Failed,
                message,
                "The release record was not stored, so no object was changed.",
            ),
            Trouble::Unconfirmed => (
                Outcome::Unconfirmed,
                LOST.to_owned(),
                "The release record is unconfirmed, so no object was changed. Check the release before you start a new review.",
            ),
        };
        self.run.record(|record| {
            record.state = state;
            record.message = Some(message);
        });
        Err(conclusion.into())
    }

    /// Stores how the steps ended and returns the last message of the run.
    pub(super) async fn close(
        &mut self,
        ended: Result<(), Ending>,
        hooks: &BTreeMap<usize, Value>,
    ) -> String {
        for (index, last_run) in hooks {
            if let Some(hook) = self.release.pointer_mut(&format!("/hooks/{index}")) {
                hook["last_run"] = last_run.clone();
            }
        }
        if ended == Err(Ending::SessionEnded) || self.run.session_ended() {
            return self.left_open();
        }
        let (status, description) = self.outcome(ended);
        if ended.is_ok() && self.op.record.end == RecordEnd::Removed {
            return self.remove_history().await;
        }
        set_status(&mut self.release, status, &description);
        self.run.record(|record| {
            record.state = Outcome::Running;
        });
        let stored = self.store().await;
        let recorded = stored.is_ok();
        self.run.record(|record| match stored {
            Ok(()) => {
                record.status = status;
                record.state = Outcome::Applied;
                record.message = None;
            }
            Err(trouble) => {
                let still = status_text(record.status);
                let (state, message) = match trouble {
                    Trouble::Refused(_, message) => (Outcome::Failed, message),
                    Trouble::Unconfirmed => (Outcome::Unconfirmed, LOST.to_owned()),
                };
                record.state = state;
                record.message = Some(format!(
                    "The final status was not confirmed, so the record can still say {still}. {message}"
                ));
            }
        });
        if recorded && status == Status::Deployed {
            self.supersede().await;
        }
        conclusion(self.op.operation, ended, recorded)
    }

    fn left_open(&self) -> String {
        self.run.record(|record| {
            record.state = Outcome::NotStarted;
            record.message = Some(format!(
                "The session ended before the final status was stored, so the record still says {}.",
                status_text(record.status)
            ));
        });
        "The session ended, so the later steps were not started. The release still looks unfinished."
            .into()
    }

    /// The final status and Helm's description. No message of Kubernetes goes into the record.
    fn outcome(&self, ended: Result<(), Ending>) -> (Status, String) {
        let operation = self.op.operation;
        let name = match operation {
            HelmOperationKind::Install => "Install",
            HelmOperationKind::Upgrade => "Upgrade",
            HelmOperationKind::Rollback => "Rollback",
            HelmOperationKind::Uninstall => "Uninstall",
        };
        let cause = match ended {
            Ok(()) => {
                return match operation {
                    HelmOperationKind::Uninstall => {
                        (Status::Uninstalled, "Uninstallation complete".into())
                    }
                    // Its description already names the revision.
                    HelmOperationKind::Rollback => (
                        Status::Deployed,
                        text(&self.release, "/info/description").to_owned(),
                    ),
                    _ => (Status::Deployed, format!("{name} complete")),
                };
            }
            Err(Ending::HookFailed) => "failed: a hook failed",
            Err(Ending::Unconfirmed) => "failed: one change is unconfirmed",
            Err(Ending::Stopped) => "stopped before the last step",
            Err(Ending::Failed | Ending::SessionEnded) => "failed: one change was refused",
        };
        (Status::Failed, format!("{name} {cause}"))
    }

    /// Writes the release as it is now, as a new record or over the one this run knows.
    async fn store(&mut self) -> Result<(), Trouble> {
        let plan = &self.op.record;
        let client = self.client().await?;
        let store = RecordStore::new(&client, self.op.storage, &self.op.target);
        let object = store
            .object(
                &plan.name,
                &plan.labels,
                &self.release,
                self.identity.as_ref(),
            )
            .map_err(|error| Trouble::Refused(None, error.message))?;
        let stored = if self.identity.is_some() {
            store.replace(&object).await
        } else {
            store.create(&object).await
        };
        let identity = stored.map_err(|error| self.trouble(error))?;
        self.identity = Some(identity);
        Ok(())
    }

    async fn client(&self) -> Result<Client, Trouble> {
        connect(self.op)
            .await
            .map_err(|result| Trouble::Refused(None, result.message.unwrap_or_default()))
    }

    fn trouble(&self, error: kube::Error) -> Trouble {
        if not_stored(&error) {
            Trouble::Refused(status_code(&error), refusal(self.op, error))
        } else {
            Trouble::Unconfirmed
        }
    }

    /// The new revision is stored, so a problem here only adds a sentence to the record.
    async fn supersede(&self) {
        let deployed = self
            .op
            .record
            .reviewed
            .iter()
            .filter(|record| record.status == Status::Deployed);
        let mut open = Vec::new();
        for record in deployed {
            if self.supersede_one(record).await.is_err() {
                open.push(record.revision.to_string());
            }
        }
        if !open.is_empty() {
            let message = format!(
                "The record of revision {} can still say deployed too.",
                open.join(", ")
            );
            self.run.record(|record| record.message = Some(message));
        }
    }

    async fn supersede_one(&self, record: &StoredRecord) -> Result<(), Trouble> {
        if self.run.session_ended() {
            return Err(Trouble::Refused(None, String::new()));
        }
        let mut release = record
            .release
            .clone()
            .map_err(|reason| Trouble::Refused(None, reason))?;
        if !release["info"].is_object() {
            release["info"] = json!({});
        }
        release["info"]["status"] = json!(status_text(Status::Superseded));
        let client = self.client().await?;
        let store = RecordStore::new(&client, self.op.storage, &self.op.target);
        let object = store
            .object(
                &record.name,
                &record.labels,
                &release,
                Some(&record.identity),
            )
            .map_err(|error| Trouble::Refused(None, error.message))?;
        store
            .replace(&object)
            .await
            .map(|_| ())
            .map_err(|error| self.trouble(error))
    }

    /// Oldest first, so that an interrupted removal keeps the record that says `uninstalling`.
    async fn remove_history(&self) -> String {
        self.run.record(|record| record.state = Outcome::Running);
        let op = self.op;
        let current = self.identity.clone();
        let older = op
            .record
            .reviewed
            .iter()
            .filter(|record| record.name != op.record.name)
            .map(|record| (record.revision, &record.name, Some(&record.identity)));
        let last = (op.record.revision, &op.record.name, current.as_ref());
        for (revision, name, identity) in older.chain([last]) {
            let removed = match identity {
                Some(identity) => self.remove(name, identity).await,
                None => Ok(()),
            };
            let Err(trouble) = removed else { continue };
            let (state, reason) = match trouble {
                Trouble::Refused(_, reason) => (Outcome::Failed, reason),
                Trouble::Unconfirmed => (Outcome::Unconfirmed, LOST.to_owned()),
            };
            self.run.record(|record| {
                record.state = state;
                record.message = Some(format!(
                    "The history was not removed completely. Revision {revision}: {reason}"
                ));
            });
            return "The objects were deleted, but the release history is still there. Uninstall the release again to remove it."
                .into();
        }
        self.run.record(|record| {
            record.revision = None;
            record.status = Status::NotInstalled;
            record.state = Outcome::Applied;
            record.message = Some("The release history was removed.".into());
        });
        conclusion(op.operation, Ok(()), true)
    }

    async fn remove(&self, name: &str, identity: &Identity) -> Result<(), Trouble> {
        if self.run.session_ended() {
            return Err(Trouble::Refused(None, "The session ended.".into()));
        }
        let client = self.client().await?;
        let store = RecordStore::new(&client, self.op.storage, &self.op.target);
        match store.remove(name, identity).await {
            Err(error) if status_code(&error) != Some(404) => Err(self.trouble(error)),
            _ => Ok(()),
        }
    }
}

fn conclusion(operation: HelmOperationKind, ended: Result<(), Ending>, recorded: bool) -> String {
    let steps = match ended {
        Ok(()) if operation == HelmOperationKind::Uninstall => {
            "Kubernetes accepted every deletion. Objects with finalizers can still be terminating."
        }
        Ok(()) => {
            "Kubernetes accepted every change. This does not show that the workloads are healthy."
        }
        Err(Ending::HookFailed) => "A hook failed, so the later steps were not started.",
        Err(Ending::Unconfirmed) => {
            return "One change is unconfirmed, so the later steps were not started. Check the object before you start a new review.".into();
        }
        Err(Ending::Stopped) => "Stopped before the later steps.",
        Err(Ending::Failed | Ending::SessionEnded) => {
            "One change failed, so the later steps were not started."
        }
    };
    let record = match (ended, recorded) {
        (Ok(()), true) => "",
        (Err(_), true) => " The release is recorded as failed.",
        (_, false) => " The final status of the release was not confirmed.",
    };
    format!("{steps}{record}")
}
