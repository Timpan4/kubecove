//! The delivery facts one Kustomization or `HelmRelease` in a list establishes on its own.
//!
//! Its source and dependencies are not read, so a newer source revision stays unknown here.
use super::object::{Condition, FluxObject};
use super::{Report, claims, failed, report, revisions};
use crate::models::{DeliveryListFacts, DeliveryListOwner, DeliveryObjectRef, DeliveryProblem};
use kube::api::DynamicObject;
use std::borrow::Cow;

const MAX_MESSAGE: usize = 300;

/// Gives `reference` back, so a row needs one copy of its identity.
pub(super) fn facts(
    reference: DeliveryObjectRef,
    object: &DynamicObject,
) -> (DeliveryListFacts, DeliveryObjectRef) {
    let object = FluxObject::listed(reference, object);
    let ready = object.ready();
    let healthy = object.condition("Healthy");
    let attempted = revisions::attempted_value(&object, None);
    let applied = revisions::applied_value(&object);
    let (attempted, applied) = (attempted.as_deref(), applied.as_deref());
    let covers = ready.as_ref().and_then(Condition::covers_spec);
    // A failed attempt at the current spec has a current report, but did not finish with the spec.
    let reconciled =
        covers.map(|covers| covers && (object.suspended() || object.generation_observed()));
    let (problem, reason) = problem(
        &object,
        ready.as_ref(),
        healthy.as_ref(),
        attempted,
        applied,
        covers == Some(true),
    );
    let facts = DeliveryListFacts {
        problem,
        reason: bounded(reason),
        sync: Some(match (attempted, applied) {
            (Some(attempted), Some(applied)) if attempted != applied => {
                "Last attempt not applied".into()
            }
            (Some(_), Some(_)) => "Attempted and applied revisions match".into(),
            (None, Some(_)) => "Applied".into(),
            (Some(_), None) => "Nothing applied".into(),
            (None, None) => "Not reported".into(),
        }),
        readiness: ready.as_ref().map_or_else(
            || "Not reported".into(),
            |ready| match (&*ready.status, &*ready.reason) {
                ("True", _) => "Ready".into(),
                ("False", "") => "Not ready".into(),
                ("False", reason) => ["Not ready: ", reason].concat().into(),
                (_, "") => "Unknown".into(),
                (_, reason) => ["Unknown: ", reason].concat().into(),
            },
        ),
        suspension: if object.suspended() {
            "Suspended"
        } else {
            "Not suspended"
        }
        .into(),
        freshness: match reconciled {
            None => "Not reported",
            Some(false) => "Latest spec not reconciled",
            Some(true) => "Latest spec reconciled",
        }
        .into(),
        workload_health: Some(
            match healthy.as_ref().map(|healthy| {
                let older = healthy.covers_spec() == Some(false);
                (&*healthy.status, !older)
            }) {
                Some((_, false)) => "Not reported for the latest spec".into(),
                Some(("True", true)) => "Healthy".into(),
                Some(("False", true)) => "Unhealthy".into(),
                Some((_, true)) => "Unknown".into(),
                None => "Not reported".into(),
            },
        ),
        reported_at: None,
        owner: owner(&object),
    };
    (facts, object.reference)
}

fn problem(
    object: &FluxObject,
    ready: Option<&Condition<'_>>,
    healthy: Option<&Condition<'_>>,
    attempted: Option<&str>,
    applied: Option<&str>,
    current: bool,
) -> (DeliveryProblem, Cow<'static, str>) {
    if object.metadata.deletion_timestamp.is_some() {
        return (
            DeliveryProblem::Unverified,
            format!("{} is being deleted", object.title()).into(),
        );
    }
    if object.suspended() {
        return (
            DeliveryProblem::Held,
            suspended(&object.reference, ready, attempted).into(),
        );
    }
    let older = || {
        (
            DeliveryProblem::Unverified,
            "Flux has not reported on the latest spec yet, so its conditions describe an older one."
                .into(),
        )
    };
    if !current && ready.is_some() {
        return older();
    }
    let because = |what: &str| match ready {
        Some(ready) => ready.after(what).into(),
        None => what.to_string().into(),
    };
    match report(ready.cloned()) {
        Report::Dependency => (
            DeliveryProblem::Blocked,
            because("It waits for a dependency"),
        ),
        Report::Source(_) => (
            DeliveryProblem::Blocked,
            because("Its source is not usable"),
        ),
        Report::Failed(ready) => (DeliveryProblem::Failed, failed(object, ready).0.into()),
        Report::Working | Report::Earlier => (
            DeliveryProblem::InProgress,
            because("Flux is reconciling it"),
        ),
        Report::None => (
            DeliveryProblem::Unverified,
            "Flux has not reported a Ready condition".into(),
        ),
        // Ready ends a reconcile, which also marks the generation observed.
        Report::Ready if !object.generation_observed() => older(),
        Report::Ready => {
            if let Some(unhealthy) =
                healthy.filter(|healthy| healthy.is("False") && healthy.current)
            {
                return (
                    DeliveryProblem::Failed,
                    unhealthy.after("The health check failed").into(),
                );
            }
            if applied.is_none() || attempted.is_some_and(|attempted| Some(attempted) != applied) {
                return (
                    DeliveryProblem::Unverified,
                    "Flux reports Ready, but not that it applied its last attempted revision"
                        .into(),
                );
            }
            (
                DeliveryProblem::NoneReported,
                "Flux last reported Ready. Whether its source has a newer revision is in the delivery trace. Live Pods were not read.".into(),
            )
        }
    }
}

/// The hold, and what the object last reported before it, in one allocation.
fn suspended(
    reference: &DeliveryObjectRef,
    ready: Option<&Condition<'_>>,
    attempted: Option<&str>,
) -> String {
    let namespace = reference.namespace.as_deref().unwrap_or_default();
    // Before the report, whose length can cut off the rest.
    let (attempt, attempted) =
        attempted.map_or(("", ""), |value| (". Last attempted revision: ", value));
    // Without a reason or message, the readiness beside it says as much.
    let (report, reason, message) = ready
        .map(|ready| (&*ready.reason, &*ready.message))
        .filter(|(reason, message)| !reason.is_empty() || !message.is_empty())
        .map_or(("", "", ""), |(reason, message)| {
            (". Its last report: ", reason, message)
        });
    let between = if reason.is_empty() || message.is_empty() {
        ""
    } else {
        ": "
    };
    [
        &reference.kind,
        " ",
        namespace,
        "/",
        &reference.name,
        " is suspended",
        attempt,
        attempted,
        report,
        reason,
        between,
        message,
    ]
    .concat()
}

/// The Flux object that applies this one, or else the Argo CD Application that tracks it.
fn owner(object: &FluxObject) -> Option<DeliveryListOwner> {
    let mut claims = claims(object);
    let flux = claims.iter().position(|claim| claim.provider == "flux");
    let claim = claims.drain(..).nth(flux.unwrap_or_default())?;
    Some(DeliveryListOwner {
        kind: claim.kind.into(),
        namespace: claim.namespace,
        name: claim.name,
    })
}

fn bounded(text: Cow<'static, str>) -> Cow<'static, str> {
    if text.len() <= MAX_MESSAGE {
        return text;
    }
    match text.char_indices().nth(MAX_MESSAGE) {
        Some((end, _)) => format!("{}…", &text[..end]).into(),
        None => text,
    }
}
