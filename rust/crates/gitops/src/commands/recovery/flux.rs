//! What a Flux object shows about one request. Pure: it only reads the object.
//!
//! Flux writes the token of a request it handled to its status, also when the object is suspended
//! or the attempt failed. A handled token alone is therefore no result.
mod hold;

use super::revision;
use super::stages::{Basis, Operation, after, stage};
use crate::commands::delivery::flux::failed;
use crate::commands::delivery::flux::object::{Condition, FluxObject};
use crate::commands::delivery::flux::revisions;
use crate::models::{
    DeliveryEvidence, DeliveryRevisionRole, RecoveryAction, RecoveryRequest, RecoveryStage,
    RecoveryStageKind as Kind, RecoveryStageState as State,
};
use chrono::DateTime;

const REQUESTED_AT: &str = "reconcile.fluxcd.io/requestedAt";

pub(super) fn operation(request: &RecoveryRequest, object: &FluxObject<'_>) -> Operation {
    match request.action {
        RecoveryAction::FluxSuspend => hold::suspend(request, object),
        RecoveryAction::FluxResume => hold::resume(request, object),
        _ => requested(request, object),
    }
}

/// Whether the object only provides content for others.
pub(super) fn is_source(kind: &str) -> bool {
    !matches!(kind, "Kustomization" | "HelmRelease")
}

pub(super) fn last_handled(object: &FluxObject<'_>) -> Option<String> {
    object
        .text("/status/lastHandledReconcileAt")
        .map(str::to_string)
}

/// The applied revision and the field it is in. `intended` decides the form of a chart version.
pub(super) fn applied_revision(
    object: &FluxObject<'_>,
    intended: Option<&str>,
) -> Option<(String, DeliveryEvidence)> {
    if is_source(&object.reference.kind) {
        return object.text("/status/artifact/revision").map(|revision| {
            (
                revision.to_string(),
                object.reported("status.artifact.revision"),
            )
        });
    }
    revisions::reported(object, intended, None)
        .into_iter()
        .find(|revision| revision.role == DeliveryRevisionRole::Applied)
        .map(|revision| (revision.value, revision.evidence))
}

/// What happened to a request token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Handling {
    Handled,
    Pending,
    Superseded,
    /// Nothing on the object shows the request.
    Lost,
}

/// The token of the last request on the object.
fn written<'a>(object: &'a FluxObject<'_>) -> Option<&'a str> {
    object
        .metadata
        .annotations
        .as_ref()
        .and_then(|annotations| annotations.get(REQUESTED_AT))
        .map(String::as_str)
}

fn handling(request: &RecoveryRequest, object: &FluxObject<'_>, token: &str) -> Handling {
    let handled = object.text("/status/lastHandledReconcileAt");
    let written = written(object);
    if handled == Some(token) {
        return Handling::Handled;
    }
    if written == Some(token) {
        return Handling::Pending;
    }
    let known = request.snapshot.operation.id.as_deref();
    let later = [written, handled]
        .into_iter()
        .flatten()
        .any(|other| Some(other) != known && !earlier(other, token));
    if later {
        Handling::Superseded
    } else {
        Handling::Lost
    }
}

/// Whether both tokens are times and `other` is the older one, such as a request that was still
/// pending when this one was sent.
fn earlier(other: &str, token: &str) -> bool {
    match (
        DateTime::parse_from_rfc3339(other),
        DateTime::parse_from_rfc3339(token),
    ) {
        (Ok(other), Ok(token)) => other < token,
        _ => false,
    }
}

fn requested(request: &RecoveryRequest, object: &FluxObject<'_>) -> Operation {
    let token = request.request_token.as_deref().unwrap_or_default();
    let title = object.title();
    let annotation = || object.declared(&format!("metadata.annotations[\"{REQUESTED_AT}\"]"));
    let handled = || object.reported("status.lastHandledReconcileAt");
    let accepted = || {
        stage(
            Kind::Accepted,
            State::Confirmed,
            format!("The request is stored on {title}."),
            vec![annotation()],
        )
    };
    // Kubernetes answered that it stored an accepted request, so only a lost answer leaves that open.
    let gone = || {
        let (state, message) = if request.submission_unconfirmed {
            (
                State::Unknown,
                format!(
                    "{title} does not carry this request, so whether it was stored is not known."
                ),
            )
        } else {
            (
                State::Confirmed,
                format!("Kubernetes stored the request, and {title} no longer carries it."),
            )
        };
        stage(Kind::Accepted, state, message, vec![annotation()])
    };
    let (accepted, acknowledged) = match handling(request, object, token) {
        Handling::Handled => (accepted(), acknowledged(object)),
        Handling::Pending => (
            accepted(),
            stage(
                Kind::Acknowledged,
                State::Waiting,
                "Flux has not handled this request, and an earlier Ready status does not count.",
                vec![handled()],
            ),
        ),
        Handling::Superseded => (
            gone(),
            stage(
                Kind::Acknowledged,
                State::Superseded,
                "A later request replaced this one, so its result can no longer be observed.",
                vec![annotation(), handled()],
            ),
        ),
        Handling::Lost => {
            let accepted = gone();
            let acknowledged = if accepted.state == State::Confirmed {
                stage(
                    Kind::Acknowledged,
                    State::Unknown,
                    format!(
                        "{title} no longer carries this request, so whether Flux handled it is not known."
                    ),
                    vec![annotation(), handled()],
                )
            } else {
                after(&accepted, Kind::Acknowledged)
            };
            (accepted, acknowledged)
        }
    };
    let finished = if acknowledged.state == State::Confirmed {
        finished(object)
    } else {
        after(&acknowledged, Kind::Finished)
    };
    delivered(request, object, accepted, acknowledged, finished)
}

