//! Turns the collected evidence into one state, summary and next steps.

use super::objects::{Scope, object_ref, revision_number};
use super::pods::ReadinessDeadline;
use crate::commands::helpers::{k8s_creation_timestamp_to_rfc3339, k8s_timestamp_to_datetime};
use crate::models::{
    HealthAssessment, HealthAssessmentEvidence, HealthAssessmentInput, HealthAssessmentSource,
    HealthAssessmentState, RolloutCondition, RolloutDiagnosis, RolloutEvent, RolloutEvidence,
    RolloutEvidenceSource, RolloutFailure, RolloutFailureKind, RolloutGap, RolloutImage,
    RolloutNextStep, RolloutNextTab, RolloutObjectRef, RolloutReplicas, RolloutRevision,
    RolloutState, evaluate_health, redact_sensitive_detail,
};
use chrono::Utc;
use k8s_openapi::api::apps::v1::{Deployment, DeploymentCondition, ReplicaSet};
use k8s_openapi::api::core::v1::PodTemplateSpec;
use serde_json::json;
use std::collections::HashSet;

const MAX_NEXT_STEPS: usize = 4;
/// Pods named per failure.
const MAX_FAILURE_PODS: usize = 5;

pub(super) struct Findings {
    pub(super) deployment: Option<Deployment>,
    pub(super) deployment_ref: Option<RolloutObjectRef>,
    pub(super) new_set: Option<ReplicaSet>,
    /// The Deployment was paused before its latest template got a `ReplicaSet`.
    pub(super) held_back: bool,
    /// The Pod's owner, when the chain could not be followed to the end.
    pub(super) owner_set: Option<RolloutObjectRef>,
    pub(super) last_available: Option<ReplicaSet>,
    /// Active Pods of the new revision that are not ready.
    pub(super) waiting_pods: Vec<RolloutObjectRef>,
    pub(super) failures: Vec<RolloutFailure>,
    pub(super) events: Vec<RolloutEvent>,
    pub(super) gaps: Vec<RolloutGap>,
}

#[derive(Clone, Copy)]
struct Counts {
    desired: i32,
    total: i32,
    updated: i32,
    ready: i32,
    available: i32,
}

fn counts(deployment: &Deployment) -> Counts {
    let status = deployment.status.as_ref();
    let count = |value: Option<i32>| value.unwrap_or(0);
    Counts {
        desired: deployment.spec.replicas.unwrap_or(1),
        total: count(status.and_then(|status| status.replicas)),
        updated: count(status.and_then(|status| status.updated_replicas)),
        ready: count(status.and_then(|status| status.ready_replicas)),
        available: count(status.and_then(|status| status.available_replicas)),
    }
}

/// Whether the reported status describes the current Deployment spec.
pub(super) fn is_observed(deployment: &Deployment) -> bool {
    let observed = deployment
        .status
        .as_ref()
        .and_then(|status| status.observed_generation)
        .unwrap_or(0);
    observed >= deployment.metadata.generation.unwrap_or(0)
}

/// Every replica runs the current revision, as `kubectl rollout status` checks.
fn is_rolled_out(counts: Counts) -> bool {
    counts.updated >= counts.desired && counts.total <= counts.updated
}

pub(super) fn is_complete(deployment: &Deployment) -> bool {
    let counts = counts(deployment);
    // Without replicas, the counts of a paused change that never started look the same.
    let undecided = is_paused(deployment) && counts.desired == 0;
    is_observed(deployment)
        && is_rolled_out(counts)
        && counts.available >= counts.updated
        && !undecided
}

fn is_paused(deployment: &Deployment) -> bool {
    deployment.spec.paused == Some(true)
}

/// Whether `set`, which the Deployment's revision names, is from before a change made while
/// paused. The controller then creates no `ReplicaSet` and leaves the annotation as it was. It
/// finds the new one by its template, and so does this.
pub(super) fn is_held_back(deployment: &Deployment, set: &ReplicaSet) -> bool {
    is_paused(deployment)
        && set.spec.template.as_ref().is_some_and(|template| {
            without_hash(template) != without_hash(&deployment.spec.template)
        })
}

