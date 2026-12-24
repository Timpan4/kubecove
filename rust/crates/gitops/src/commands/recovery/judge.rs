//! Judges the observed workloads against the snapshot. Pure.
use super::stages::{Basis, stage};
use super::workloads::{Observations, Observed};
use crate::commands::delivery::evidence;
use crate::commands::delivery::flux::object::title;
use crate::models::{
    DeliveryBasis, DeliveryEvidence, DeliveryPodRevision, DeliveryRollout, RecoveryStage,
    RecoveryStageKind, RecoveryStageState as State,
};

/// What one workload shows.
struct Judgement {
    state: State,
    message: String,
    evidence: DeliveryEvidence,
}

/// The workload stage. `who` is the controller.
pub(super) fn judge(
    basis: &Basis,
    who: &str,
    every: bool,
    observations: &Observations,
) -> RecoveryStage {
    let done = |state, message: String, evidence| {
        stage(RecoveryStageKind::Workload, state, message, evidence)
    };
    if let Basis::NoWorkload(reason) = basis {
        return done(State::NotApplicable, (*reason).to_string(), Vec::new());
    }
    let items = &observations.items;
    if items.is_empty() {
        let unread = || {
            observations.gaps.first().map_or_else(
                || format!("The workloads of {who} could not be read."),
                |gap| gap.message.clone(),
            )
        };
        return match basis {
            _ if observations.incomplete => done(State::Unknown, unread(), Vec::new()),
            Basis::Pending => done(
                State::Waiting,
                "This waits for the stage before it.".into(),
                Vec::new(),
            ),
            _ => done(
                State::NotApplicable,
                format!("{who} reports no workload to recover."),
                Vec::new(),
            ),
        };
    }
    let judged: Vec<Judgement> = items
        .iter()
        // Someone scaled it to zero. Among others it needs no Pods, but alone it proves nothing.
        .filter(|item| !(every && item.scaled_to_zero))
        .map(|item| judge_one(basis, who, item))
        .collect();
    let rank = |state| match state {
        State::Failed => 3,
        State::Waiting => 2,
        State::Confirmed | State::NotApplicable => 0,
        _ => 1,
    };
    // The first of the worst ones, so the message stays the same between reads.
    let worst = judged
        .iter()
        .rev()
        .max_by_key(|judgement| rank(judgement.state));
    let Some(worst) = worst else {
        return done(
            State::Unknown,
            format!("Every workload of {who} is scaled to zero, so none shows a recovery."),
            Vec::new(),
        );
    };
    if rank(worst.state) == 0 {
        let evidence = judged.iter().map(|one| one.evidence.clone()).collect();
        if observations.incomplete {
            return done(
                State::Unknown,
                format!(
                    "Not every workload of {who} could be read, so its recovery is not established."
                ),
                evidence,
            );
        }
        if let [only] = judged.as_slice() {
            return done(only.state, only.message.clone(), evidence);
        }
        let changed = items.iter().any(|item| {
            item.before
                .as_ref()
                .is_none_or(|before| item.changed(before))
        });
        let count = judged.len();
        let ready = if items.iter().any(Observed::finished) {
            "ready or finished"
        } else {
            "ready"
        };
        // One that recovered is enough. The others already ran.
        let recovered = judged.iter().any(|one| one.state == State::Confirmed);
        return done(
            if recovered {
                State::Confirmed
            } else {
                State::NotApplicable
            },
            if changed {
                format!(
                    "All {count} workloads of {who} are rolled out, and their Pods are {ready}."
                )
            } else {
                format!(
                    "None of the {count} workloads of {who} changed, and all of their Pods are {ready}."
                )
            },
            evidence,
        );
    }
    done(
        worst.state,
        worst.message.clone(),
        vec![worst.evidence.clone()],
    )
}

