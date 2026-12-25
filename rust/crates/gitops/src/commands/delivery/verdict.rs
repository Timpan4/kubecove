//! Combines controller reports with live observations. A healthy Pod never raises the state: only
//! a controller that reports the available revision applied, or nothing to sync at it, can make a
//! delivery `Delivered`.
use super::evidence;
use super::live::{failing_container, is_workload};
use crate::models::{
    DeliveryBasis, DeliveryBlocker, DeliveryBlockerKind, DeliveryClaim, DeliveryClaimConfirmation,
    DeliveryController, DeliveryDestinationState, DeliveryIdentity, DeliveryObjectRef,
    DeliveryProvider, DeliveryRevisionRole, DeliveryRollout, DeliveryState, DeliveryTrace,
};
use std::fmt::Write as _;

pub(super) fn conclude(trace: &mut DeliveryTrace) {
    let unrelated = unrelated_controller(trace).is_some();
    // A claim that the controller could not confirm never shows a delivery, only a problem.
    let confirmed = trace
        .claims
        .iter()
        .all(|claim| claim.confirmation == DeliveryClaimConfirmation::Confirmed);
    if matches!(
        trace.identity,
        DeliveryIdentity::Verified | DeliveryIdentity::NameOnly
    ) && !trace.claims_conflict
        && !unrelated
        && let [controller] = trace.controllers.as_mut_slice()
        && controller.destination.state == DeliveryDestinationState::SameCluster
        && matches!(
            controller.state,
            DeliveryState::Delivered | DeliveryState::Unverified
        )
    {
        // The controller finished its part, or cannot say. The workloads decide the rest.
        let worst = trace
            .workloads
            .iter()
            .map(|workload| match workload.rollout {
                DeliveryRollout::Failed => (3, DeliveryState::Failed),
                DeliveryRollout::Unknown => (2, DeliveryState::Unverified),
                DeliveryRollout::Progressing => (1, DeliveryState::Progressing),
                DeliveryRollout::Complete => (0, DeliveryState::Delivered),
            })
            .max_by_key(|(rank, _)| *rank);
        // A truncated or unread workload list cannot show that every workload rolled out.
        let unread = controller.state == DeliveryState::Unverified
            || !confirmed
            || (trace.workloads.len() < controller.managed_workloads.len()
                && trace.claims.is_empty());
        trace.state = match worst {
            Some((3, state)) => state,
            _ if unread => DeliveryState::Unverified,
            Some((_, state)) => state,
            None => DeliveryState::Delivered,
        };
        if trace.state == DeliveryState::Failed {
            let blockers: Vec<_> = trace.workloads.iter().filter_map(rollout_blocker).collect();
            controller.blockers.extend(blockers);
        }
    } else if let [controller] = trace.controllers.as_slice()
        && !trace.claims_conflict
        && !unrelated
        && controller.state != DeliveryState::Delivered
    {
        trace.state = controller.state;
    }
    trace.summary = summary(trace);
}

/// Why the only controller's report says nothing about the traced workload, although the workload
/// claims it.
fn unrelated_controller(trace: &DeliveryTrace) -> Option<String> {
    let [controller] = trace.controllers.as_slice() else {
        return None;
    };
    if !is_workload(&trace.target.kind) {
        return None;
    }
    let name = format!("{} {}", controller.object.kind, controller.object.name);
    if controller.destination.state != DeliveryDestinationState::SameCluster {
        return Some(format!(
            "This workload claims {name}, but {name} applies to a destination that is not verified as this cluster. Its delivery is unverified."
        ));
    }
    trace
        .claims
        .iter()
        .any(|claim| claim.confirmation == DeliveryClaimConfirmation::NotReported)
        .then(|| {
            format!(
                "This workload claims {name}, but {name} does not list it. Its delivery is unverified."
            )
        })
}

/// The controller of the traced workload that was named by an owner reference but not read. Its
/// claims are unknown.
fn unread_owner(trace: &DeliveryTrace) -> Option<&DeliveryObjectRef> {
    let owner = trace.owner_chain.last()?;
    trace
        .workloads
        .first()
        .is_none_or(|workload| workload.object.uid != owner.uid)
        .then_some(owner)
}