/// The controller adds this label to the template of each `ReplicaSet`.
fn without_hash(template: &PodTemplateSpec) -> PodTemplateSpec {
    let mut template = template.clone();
    if let Some(labels) = template
        .metadata
        .as_mut()
        .and_then(|metadata| metadata.labels.as_mut())
    {
        labels.remove("pod-template-hash");
    }
    template
}

fn empty(scope: &Scope, state: RolloutState, summary: String) -> RolloutDiagnosis {
    RolloutDiagnosis {
        cluster: scope.cluster.clone(),
        namespace: scope.namespace.clone(),
        state,
        summary,
        health: HealthAssessment::default(),
        deployment: None,
        replicas: None,
        conditions: Vec::new(),
        new_revision: None,
        last_available: None,
        failures: Vec::new(),
        events: Vec::new(),
        gaps: Vec::new(),
        next: Vec::new(),
        observed: Vec::new(),
        unobserved_pods: 0,
    }
}

pub(super) fn not_applicable(scope: &Scope, kind: &str) -> RolloutDiagnosis {
    empty(
        scope,
        RolloutState::NotApplicable,
        format!("This {kind} does not belong to a Deployment."),
    )
}

pub(super) fn healthy(scope: &Scope, deployment: &Deployment) -> RolloutDiagnosis {
    let summary = "The rollout is complete and every replica is available.".to_owned();
    let deployment_ref = object_ref(scope, deployment);
    let counts = counts(deployment);
    RolloutDiagnosis {
        health: health(
            vec![concern(
                json!({"desired": counts.desired, "available": counts.available}),
                HealthAssessmentState::Healthy,
                summary.clone(),
            )],
            true,
        ),
        replicas: Some(replicas(counts, 0, &deployment_ref)),
        deployment: Some(deployment_ref),
        ..empty(scope, RolloutState::Healthy, summary)
    }
}

pub(super) fn build(scope: &Scope, mut findings: Findings) -> RolloutDiagnosis {
    let affected = findings
        .failures
        .iter()
        .flat_map(|failure| failure.pods.iter().map(|pod| pod.uid.as_str()))
        .collect::<HashSet<_>>()
        .len();
    for failure in &mut findings.failures {
        failure.pods.truncate(MAX_FAILURE_PODS);
    }
    let counts = findings.deployment.as_ref().map(counts);
    let conditions = match (&findings.deployment, &findings.deployment_ref) {
        (Some(deployment), Some(object)) => blocking_conditions(deployment, object),
        _ => Vec::new(),
    };
    let new_revision = findings.new_set.as_ref().map(|set| revision(scope, set));
    let last_available = findings
        .last_available
        .as_ref()
        .map(|set| revision(scope, set));
    let state = state(&findings, &conditions);
    let summary = summarize(state, &findings, &conditions, counts, new_revision.as_ref());
    let next = next_steps(&findings, &conditions, new_revision.as_ref());
    RolloutDiagnosis {
        health: assess(state, &findings, &conditions, &summary),
        replicas: counts
            .zip(findings.deployment_ref.as_ref())
            .map(|(counts, object)| replicas(counts, affected, object)),
        deployment: findings.deployment_ref,
        conditions,
        new_revision,
        last_available,
        failures: findings.failures,
        events: findings.events,
        gaps: findings.gaps,
        next,
        ..empty(scope, state, summary)
    }
}

fn state(findings: &Findings, conditions: &[RolloutCondition]) -> RolloutState {
    let Some(deployment) = &findings.deployment else {
        return RolloutState::Unknown;
    };
    // Conditions from before the latest spec change do not describe it.
    let observed = is_observed(deployment);
    let counts = counts(deployment);
    if observed && is_rolled_out(counts) && finished_before(deployment) {
        return RolloutState::Unavailable;
    }
    let blocked = observed && !findings.held_back && conditions.iter().any(is_blocking);
    if blocked || !findings.failures.is_empty() {
        RolloutState::Stuck
    } else if is_paused(deployment) {
        RolloutState::Paused
    } else if findings
        .gaps
        .iter()
        .any(|gap| gap.kind == "Pod" || (gap.kind == "ReplicaSet" && observed))
    {
        RolloutState::Unknown
    } else {
        RolloutState::Progressing
    }
}

