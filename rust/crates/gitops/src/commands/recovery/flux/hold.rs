//! A suspend or resume, shown by `spec.suspend` and the generation Flux observed. Neither says who
//! changed the spec, so after a lost answer only the token that a resume writes proves the request.
use super::super::stages::{Basis, Operation, after, stage, unshown};
use super::{delivered, finished, written};
use crate::commands::delivery::flux::object::FluxObject;
use crate::models::{
    RecoveryAction, RecoveryRequest, RecoveryStage, RecoveryStageKind as Kind,
    RecoveryStageState as State,
};

/// How `spec.suspend` got its value since the snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hold {
    /// It has the submitted value.
    Set,
    /// A newer spec has the other value.
    Undone,
    /// The spec changed, and nothing shows that this request did it.
    Unproven,
    /// The spec has not changed since the snapshot.
    Unchanged,
}

fn hold(request: &RecoveryRequest, object: &FluxObject<'_>, suspended: bool) -> Hold {
    let changed = request
        .snapshot
        .generation
        .is_some_and(|before| object.generation() > before);
    match (changed, object.suspended() == suspended) {
        (false, _) => Hold::Unchanged,
        _ if !stored(request, object) => Hold::Unproven,
        (true, true) => Hold::Set,
        (true, false) => Hold::Undone,
    }
}

/// Whether the request is known to be on the object: it was accepted, or its token is there.
fn stored(request: &RecoveryRequest, object: &FluxObject<'_>) -> bool {
    let token = request
        .request_token
        .as_deref()
        .filter(|_| request.action == RecoveryAction::FluxResume);
    !request.submission_unconfirmed
        || token.is_some()
            && [
                written(object),
                object.text("/status/lastHandledReconcileAt"),
            ]
            .contains(&token)
}

/// The first two stages of a suspend or resume that the spec does not show.
fn not_set(
    request: &RecoveryRequest,
    object: &FluxObject<'_>,
    hold: Hold,
) -> (RecoveryStage, RecoveryStage) {
    let evidence = || vec![object.declared("spec.suspend")];
    let title = object.title();
    if hold == Hold::Undone {
        return (
            stage(
                Kind::Accepted,
                State::Confirmed,
                format!("Kubernetes stored the request, and the spec of {title} changed after it."),
                evidence(),
            ),
            stage(
                Kind::Acknowledged,
                State::Superseded,
                format!("A later change to {title} replaced this one."),
                evidence(),
            ),
        );
    }
    let message = if hold == Hold::Unproven {
        let state = if object.suspended() {
            "suspended"
        } else {
            "not suspended"
        };
        format!(
            "{title} changed and is now {state}. Its answer was lost, so this can be someone else's change."
        )
    } else {
        format!("The spec of {title} has not changed since the request was sent.")
    };
    unshown(
        request,
        "Kubernetes accepted the request.",
        message,
        evidence(),
    )
}

pub(super) fn suspend(request: &RecoveryRequest, object: &FluxObject<'_>) -> Operation {
    const REASON: &str = "Suspending delivers nothing.";
    let title = object.title();
    let evidence = || vec![object.declared("spec.suspend")];
    let hold = hold(request, object, true);
    let (accepted, acknowledged, finished) = if hold == Hold::Set {
        let observed = vec![object.reported("status.observedGeneration")];
        let ready = object.ready().is_some_and(|ready| ready.is("True"));
        let acknowledged = if object.generation_observed() {
            stage(
                Kind::Acknowledged,
                State::Confirmed,
                "Flux observed the suspended spec.",
                observed,
            )
        } else if object.reference.kind == "Kustomization" && !ready {
            // kustomize-controller updates the observed generation only while Ready is True.
            stage(
                Kind::Acknowledged,
                State::NotApplicable,
                "Flux does not record that it observed a suspended Kustomization that is not Ready.",
                observed,
            )
        } else {
            stage(
                Kind::Acknowledged,
                State::Waiting,
                "Flux has not observed the suspended spec.",
                observed,
            )
        };
        let running = object
            .condition("Reconciling")
            .is_some_and(|condition| condition.is("True"));
        let finished = stage(
            Kind::Finished,
            State::Confirmed,
            if running {
                format!(
                    "{title} is suspended, and a reconcile that was already running can still finish."
                )
            } else {
                format!("{title} is suspended, so Flux starts no new reconcile of it.")
            },
            evidence(),
        );
        (
            stage(
                Kind::Accepted,
                State::Confirmed,
                format!("{title} is set to be suspended."),
                evidence(),
            ),
            acknowledged,
            finished,
        )
    } else {
        let (accepted, acknowledged) = not_set(request, object, hold);
        let finished = after(&acknowledged, Kind::Finished);
        (accepted, acknowledged, finished)
    };
    Operation {
        accepted,
        acknowledged,
        finished,
        revision: stage(Kind::Revision, State::NotApplicable, REASON, Vec::new()),
        basis: Basis::NoWorkload(REASON),
    }
}

pub(super) fn resume(request: &RecoveryRequest, object: &FluxObject<'_>) -> Operation {
    let hold = hold(request, object, false);
    let (accepted, acknowledged) = if hold == Hold::Set {
        // Flux moves the observed generation when it succeeds, and the generation of its
        // conditions as soon as it works on the new spec.
        let seen = object.generation_observed()
            || ["Ready", "Reconciling"].into_iter().any(|kind| {
                object
                    .condition(kind)
                    .is_some_and(|condition| condition.covers_spec() == Some(true))
            });
        let observed = vec![object.reported("status.observedGeneration")];
        (
            stage(
                Kind::Accepted,
                State::Confirmed,
                format!("{} is no longer suspended.", object.title()),
                vec![object.declared("spec.suspend")],
            ),
            if seen {
                stage(
                    Kind::Acknowledged,
                    State::Confirmed,
                    "Flux observed the resumed spec.",
                    observed,
                )
            } else {
                stage(
                    Kind::Acknowledged,
                    State::Waiting,
                    "Flux has not observed the resumed spec, and an earlier Ready status does not count.",
                    observed,
                )
            },
        )
    } else {
        not_set(request, object, hold)
    };
    let finished = if acknowledged.state == State::Confirmed {
        finished(object)
    } else {
        after(&acknowledged, Kind::Finished)
    };
    delivered(request, object, accepted, acknowledged, finished)
}