fn rollout_blocker(workload: &crate::models::DeliveryWorkload) -> Option<DeliveryBlocker> {
    if workload.rollout != DeliveryRollout::Failed {
        return None;
    }
    let name = format!("{} {}", workload.object.kind, workload.object.name);
    Some(match failing_container(&workload.pods) {
        Some((pod, container)) => DeliveryBlocker {
            kind: DeliveryBlockerKind::Rollout,
            intentional: false,
            message: format!(
                "{name} did not roll out: {} {} in Pod {} reports {}",
                if container.init {
                    "init container"
                } else {
                    "container"
                },
                container.name,
                pod.object.name,
                container.reason.as_deref().unwrap_or("an error"),
            ),
            evidence: vec![evidence(
                DeliveryBasis::LiveObservation,
                &pod.object,
                &format!("{}.state", container.status_field()),
            )],
            inspect: pod.object.clone(),
            next_eligible_at: None,
        },
        // A Pod has no progress deadline. Without a failing container only its phase says so.
        None if workload.object.kind == "Pod" => DeliveryBlocker {
            kind: DeliveryBlockerKind::Rollout,
            intentional: false,
            message: format!("{name} ended in phase Failed"),
            evidence: vec![evidence(
                DeliveryBasis::LiveObservation,
                &workload.object,
                "status.phase",
            )],
            inspect: workload.object.clone(),
            next_eligible_at: None,
        },
        None => DeliveryBlocker {
            kind: DeliveryBlockerKind::Rollout,
            intentional: false,
            message: format!("{name} exceeded its progress deadline"),
            evidence: vec![evidence(
                DeliveryBasis::LiveObservation,
                &workload.object,
                "status.conditions[Progressing]",
            )],
            inspect: workload.object.clone(),
            next_eligible_at: None,
        },
    })
}

fn summary(trace: &DeliveryTrace) -> String {
    let target = format!("{} {}", trace.target.kind, trace.target.name);
    match trace.identity {
        DeliveryIdentity::Missing => return format!("{target} no longer exists."),
        DeliveryIdentity::Replaced => {
            return format!("{target} was replaced. Reopen it to trace the new object.");
        }
        DeliveryIdentity::Unreadable => return format!("{target} could not be read."),
        DeliveryIdentity::Verified | DeliveryIdentity::NameOnly => {}
    }
    let mut sentences: Vec<String> = running(trace).into_iter().collect();
    if trace.claims_conflict {
        sentences.push(competing_claims(&trace.claims));
    } else if let Some(reason) = unrelated_controller(trace) {
        sentences.push(reason);
    } else if let [controller] = trace.controllers.as_slice() {
        sentences.push(delivery(controller, trace.state));
    } else if let [claim] = trace.claims.as_slice() {
        sentences.push(format!(
            "{} {} claims this workload, but its status could not be read.",
            claim.kind, claim.name
        ));
    } else if let Some(owner) = unread_owner(trace) {
        sentences.push(format!(
            "{} {} controls it and could not be traced, so whether Argo CD or Flux manages it is unknown.",
            owner.kind, owner.name
        ));
    } else {
        sentences.push("No Argo CD or Flux claim was found on it.".into());
    }
    sentences.join(" ")
}

/// Names the first two claims, so neither controller looks like the only one.
fn competing_claims(claims: &[DeliveryClaim]) -> String {
    let named: Vec<String> = claims
        .iter()
        .take(2)
        .map(|claim| format!("{} {}", claim.kind, claim.name))
        .collect();
    let others = match claims.len().saturating_sub(named.len()) {
        0 => String::new(),
        1 => " and 1 more".into(),
        count => format!(" and {count} more"),
    };
    let separator = if others.is_empty() { " and " } else { ", " };
    format!(
        "{}{others} claim this workload, so its delivery is unverified.",
        named.join(separator)
    )
}