fn condition<'a>(deployment: &'a Deployment, kind: &str) -> Option<&'a DeploymentCondition> {
    deployment
        .status
        .as_ref()?
        .conditions
        .iter()
        .flatten()
        .find(|condition| condition.type_.as_deref() == Some(kind))
}

fn finished_before(deployment: &Deployment) -> bool {
    condition(deployment, "Progressing").is_some_and(|condition| {
        condition.status.as_deref() == Some("True")
            && condition.reason.as_deref() == Some("NewReplicaSetAvailable")
    })
}

/// How long an unready Pod may be starting, and what the Deployment already
/// says about it: Kubernetes gave up on the rollout, or finished it earlier.
pub(super) fn readiness_deadline(deployment: &Deployment) -> ReadinessDeadline {
    let observed = is_observed(deployment);
    let progressing = condition(deployment, "Progressing").filter(|_| observed);
    // Kubernetes moves this time with each sign of progress, and keeps it once the rollout
    // finished or timed out.
    let since = progressing.and_then(|condition| {
        let changed = condition.last_transition_time.as_ref();
        let time = condition.last_update_time.as_ref().or(changed)?;
        k8s_timestamp_to_datetime(&time.0)
    });
    let gave_up = progressing
        .is_some_and(|condition| condition.reason.as_deref() == Some("ProgressDeadlineExceeded"));
    let finished = is_rolled_out(counts(deployment)) && finished_before(deployment);
    let default = ReadinessDeadline::DEFAULT.seconds;
    let seconds = deployment.spec.progress_deadline_seconds.unwrap_or(default);
    let waiting = !gave_up && !finished_before(deployment) && !is_paused(deployment);
    ReadinessDeadline {
        seconds,
        in_progress: waiting
            && since.is_some_and(|since| {
                Utc::now() - since < chrono::Duration::seconds(seconds.into())
            }),
        gave_up: since.filter(|_| gave_up),
        completed: since.filter(|_| finished),
    }
}

/// A condition that holds the rollout back, rather than one that follows from it.
fn is_blocking(condition: &RolloutCondition) -> bool {
    match condition.condition_type.as_str() {
        "Progressing" => condition.reason.as_deref() == Some("ProgressDeadlineExceeded"),
        "ReplicaFailure" => true,
        _ => false,
    }
}

fn blocking_conditions(
    deployment: &Deployment,
    object: &RolloutObjectRef,
) -> Vec<RolloutCondition> {
    [
        ("Progressing", "False"),
        ("ReplicaFailure", "True"),
        ("Available", "False"),
    ]
    .into_iter()
    .filter_map(|(kind, bad)| {
        let condition = condition(deployment, kind)?;
        (condition.status.as_deref() == Some(bad)).then(|| RolloutCondition {
            condition_type: kind.to_owned(),
            status: bad.to_owned(),
            reason: condition.reason.clone(),
            message: condition.message.as_deref().map(redact_sensitive_detail),
            evidence: RolloutEvidence {
                source: RolloutEvidenceSource::Condition,
                object: object.clone(),
                path: format!("condition {kind}"),
            },
        })
    })
    .collect()
}

fn replicas(counts: Counts, affected: usize, object: &RolloutObjectRef) -> RolloutReplicas {
    RolloutReplicas {
        desired: counts.desired,
        total: counts.total,
        updated: counts.updated,
        ready: counts.ready,
        available: counts.available,
        affected,
        evidence: RolloutEvidence {
            source: RolloutEvidenceSource::Status,
            object: object.clone(),
            path: "status.availableReplicas".to_owned(),
        },
    }
}