fn acknowledged(object: &FluxObject<'_>) -> RecoveryStage {
    stage(
        Kind::Acknowledged,
        State::Confirmed,
        "Flux handled this request.",
        vec![object.reported("status.lastHandledReconcileAt")],
    )
}

/// How the reconcile that handled the request ended, from conditions of the current generation.
fn finished(object: &FluxObject<'_>) -> RecoveryStage {
    let title = object.title();
    if object.suspended() {
        return stage(
            Kind::Finished,
            State::Unknown,
            format!("{title} is suspended, so its status does not show a result of this request."),
            vec![object.declared("spec.suspend")],
        );
    }
    let waiting =
        |message: String, evidence| stage(Kind::Finished, State::Waiting, message, vec![evidence]);
    let Some(ready) = object.ready() else {
        return waiting(
            format!("{title} reports no Ready condition yet."),
            object.reported("status.conditions"),
        );
    };
    let working = object
        .condition("Reconciling")
        .is_some_and(|condition| condition.is("True"));
    if ready.covers_spec() == Some(false)
        || ready.is("Unknown")
        || ready.is("True") && (working || !object.reconciled())
        || matches!(&*ready.reason, "Progressing" | "HealthCheckCanceled")
    {
        return waiting(format!("{title} is still reconciling."), ready.evidence());
    }
    if ready.is("True") {
        return stage(
            Kind::Finished,
            State::Confirmed,
            format!("{title} is Ready for this request."),
            vec![ready.evidence()],
        );
    }
    if ready.reason == "DependencyNotReady" {
        return waiting(
            format!(
                "{title} waits for a dependency: {}.",
                ready.message.trim_end_matches('.')
            ),
            ready.evidence(),
        );
    }
    let (message, reports) = failed(object, ready);
    stage(
        Kind::Finished,
        State::Failed,
        format!("{}.", message.trim_end_matches('.')),
        reports.iter().map(Condition::evidence).collect(),
    )
}

/// Adds the revision of a reconcile and what its workloads are judged on.
fn delivered(
    request: &RecoveryRequest,
    object: &FluxObject<'_>,
    accepted: RecoveryStage,
    acknowledged: RecoveryStage,
    finished: RecoveryStage,
) -> Operation {
    let revision = revision(request, object, &finished);
    Operation {
        basis: if is_source(&object.reference.kind) {
            Basis::NoWorkload("A Flux source only provides content, so no workload is judged.")
        } else {
            Basis::of(&finished, &revision)
        },
        accepted,
        acknowledged,
        finished,
        revision,
    }
}

fn revision(
    request: &RecoveryRequest,
    object: &FluxObject<'_>,
    finished: &RecoveryStage,
) -> RecoveryStage {
    if finished.state != State::Confirmed {
        let mut revision = after(finished, Kind::Revision);
        if finished.state == State::Failed {
            revision.state = State::Failed;
            revision.message =
                "The reconcile did not succeed, so its revision is not delivered.".into();
        }
        return revision;
    }
    let intended = request
        .intended_revisions
        .first()
        .map(String::as_str)
        .filter(|revision| !revision.trim().is_empty());
    let applied = applied_revision(object, intended);
    let evidence = applied.as_ref().map_or_else(
        || object.reported("status"),
        |(_, evidence)| evidence.clone(),
    );
    let applied = applied
        .as_ref()
        .map_or("", |(revision, _)| revision.as_str());
    revision::compare(
        &object.title(),
        &request.intended_revisions,
        &[applied],
        &request.snapshot.applied_revisions,
        vec![evidence],
    )
}