/// Images that the kubelet reports, not the ones a template or a Pod spec asks for. A running
/// container keeps its old image for a while after its Pod spec is edited in place.
fn running(trace: &DeliveryTrace) -> Option<String> {
    let [workload] = trace.workloads.as_slice() else {
        return None;
    };
    let name = format!("{} {}", workload.object.kind, workload.object.name);
    let images: Option<Vec<&str>> = workload
        .pods
        .iter()
        .flat_map(|pod| &pod.containers)
        .filter(|container| container.ready)
        .map(|container| container.reported_image.as_deref())
        .collect();
    let Some(mut images) = images else {
        return Some(format!("What {name} runs is unverified."));
    };
    images.sort_unstable();
    images.dedup();
    // The Pods that were not read can run other images.
    let runs = if workload.pods_truncated {
        format!("The Pods read of {name} run")
    } else {
        format!("{name} runs")
    };
    Some(match images.as_slice() {
        [] if workload.pods_truncated => format!("What {name} runs is unverified."),
        [] => format!("{name} has no ready containers."),
        // The runtime can report only the ID of an image that was pulled by digest.
        [one] if one.starts_with("sha256:") => {
            format!("{runs} image {}.", short_revision(one, 7))
        }
        [one] => format!("{runs} {one}."),
        [one, two] => format!("{runs} {one} and {two}."),
        many => format!("{runs} {} images.", many.len()),
    })
}

fn delivery(controller: &DeliveryController, state: DeliveryState) -> String {
    let name = format!("{} {}", controller.object.kind, controller.object.name);
    let revision = |role| {
        controller
            .revisions
            .iter()
            .find(|revision| revision.role == role)
    };
    let applied = revision(DeliveryRevisionRole::Applied);
    let available = revision(DeliveryRevisionRole::Available);
    // Argo CD's revisions have an index only when they are of the sources in the spec.
    let earlier_source = controller.provider == DeliveryProvider::Argo
        && applied.is_some_and(|applied| applied.source_index.is_none())
        && available.is_some_and(|available| available.source_index.is_some());
    // Delivered without an index means the sync named other sources. With several, the revision
    // shown can still be of one that did not change.
    let replaced = controller.state == DeliveryState::Delivered
        && [
            DeliveryRevisionRole::Applied,
            DeliveryRevisionRole::Available,
        ]
        .into_iter()
        .all(|role| {
            let mut revisions = controller.revisions.iter();
            revisions.by_ref().any(|revision| revision.role == role)
                && !revisions.any(|revision| revision.role == role)
        });
    let applied = applied.map(|revision| revision.value.as_str());
    let available = available
        .map(|revision| revision.value.as_str())
        .filter(|available| earlier_source || Some(*available) != applied);
    let (applied, available) = short_revisions(applied, available);
    let mut text = match &applied {
        Some(applied) if earlier_source && replaced => {
            format!("{name} last applied {applied} from an earlier source.")
        }
        Some(applied) if earlier_source => {
            format!("{name} last applied {applied}, which may be from an earlier source.")
        }
        Some(applied) => format!("{name} last applied {applied}."),
        None => format!("{name} reports no applied revision."),
    };
    if let Some(available) = available {
        // Argo CD does not sync a commit that changes nothing in the Application.
        let _ = if controller.provider == DeliveryProvider::Argo
            && controller.state == DeliveryState::Delivered
        {
            write!(text, " It found nothing to sync at {available}.")
        } else {
            write!(text, " {available} is available.")
        };
    }
    if let Some(blocker) = controller.blockers.first() {
        let _ = write!(text, " {}.", blocker.message.trim_end_matches('.'));
    } else if state == DeliveryState::Unverified {
        text.push_str(" The evidence does not show whether it was delivered.");
    }
    text
}

/// Both revisions with as few digits as tell them apart, at least seven.
fn short_revisions(
    applied: Option<&str>,
    available: Option<&str>,
) -> (Option<String>, Option<String>) {
    let short = |digits| {
        (
            applied.map(|revision| short_revision(revision, digits)),
            available.map(|revision| short_revision(revision, digits)),
        )
    };
    if applied == available {
        return short(7);
    }
    (7..40)
        .map(short)
        .find(|(applied, available)| applied != available)
        .unwrap_or_else(|| (applied.map(str::to_string), available.map(str::to_string)))
}

/// Shortens each commit or digest to `digits`, as `main@sha1:6f2d1c8`.
fn short_revision(revision: &str, digits: usize) -> String {
    let mut result = String::with_capacity(revision.len());
    let mut hex = String::new();
    let flush = |hex: &mut String, result: &mut String| {
        result.push_str(if hex.len() >= 40 { &hex[..digits] } else { hex });
        hex.clear();
    };
    for character in revision.chars() {
        if character.is_ascii_hexdigit() {
            hex.push(character);
        } else {
            flush(&mut hex, &mut result);
            result.push(character);
        }
    }
    flush(&mut hex, &mut result);
    result
}