fn revision(scope: &Scope, set: &ReplicaSet) -> RolloutRevision {
    let object = object_ref(scope, set);
    let status = set.status.as_ref();
    let number = revision_number(&set.metadata);
    let evidence = |source, path: &str| RolloutEvidence {
        source,
        object: object.clone(),
        path: path.to_owned(),
    };
    let mut sources = vec![evidence(
        RolloutEvidenceSource::OwnerReference,
        "metadata.ownerReferences",
    )];
    if number.is_some() {
        sources.push(evidence(
            RolloutEvidenceSource::Annotation,
            &format!("annotation {}", super::objects::REVISION_ANNOTATION),
        ));
    }
    let pod_spec = set
        .spec
        .template
        .as_ref()
        .and_then(|template| template.spec.as_ref());
    let images = pod_spec
        .into_iter()
        .flat_map(|spec| {
            let init = spec.init_containers.iter().flatten().map(|c| (true, c));
            init.chain(spec.containers.iter().map(|c| (false, c)))
        })
        .map(|(init, container)| RolloutImage {
            container: container.name.clone(),
            image: container.image.clone().unwrap_or_default(),
            init,
        })
        .collect();
    RolloutRevision {
        revision: number,
        created_at: k8s_creation_timestamp_to_rfc3339(&set.metadata.creation_timestamp),
        desired: set.spec.replicas.unwrap_or(0),
        ready: status.and_then(|status| status.ready_replicas).unwrap_or(0),
        available: status
            .and_then(|status| status.available_replicas)
            .unwrap_or(0),
        images,
        evidence: sources,
        object,
    }
}

fn summarize(
    state: RolloutState,
    findings: &Findings,
    conditions: &[RolloutCondition],
    counts: Option<Counts>,
    new: Option<&RolloutRevision>,
) -> String {
    let subject = new
        .and_then(|new| new.revision)
        .map_or("The rollout".to_owned(), |number| {
            format!("Revision {number}")
        });
    let cause = findings.failures.first().map(|failure| {
        // Pods that fail in another way are not counted under this cause.
        let affected = failure.affected;
        let others = match findings.failures.len() - 1 {
            0 => String::new(),
            1 => ", and 1 other failure".to_owned(),
            count => format!(", and {count} other failures"),
        };
        if failure.kind == RolloutFailureKind::NotReady {
            let pods = if affected == 1 {
                "1 Pod runs".to_owned()
            } else {
                format!("{affected} Pods run")
            };
            return match &failure.container {
                Some(container) => format!("{pods} but {container} is not ready{others}"),
                None => format!("{pods} but the Pod condition is not ready{others}"),
            };
        }
        let pods = if affected == 1 {
            "1 Pod fails".to_owned()
        } else {
            format!("{affected} Pods fail")
        };
        match &failure.container {
            Some(container) => format!("{pods} with {} in {container}{others}", failure.reason),
            None => format!("{pods} with {}{others}", failure.reason),
        }
    });
    let blocked = conditions
        .iter()
        .find(|condition| is_blocking(condition))
        .map(|condition| {
            let reason = condition.reason.as_deref();
            format!(
                "the Deployment reports {}",
                reason.unwrap_or(&condition.condition_type)
            )
        });
    let first = match state {
        RolloutState::Stuck => {
            let cause = cause
                .or(blocked)
                .unwrap_or_else(|| "a failure is reported".to_owned());
            format!("{subject} is stuck: {cause}.")
        }
        RolloutState::Unavailable => match cause {
            Some(cause) => format!("{subject} finished rolling out earlier, but now {cause}."),
            None => format!(
                "{subject} finished rolling out earlier, but not every replica is available now."
            ),
        },
        RolloutState::Paused if findings.held_back => {
            "The rollout is paused, and the latest change is not rolled out.".to_owned()
        }
        RolloutState::Paused => "The rollout is paused.".to_owned(),
        RolloutState::Unknown => match cause {
            Some(cause) => format!("{cause}. Its rollout could not be read."),
            None => "The rollout is not complete, and some of its evidence could not be read."
                .to_owned(),
        },
        // Without the new ReplicaSet, no Pods were read.
        RolloutState::Progressing if !findings.deployment.as_ref().is_some_and(is_observed) => {
            "Kubernetes has not processed the latest Deployment change. No Pods were checked."
                .to_owned()
        }
        RolloutState::Progressing => {
            format!("{subject} is still rolling out. No Pod reports a failure.")
        }
        RolloutState::Healthy | RolloutState::NotApplicable => String::new(),
    };
    match counts {
        Some(counts) => format!(
            "{first} {} of {} replicas are available.",
            counts.available, counts.desired
        ),
        None => first,
    }
}

