//! The card's text, mirroring `rollout-diagnosis/presentation.ts`.

use crate::ui::Tone;
use kubecove_lib::models::{
    ResourceFields, ResourceSummary, RolloutCondition, RolloutDiagnosis, RolloutEvidence,
    RolloutFailure, RolloutFailureKind, RolloutGapStatus, RolloutImage, RolloutObjectRef,
    RolloutReplicas, RolloutRevision, RolloutState,
};

pub(super) const REGISTRY_REASON_UNAVAILABLE: &str = "The registry's reason is not available.";

pub(super) fn state(state: RolloutState) -> (&'static str, Tone) {
    match state {
        RolloutState::Healthy => ("Healthy", Tone::Neutral),
        RolloutState::Progressing => ("In progress", Tone::Warning),
        RolloutState::Stuck => ("Stuck", Tone::Error),
        RolloutState::Unavailable => ("Unavailable", Tone::Error),
        RolloutState::Paused => ("Paused", Tone::Warning),
        RolloutState::Unknown => ("Unknown", Tone::Neutral),
        RolloutState::NotApplicable => ("Not a rollout", Tone::Neutral),
    }
}

pub(super) fn object(object: &RolloutObjectRef) -> String {
    format!("{} {}", object.kind, object.name)
}

pub(super) fn identity(object_ref: &RolloutObjectRef) -> String {
    format!(
        "{} / {} / {}, UID {}",
        object_ref.cluster,
        object_ref.namespace,
        object(object_ref),
        object_ref.uid
    )
}

pub(super) fn evidence(evidence: &RolloutEvidence) -> String {
    format!("From {} of {}", evidence.path, object(&evidence.object))
}

pub(super) fn resource(object: &RolloutObjectRef) -> ResourceSummary {
    ResourceSummary::from(ResourceFields {
        kind: object.kind.clone(),
        cluster: object.cluster.clone(),
        name: object.name.clone(),
        namespace: Some(object.namespace.clone()),
        age: String::new(),
        api_version: Some(object.api_version.clone()),
        group: None,
        version: None,
        plural: None,
        namespaced: None,
        dynamic: None,
        health: Default::default(),
        health_assessment: Default::default(),
        created_at: None,
        status: None,
        ready: None,
        restarts: None,
        owner_ref: None,
        uid: Some(object.uid.clone()),
        controller_owner: None,
        argo_app: None,
        helm_release: None,
        git_ops_ownership_partial: false,
        git_ops_owner: None,
        printer: None,
    })
}

pub(super) fn replicas(replicas: &RolloutReplicas) -> String {
    format!(
        "{} of {} available, {} updated, {} affected",
        replicas.available, replicas.desired, replicas.updated, replicas.affected
    )
}

pub(super) fn revision(revision: &RolloutRevision) -> String {
    let name = revision
        .revision
        .map_or("Revision not recorded".to_owned(), |number| {
            format!("Revision {number}")
        });
    format!("{name}, {} available", revision.available)
}

pub(super) fn image(image: &RolloutImage) -> String {
    let name = if image.image.is_empty() {
        "image not reported"
    } else {
        &image.image
    };
    format!("{}: {name}", image.container)
}

pub(super) fn missing_last_available(diagnosis: &RolloutDiagnosis) -> &'static str {
    if diagnosis
        .gaps
        .iter()
        .any(|gap| gap.kind == "ReplicaSet" && gap.status != RolloutGapStatus::Missing)
    {
        "Not known, because not every ReplicaSet could be read."
    } else {
        "No other ReplicaSet has available replicas."
    }
}

pub(super) fn failure_title(failure: &RolloutFailure) -> String {
    match &failure.container {
        None if failure.kind == RolloutFailureKind::NotReady => "Pod readiness".to_owned(),
        None => "Pod scheduling".to_owned(),
        Some(name) if failure.init_container => format!("Init container {name}"),
        Some(name) => format!("Container {name}"),
    }
}

/// The revision row above already names this container's image.
pub(super) fn names_new_image(diagnosis: &RolloutDiagnosis, failure: &RolloutFailure) -> bool {
    diagnosis.new_revision.as_ref().is_some_and(|revision| {
        revision.images.iter().any(|image| {
            Some(&image.container) == failure.container.as_ref()
                && image.init == failure.init_container
                && Some(&image.image) == failure.image.as_ref()
        })
    })
}

/// A back-off message holds the image and the registry's reason, which each have their own line.
pub(super) fn repeats_image_pull(failure: &RolloutFailure) -> bool {
    let Some(message) = &failure.message else {
        return false;
    };
    let image = failure.image.as_deref().unwrap_or_default();
    failure.kind == RolloutFailureKind::ImagePull
        && (*message == format!("Back-off pulling image \"{image}\"")
            || failure
                .registry_reason
                .as_ref()
                .is_some_and(|reason| message.contains(&reason.message)))
}

pub(super) fn affected(failure: &RolloutFailure) -> String {
    if failure.affected == 1 {
        "1 Pod affected".to_owned()
    } else {
        format!("{} Pods affected", failure.affected)
    }
}

pub(super) fn condition(condition: &RolloutCondition) -> String {
    let state = format!(
        "Condition {} is {}",
        condition.condition_type, condition.status
    );
    match &condition.reason {
        Some(reason) => format!("{state}: {reason}"),
        None => state,
    }
}
