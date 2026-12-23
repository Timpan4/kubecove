//! How a Job ended, the Pods that show why, and the last runs of a `CronJob`.
use super::{Reads, condition, controlled_by, time};
use crate::models::{
    AppError, CronJobRuns, CronRun, DeliveryGapReason, FailedContainer, FailedPod, JobOutcome,
    JobState, ReportedCondition,
};
use k8s_openapi::api::batch::v1::{CronJob, Job, JobCondition, JobStatus};
use k8s_openapi::api::core::v1::{ContainerStatus, Pod};
use kube::api::ListParams;
use kube::core::Selector;
use std::cmp::Reverse;

const MAX_PODS: usize = 200;
const MAX_JOBS: usize = 1000;
const SHOWN_PODS: usize = 5;
const SHOWN_RUNS: usize = 5;

/// The condition that ends a Job. `FailureTarget` is set first, while its Pods still terminate.
pub(super) fn final_condition(status: &JobStatus) -> Option<&JobCondition> {
    ["Failed", "Complete", "FailureTarget"]
        .into_iter()
        .find_map(|wanted| {
            let conditions = status.conditions.iter().flatten();
            conditions
                .into_iter()
                .find(|item| item.type_ == wanted && item.status == "True")
        })
}

fn state(job: &Job) -> (JobState, Option<ReportedCondition>) {
    let status = job.status.as_ref();
    let found = status.and_then(final_condition);
    let suspended = job.spec.as_ref().and_then(|spec| spec.suspend) == Some(true);
    let state = match found.map(|item| item.type_.as_str()) {
        Some("Complete") => JobState::Complete,
        Some(_) => JobState::Failed,
        None if suspended => JobState::Suspended,
        None => JobState::Running,
    };
    let reported = found.map(|item| {
        condition(
            &item.type_,
            &item.status,
            item.reason.as_ref(),
            item.message.as_ref(),
            item.last_transition_time.as_ref(),
        )
    });
    (state, reported)
}

pub(super) async fn outcome(reads: &mut Reads, job: &Job) -> Result<JobOutcome, AppError> {
    let (state, condition) = state(job);
    let spec = job.spec.clone().unwrap_or_default();
    let status = job.status.clone().unwrap_or_default();
    let failed = status.failed.unwrap_or(0);
    let mut outcome = JobOutcome {
        state,
        condition,
        failed,
        succeeded: status.succeeded.unwrap_or(0),
        active: status.active.unwrap_or(0),
        completions: spec.completions,
        backoff_limit: spec.backoff_limit,
        active_deadline_seconds: spec.active_deadline_seconds,
        failed_pods: Vec::new(),
    };
    // Containers that restart in place fail without a failed Pod, so a running Job is read too.
    if matches!(state, JobState::Complete | JobState::Suspended) && failed == 0 {
        return Ok(outcome);
    }
    let Some(uid) = job.metadata.uid.as_deref() else {
        return Ok(outcome);
    };
    let Some(Ok(selector)) = spec.selector.map(Selector::try_from) else {
        reads.gap(
            DeliveryGapReason::NotReported,
            "Pods of the Job: the Job has no usable selector.".into(),
            None,
        );
        return Ok(outcome);
    };
    let params = ListParams::default().labels_from(&selector);
    let what = "Pods of the Job";
    let api = reads.api::<Pod>();
    let Some(pods) = reads.list::<_, Pod>(api, params, MAX_PODS, what).await? else {
        return Ok(outcome);
    };
    let owned = pods
        .items
        .into_iter()
        .filter(|pod| controlled_by(&pod.metadata, uid));
    let (mut left, mut shown) = (0, Vec::new());
    for pod in owned {
        let phase = pod
            .status
            .as_ref()
            .and_then(|status| status.phase.as_deref());
        left += i32::from(phase == Some("Failed"));
        // A succeeded Pod can still hold the non-zero exit of a stopped sidecar.
        if phase == Some("Succeeded") {
            continue;
        }
        let containers = failed_containers(&pod);
        if phase == Some("Failed") || !containers.is_empty() {
            shown.push((pod, containers));
        }
    }
    if !pods.complete {
        reads.gap(
            DeliveryGapReason::Truncated,
            format!("{what}: only {MAX_PODS} were read. Later failures may be missing."),
            None,
        );
    } else if left < failed {
        reads.gap(
            DeliveryGapReason::Missing,
            format!(
                "{} of {failed} failed Pods no longer exist. Their exit codes and logs are gone from the cluster.",
                failed - left
            ),
            None,
        );
    }
    shown.sort_by_key(|(pod, _)| {
        Reverse(
            pod.metadata
                .creation_timestamp
                .as_ref()
                .map(|created| created.0),
        )
    });
    if shown.len() > SHOWN_PODS {
        reads.gap(
            DeliveryGapReason::Truncated,
            format!(
                "Showing the {SHOWN_PODS} newest of {} Pods with failures.",
                shown.len()
            ),
            None,
        );
    }
    outcome.failed_pods = shown
        .into_iter()
        .take(SHOWN_PODS)
        .map(|(pod, containers)| {
            let name = pod.metadata.name.as_deref().unwrap_or_default();
            FailedPod {
                object: reads.reference("Pod", name, pod.metadata.uid.as_deref()),
                reason: pod.status.and_then(|status| status.reason),
                containers,
            }
        })
        .collect();
    Ok(outcome)
}