fn next_steps(
    findings: &Findings,
    conditions: &[RolloutCondition],
    new: Option<&RolloutRevision>,
) -> Vec<RolloutNextStep> {
    let mut steps: Vec<RolloutNextStep> = Vec::new();
    let mut offer = |object: &RolloutObjectRef, tab: RolloutNextTab| {
        if steps.len() >= MAX_NEXT_STEPS
            || steps
                .iter()
                .any(|step| step.object == *object && step.tab == tab)
        {
            return;
        }
        let action = match tab {
            RolloutNextTab::Details => "Details of",
            RolloutNextTab::Events => "Events of",
            RolloutNextTab::Logs => "Logs of",
            RolloutNextTab::Revisions => "Compare revisions of",
        };
        steps.push(RolloutNextStep {
            label: format!("{action} {} {}", object.kind, object.name),
            object: object.clone(),
            tab,
        });
    };
    for failure in &findings.failures {
        let Some(pod) = failure.pods.first() else {
            continue;
        };
        offer(
            pod,
            match failure.kind {
                RolloutFailureKind::CrashLoop | RolloutFailureKind::ContainerExit => {
                    RolloutNextTab::Logs
                }
                RolloutFailureKind::ContainerConfig => RolloutNextTab::Details,
                // Failed readiness probes are only reported as Events.
                RolloutFailureKind::ImagePull
                | RolloutFailureKind::Unschedulable
                | RolloutFailureKind::NotReady => RolloutNextTab::Events,
            },
        );
    }
    if findings.failures.is_empty() {
        if let Some(pod) = findings.waiting_pods.first() {
            offer(pod, RolloutNextTab::Events);
        } else if let Some(new) = new
            && conditions.iter().any(is_blocking)
        {
            offer(&new.object, RolloutNextTab::Events);
        }
    }
    if let (Some(deployment), Some(_), Some(_)) =
        (&findings.deployment_ref, &findings.last_available, new)
    {
        offer(deployment, RolloutNextTab::Revisions);
    }
    if let Some(new) = new {
        offer(&new.object, RolloutNextTab::Details);
    } else if let Some(owner) = &findings.owner_set {
        offer(owner, RolloutNextTab::Details);
    }
    if let Some(deployment) = &findings.deployment_ref {
        offer(deployment, RolloutNextTab::Details);
    }
    steps
}

fn concern(
    raw: serde_json::Value,
    state: HealthAssessmentState,
    reason: String,
) -> HealthAssessmentEvidence {
    HealthAssessmentEvidence {
        source: HealthAssessmentSource::Kubernetes,
        raw,
        state: Some(state),
        current: true,
        reason,
    }
}

fn health(evidence: Vec<HealthAssessmentEvidence>, complete: bool) -> HealthAssessment {
    evaluate_health(HealthAssessmentInput {
        recognized_semantics: true,
        provider_available: complete,
        evidence,
    })
}

/// Events are kept as context. Only current status evidence sets the state.
fn assess(
    state: RolloutState,
    findings: &Findings,
    conditions: &[RolloutCondition],
    summary: &str,
) -> HealthAssessment {
    let mut evidence = Vec::new();
    for failure in &findings.failures {
        evidence.push(concern(
            json!({"reason": failure.reason, "container": failure.container}),
            HealthAssessmentState::Degraded,
            match &failure.container {
                Some(container) => format!("{container}: {}", failure.reason),
                None => failure.reason.clone(),
            },
        ));
    }
    if matches!(state, RolloutState::Stuck | RolloutState::Unavailable) {
        for condition in conditions {
            evidence.push(concern(
                json!({
                    "type": condition.condition_type,
                    "status": condition.status,
                    "reason": condition.reason,
                }),
                HealthAssessmentState::Degraded,
                format!(
                    "Deployment condition {} is {}",
                    condition.condition_type, condition.status
                ),
            ));
        }
    }
    if evidence.is_empty() {
        let fallback = if state == RolloutState::Unknown {
            HealthAssessmentState::Unknown
        } else {
            HealthAssessmentState::NeedsAttention
        };
        evidence.push(concern(json!("incomplete"), fallback, summary.to_owned()));
    }
    evidence.extend(
        findings
            .events
            .iter()
            .map(|event| HealthAssessmentEvidence {
                source: HealthAssessmentSource::WarningEvent,
                raw: json!({"reason": event.reason, "count": event.count}),
                state: None,
                current: false,
                reason: event.reason.clone(),
            }),
    );
    health(evidence, findings.gaps.is_empty())
}