fn judge_one(basis: &Basis, who: &str, item: &Observed) -> Judgement {
    let object = &item.workload.object;
    let name = title(object);
    let status = || evidence(DeliveryBasis::LiveObservation, object, "status");
    let say = |state, message: String| Judgement {
        state,
        message,
        evidence: status(),
    };
    match item.managed {
        Some(true) => {}
        Some(false) => {
            return say(
                State::Unknown,
                format!(
                    "{who} does not list {name}, so this operation does not show its recovery."
                ),
            );
        }
        None => {
            return say(
                State::Unknown,
                format!(
                    "Nothing shows that {who} manages {name}, so this operation does not show its recovery."
                ),
            );
        }
    }
    let ready = item
        .workload
        .pods
        .iter()
        .filter(|pod| pod.ready && pod.revision == Some(DeliveryPodRevision::Current))
        .count();
    match basis {
        Basis::Pending => {
            return say(
                State::Waiting,
                format!("{name} is judged once the operation finishes."),
            );
        }
        Basis::NotApplied if item.workload.rollout == DeliveryRollout::Failed => {
            let (failure, evidence) = item.failure();
            return Judgement {
                state: State::Unknown,
                message: format!(
                    "{name} fails: {failure}, and this operation does not show that it delivered anything."
                ),
                evidence,
            };
        }
        Basis::NotApplied => {
            return say(
                State::Unknown,
                format!(
                    "{name} has {}, but this operation does not show that it delivered {}.",
                    ready_pods(ready),
                    if ready == 1 { "it" } else { "them" }
                ),
            );
        }
        Basis::Applied => {
            if let Some(reason) = item.untouched {
                return say(State::Unknown, unproven(item, &name, ready, reason));
            }
        }
        Basis::Change { lost } => {
            let Some(before) = &item.before else {
                return say(State::Unknown, not_read_before(&name, "action"));
            };
            if !item.respecified(before) {
                return say(
                    State::Waiting,
                    format!("{name} has not changed since the action was sent."),
                );
            }
            if *lost {
                return say(
                    State::Unknown,
                    unproven(
                        item,
                        &name,
                        ready,
                        "the answer to the action was lost, so it is not known whether the action changed it",
                    ),
                );
            }
            // An autoscaler changes the spec too, but it keeps the Pods.
            let settled = matches!(
                item.workload.rollout,
                DeliveryRollout::Complete | DeliveryRollout::Failed
            );
            // One that was at zero had no Pods to replace.
            let reason = if before.rollout.is_none() {
                item.started_elsewhere(before)
            } else {
                (!item.retemplated(before))
                    .then_some("nothing shows that the action replaced its Pods")
            };
            if let Some(reason) = reason.filter(|_| settled) {
                return say(State::Unknown, unproven(item, &name, ready, reason));
            }
        }
        Basis::NoWorkload(_) => {}
    }
    match item.workload.rollout {
        DeliveryRollout::Failed => {
            let (failure, evidence) = item.failure();
            Judgement {
                state: State::Failed,
                message: format!("{name} did not recover: {failure}."),
                evidence,
            }
        }
        DeliveryRollout::Progressing => say(
            State::Waiting,
            format!(
                "{name} is rolling out, with {} of its current template.",
                ready_pods(ready)
            ),
        ),
        DeliveryRollout::Unknown => say(
            State::Unknown,
            format!("{name} does not report whether its current template is rolled out."),
        ),
        DeliveryRollout::Complete => {
            let (state, message) = rolled_out(item, &name, ready);
            say(state, message)
        }
    }
}

/// The rollout counts are complete. The Pods still have to show it.
fn rolled_out(item: &Observed, name: &str, ready: usize) -> (State, String) {
    let pods = &item.workload.pods;
    if item.finished() {
        return (
            State::NotApplicable,
            format!("{name} finished its work, so it does not have to be ready."),
        );
    }
    if item.workload.pods_truncated {
        return (
            State::Unknown,
            format!("Not every Pod of {name} could be read, so its recovery is not established."),
        );
    }
    if item.scaled_to_zero {
        return (
            State::Unknown,
            format!("{name} is scaled to zero, so no Pod shows its recovery."),
        );
    }
    // A state from before the operation is no result of it. An autoscaler changes only the spec,
    // and an eviction only the Pods.
    let already_ran = item.before.as_ref().filter(|before| {
        before.rollout == Some(DeliveryRollout::Complete)
            && !(item.respecified(before) && item.retemplated(before))
    });
    if already_ran.is_none() && pods.iter().any(|pod| pod.revision.is_none()) {
        return (
            State::Unknown,
            format!("Nothing shows which template every Pod of {name} runs."),
        );
    }
    // One that already ran can keep Pods of an earlier template, as a partition does.
    let counted: Vec<_> = pods
        .iter()
        .filter(|pod| already_ran.is_some() || pod.revision == Some(DeliveryPodRevision::Current))
        .collect();
    if counted.is_empty() || counted.iter().any(|pod| !pod.ready) {
        return (
            State::Waiting,
            format!(
                "{name} is rolled out, with {} of its current template.",
                ready_pods(ready)
            ),
        );
    }
    let ready = counted.len();
    if let Some(before) = already_ran {
        let result = if item.changed(before) {
            "nothing shows that this operation gave it a new template"
        } else {
            "this operation did not change it"
        };
        return (
            State::NotApplicable,
            format!(
                "{name} was already running before, has {} now, and {result}.",
                ready_pods(ready)
            ),
        );
    }
    let are_ready = if ready == 1 {
        "its Pod is ready".to_string()
    } else {
        format!("its {ready} Pods are ready")
    };
    let Some(before) = &item.before else {
        return if item.is_new {
            (
                State::Confirmed,
                format!("{name} rolled out, and {are_ready}."),
            )
        } else {
            (State::Unknown, not_read_before(name, "operation"))
        };
    };
    if let Some(reason) = item.started_elsewhere(before) {
        return (
            State::NotApplicable,
            format!(
                "{name} was scaled to zero before and has {} now, but {reason}.",
                ready_pods(ready)
            ),
        );
    }
    let message = if item.changed(before) {
        format!("{name} rolled out, and {are_ready}.")
    } else {
        format!("{name} did not change, and {are_ready} now.")
    };
    (State::Confirmed, message)
}

fn not_read_before(name: &str, what: &str) -> String {
    format!("{name} was not read before the {what}, so nothing shows what it changed.")
}

/// The workload's own state, and why it is no result of the operation.
fn unproven(item: &Observed, name: &str, ready: usize, reason: &str) -> String {
    if item.workload.rollout == DeliveryRollout::Failed {
        let (failure, _) = item.failure();
        return format!("{name} fails: {failure}, and {reason}.");
    }
    format!("{name} has {}, but {reason}.", ready_pods(ready))
}

fn ready_pods(count: usize) -> String {
    match count {
        1 => "1 ready Pod".into(),
        count => format!("{count} ready Pods"),
    }
}