fn failed_containers(pod: &Pod) -> Vec<FailedContainer> {
    let Some(status) = &pod.status else {
        return Vec::new();
    };
    let init = status.init_container_statuses.iter().flatten();
    let regular = status.container_statuses.iter().flatten();
    let specs = pod.spec.iter().flat_map(|spec| &spec.init_containers);
    let sidecars: Vec<_> = specs
        .flatten()
        .filter(|container| container.restart_policy.as_deref() == Some("Always"))
        .map(|container| container.name.as_str())
        .collect();
    // The kubelet stops sidecars once the Pod is done. One that restarts is still a failure.
    let stopped = |container: &ContainerStatus| {
        let state = container.state.as_ref();
        sidecars.contains(&container.name.as_str())
            && state.is_some_and(|state| state.terminated.is_some())
    };
    init.filter(|container| !stopped(container))
        .filter_map(|container| failure(container, true))
        .chain(regular.filter_map(|container| failure(container, false)))
        .collect()
}

/// The current termination, or the previous one of a container that restarted.
fn failure(container: &ContainerStatus, init: bool) -> Option<FailedContainer> {
    let current = container.state.as_ref();
    let current = current.and_then(|state| state.terminated.as_ref());
    let last = container.last_state.as_ref();
    let last = last.and_then(|state| state.terminated.as_ref());
    let ended = current.or(last)?;
    (ended.exit_code != 0).then(|| FailedContainer {
        name: container.name.clone(),
        init,
        exit_code: ended.exit_code,
        signal: ended.signal.filter(|signal| *signal != 0),
        reason: ended.reason.clone().filter(|reason| !reason.is_empty()),
        finished_at: time(ended.finished_at.as_ref()),
        previous: current.is_none(),
    })
}

pub(super) async fn runs(reads: &mut Reads, cron: &CronJob) -> Result<CronJobRuns, AppError> {
    let spec = cron.spec.clone();
    let status = cron.status.clone().unwrap_or_default();
    let mut result = CronJobRuns {
        schedule: spec.schedule,
        time_zone: spec.time_zone,
        suspended: spec.suspend == Some(true),
        last_schedule_at: time(status.last_schedule_time.as_ref()),
        last_success_at: time(status.last_successful_time.as_ref()),
        runs: Vec::new(),
        older_runs: 0,
    };
    let Some(uid) = cron.metadata.uid.as_deref() else {
        return Ok(result);
    };
    let what = "Jobs of the CronJob";
    let api = reads.api::<Job>();
    let jobs = reads
        .list::<_, Job>(api, ListParams::default(), MAX_JOBS, what)
        .await?;
    let Some(jobs) = jobs else {
        return Ok(result);
    };
    let mut owned = jobs.items;
    owned.retain(|job| controlled_by(&job.metadata, uid));
    if !jobs.complete {
        reads.gap(
            DeliveryGapReason::Truncated,
            format!("{what}: only {MAX_JOBS} Jobs in the namespace were read. Newer runs may be missing."),
            None,
        );
    } else if owned.is_empty() && result.last_schedule_at.is_some() {
        reads.gap(
            DeliveryGapReason::Missing,
            "The CronJob has run, but none of its Jobs exist any more.".into(),
            None,
        );
    }
    owned.sort_by_key(|job| {
        Reverse(
            job.metadata
                .creation_timestamp
                .as_ref()
                .map(|created| created.0),
        )
    });
    result.older_runs = owned.len().saturating_sub(SHOWN_RUNS);
    result.runs = owned
        .iter()
        .take(SHOWN_RUNS)
        .map(|job| {
            let (state, condition) = state(job);
            let status = job.status.as_ref();
            let name = job.metadata.name.as_deref().unwrap_or_default();
            let completed = time(status.and_then(|status| status.completion_time.as_ref()));
            let ended = condition.as_ref();
            CronRun {
                object: reads.reference("Job", name, job.metadata.uid.as_deref()),
                state,
                failed: status.and_then(|status| status.failed).unwrap_or(0),
                started_at: time(status.and_then(|status| status.start_time.as_ref())),
                finished_at: completed
                    .or_else(|| ended.and_then(|ended| ended.last_transition_at.clone())),
                reason: condition.and_then(|condition| condition.reason),
            }
        })
        .collect();
    Ok(result)
}
