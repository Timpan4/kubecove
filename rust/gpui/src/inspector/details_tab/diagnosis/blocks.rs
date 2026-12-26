//! The diagnosis as titled rows. `workload-diagnosis.ts` builds the same blocks, so both clients
//! say the same words. Every number names where it was read from.
pub(super) mod capacity;

use super::LogRun;
use crate::incident::condition_rows;
use kubecove_lib::models::{
    AutoscalerStatus, CreationRefusal, CronJobRuns, DeliveryGapReason, DeliveryObjectRef,
    FailedContainer, JobOutcome, JobState, NodeAmount, NodeCapacity, PodScheduling,
    ReportedCondition, ReportedEvent, ResourceDetailsFull, WorkloadDiagnosis,
};
use serde_json::Value;

const NOT_REPORTED: &str = "not reported";

#[derive(Default)]
pub(super) struct Row {
    pub label: String,
    pub value: String,
    /// The object the row names, which the user can open.
    pub open: Option<DeliveryObjectRef>,
    /// The container run whose logs `open` shows.
    pub logs: Option<LogRun>,
}

pub(super) struct Block {
    pub title: String,
    /// Where the numbers come from and what they do not say.
    pub note: Option<String>,
    pub rows: Vec<Row>,
}

type Time<'a> = &'a dyn Fn(&str) -> String;

/// Whether the object shows a state the diagnosis explains, so a healthy object starts no read.
pub(super) fn applies(data: &ResourceDetailsFull) -> bool {
    let summary = &data.summary;
    let Some(status) = data.status.as_ref().filter(|_| {
        summary.dynamic != Some(true)
            && summary
                .namespace
                .as_deref()
                .is_some_and(|name| !name.is_empty())
    }) else {
        return false;
    };
    let conditions = condition_rows(Some(status));
    let is_true = |types: &[&str]| {
        conditions
            .iter()
            .any(|item| item.status == "True" && types.contains(&item.kind.as_str()))
    };
    let count = |key: &str| status.get(key).and_then(Value::as_i64).unwrap_or(0);
    let desired = summary
        .ready
        .as_deref()
        .and_then(|ready| ready.split('/').nth(1)?.parse().ok())
        .unwrap_or(0);
    match summary.kind.as_str() {
        "Pod" => {
            status.get("phase").and_then(Value::as_str) == Some("Pending")
                && data.metadata["deletionTimestamp"].is_null()
                && !is_true(&["PodScheduled"])
        }
        "Deployment" | "ReplicaSet" | "StatefulSet" => {
            is_true(&["ReplicaFailure"]) || count("replicas") < desired
        }
        "DaemonSet" => count("currentNumberScheduled") < count("desiredNumberScheduled"),
        "Job" => {
            count("failed") > 0
                || is_true(&["Failed", "FailureTarget"])
                || (count("active") == 0 && !is_true(&["Complete", "Suspended"]))
        }
        "CronJob" => true,
        _ => false,
    }
}

pub(super) fn blocks(diagnosis: &WorkloadDiagnosis, time: Time) -> Vec<Block> {
    let mut blocks = Vec::new();
    if let Some(scheduling) = &diagnosis.scheduling {
        scheduling_blocks(&mut blocks, scheduling, time);
    }
    if let Some(creation) = &diagnosis.creation {
        creation_blocks(&mut blocks, creation, &diagnosis.object, time);
    }
    if let Some(job) = &diagnosis.job {
        job_blocks(&mut blocks, job, time);
    }
    blocks.extend(
        diagnosis
            .cron_job
            .as_ref()
            .map(|cron| cron_block(cron, time)),
    );
    blocks.extend(diagnosis.autoscalers.iter().flatten().map(autoscaler_block));
    if !blocks.is_empty() && !diagnosis.owners.is_empty() {
        let owners = diagnosis.owners.iter();
        blocks.push(block(
            "Controlled by",
            "Matched by owner UID.",
            owners.map(|owner| opens(&owner.kind, owner)).collect(),
        ));
    }
    if !diagnosis.gaps.is_empty() {
        let gaps = diagnosis.gaps.iter();
        blocks.push(block(
            "Not known",
            "This explanation is partial.",
            gaps.map(|gap| row(gap_label(gap.reason), &gap.message))
                .collect(),
        ));
    }
    blocks
}

fn block(title: impl Into<String>, note: impl Into<String>, rows: Vec<Row>) -> Block {
    Block {
        title: title.into(),
        note: Some(note.into()),
        rows,
    }
}

fn row(label: impl Into<String>, value: impl Into<String>) -> Row {
    Row {
        label: label.into(),
        value: value.into(),
        ..Row::default()
    }
}

/// A row that names `object` and opens it.
fn opens(label: &str, object: &DeliveryObjectRef) -> Row {
    Row {
        open: Some(object.clone()),
        ..row(label, &object.name)
    }
}

fn joined(parts: &[Option<&str>]) -> String {
    let parts = parts.iter().flatten().filter(|part| !part.is_empty());
    parts.copied().collect::<Vec<_>>().join(" · ")
}

fn or_missing<T: ToString>(value: Option<&T>) -> String {
    value.map_or_else(|| NOT_REPORTED.to_owned(), T::to_string)
}

fn gap_label(reason: DeliveryGapReason) -> &'static str {
    match reason {
        DeliveryGapReason::Denied => "Denied",
        DeliveryGapReason::Missing => "Missing",
        DeliveryGapReason::Unavailable => "Unavailable",
        DeliveryGapReason::Truncated => "Truncated",
        DeliveryGapReason::NotReported => "Not reported",
    }
}

fn job_state(state: JobState) -> &'static str {
    match state {
        JobState::Failed => "Failed",
        JobState::Complete => "Complete",
        JobState::Suspended => "Suspended",
        JobState::Running => "Not finished",
    }
}

fn condition_block_rows(condition: Option<&ReportedCondition>) -> Vec<Row> {
    let Some(condition) = condition else {
        return Vec::new();
    };
    let status = joined(&[Some(&condition.status), condition.reason.as_deref()]);
    let mut rows = vec![row(&condition.condition_type, status)];
    if let Some(message) = condition.message.as_deref().filter(|text| !text.is_empty()) {
        rows.push(row("Message", message));
    }
    rows
}

/// The Event text is left out when the condition already shows the same words.
fn event_rows(
    events: &[ReportedEvent],
    condition: Option<&ReportedCondition>,
    time: Time,
) -> Vec<Row> {
    let shown = condition.and_then(|condition| condition.message.as_deref());
    let of = |event: &ReportedEvent| {
        let times = match event.count {
            count if count > 1 => format!("Seen {count} times"),
            _ => "Seen once".to_owned(),
        };
        let last = event.last_seen_at.as_deref();
        let last = last.map(|at| format!("last {}", time(at)));
        let text = match shown == Some(event.message.as_str()) {
            true => "Same message",
            false => &event.message,
        };
        let value = joined(&[Some(text), Some(&times), last.as_deref()]);
        row(format!("{} Event", event.reason), value)
    };
    events.iter().map(of).collect()
}

fn scheduling_blocks(blocks: &mut Vec<Block>, scheduling: &PodScheduling, time: Time) {
    let mut report = condition_block_rows(scheduling.condition.as_ref());
    if let Some(node) = &scheduling.node {
        report.push(row("Assigned node", node));
    }
    if let Some(reasons) = &scheduling.reasons {
        report.extend(reasons.reasons.iter().map(|reason| {
            row(
                format!("{} of {} nodes", reason.nodes, reasons.nodes),
                &reason.text,
            )
        }));
    }
    report.extend(event_rows(
        &scheduling.events,
        scheduling.condition.as_ref(),
        time,
    ));
    if report.is_empty() {
        report.push(row("PodScheduled", NOT_REPORTED));
    }
    let note = match (&scheduling.node, &scheduling.reasons) {
        (Some(_), _) => Some(
            "The Pod has a node, so scheduling is done. Check its containers and Events."
                .to_owned(),
        ),
        (None, Some(reasons)) => Some(format!(
            "Reasons are split from the {}. One node can count toward several.",
            reasons.source
        )),
        (None, None) => None,
    };
    blocks.push(Block {
        title: "Scheduler report".into(),
        note,
        rows: report,
    });
    let requests = scheduling.requests.iter();
    let mut requests: Vec<Row> = requests
        .map(|item| {
            row(
                &item.resource,
                joined(&[Some(&item.amount), Some(&item.basis)]),
            )
        })
        .collect();
    if requests.is_empty() {
        requests.push(row("Requests", "None read from the Pod spec"));
    }
    blocks.push(block(
        "Effective requests",
        "From the Pod spec, counted as the scheduler counts them. Not measured use.",
        requests,
    ));
    if scheduling.node.is_some() {
        return;
    }
    blocks.extend(scheduling.capacity.as_ref().map(capacity_block));
    let constraints = scheduling.constraints.iter();
    let mut constraints: Vec<Row> = constraints
        .map(|item| row(&item.label, joined(&[Some(&item.value), Some(&item.field)])))
        .collect();
    if constraints.is_empty() {
        constraints.push(row("Constraints", "None declared"));
    }
    blocks.push(block(
        "Declared constraints",
        "From the Pod spec. Only required rules, except where marked.",
        constraints,
    ));
    if !scheduling.claims.is_empty() {
        let claims = scheduling.claims.iter();
        blocks.push(block(
            "Volume claims",
            "Phase from the status of each claim.",
            claims
                .map(|claim| opens(claim.phase.as_deref().unwrap_or("Not read"), &claim.object))
                .collect(),
        ));
    }
}

fn capacity_block(capacity: &NodeCapacity) -> Block {
    let nodes = capacity.nodes_read;
    let mut note = match capacity.pods_read {
        None => format!(
            "Allocatable from the status of {nodes} nodes. The requests already on them were not read."
        ),
        Some(pods) => format!(
            "Allocatable from the status of {nodes} nodes, less the requests of {pods} Pods. Not measured use."
        ),
    };
    if capacity.nodes.len() < nodes {
        note.push_str(&format!(" Showing {} nodes.", capacity.nodes.len()));
    }
    let findings = capacity.findings.iter().map(|finding| row("Now", finding));
    let rooms = capacity.nodes.iter().map(|node| {
        let label = match node.cordoned {
            true => format!("{} (cordoned)", node.name),
            false => node.name.clone(),
        };
        let amounts: Vec<_> = node.amounts.iter().map(amount_text).collect();
        row(label, amounts.join(" · "))
    });
    block("Node capacity", note, findings.chain(rooms).collect())
}

fn amount_text(amount: &NodeAmount) -> String {
    let NodeAmount {
        resource,
        allocatable,
        ..
    } = amount;
    let text = match &amount.unrequested {
        None => format!("{resource} {allocatable} allocatable"),
        Some(left) => format!("{resource} {left} unrequested of {allocatable}"),
    };
    match amount.short {
        true => format!("{text} (too little)"),
        false => text,
    }
}

fn creation_blocks(
    blocks: &mut Vec<Block>,
    creation: &CreationRefusal,
    object: &DeliveryObjectRef,
    time: Time,
) {
    let controller = &creation.controller;
    let mut rows = Vec::new();
    if controller.uid != object.uid {
        rows.push(opens(&controller.kind, controller));
    }
    let count = format!("{} of {} exist", creation.observed, creation.desired);
    rows.push(row("Pods", count));
    rows.extend(condition_block_rows(creation.condition.as_ref()));
    rows.extend(event_rows(
        &creation.events,
        creation.condition.as_ref(),
        time,
    ));
    let note = format!(
        "Reported by the {}. The missing Pods have no status or logs.",
        controller.kind
    );
    blocks.push(block("Pod creation refused", note, rows));
    for quota in &creation.quotas {
        let limits = quota.limits.iter().map(|limit| {
            let used = format!(
                "{} used of {}",
                or_missing(limit.used.as_ref()),
                or_missing(limit.hard.as_ref())
            );
            let refused = limit.refused.as_ref();
            let refused = refused.map(|amount| format!("refused Pod asked for {amount}"));
            row(&limit.resource, joined(&[Some(&used), refused.as_deref()]))
        });
        blocks.push(block(
            format!("ResourceQuota {}", quota.object.name),
            "Used and hard from the quota status now, not when the Pod was refused.",
            limits.chain([opens("Quota", &quota.object)]).collect(),
        ));
    }
}

fn autoscaler_block(autoscaler: &AutoscalerStatus) -> Block {
    let replicas = format!(
        "{} now · {} wanted · {} to {} allowed",
        or_missing(autoscaler.current.as_ref()),
        or_missing(autoscaler.desired.as_ref()),
        autoscaler.min,
        autoscaler.max
    );
    let mut rows = vec![row("Replicas", replicas)];
    rows.extend(autoscaler.metrics.iter().map(|metric| {
        let measured = or_missing(metric.measured.as_ref());
        let target = or_missing(metric.target.as_ref());
        row(
            &metric.name,
            format!("measured {measured} · target {target}"),
        )
    }));
    rows.extend(autoscaler.conditions.iter().map(|item| {
        let text = [
            Some(item.status.as_str()),
            item.reason.as_deref(),
            item.message.as_deref(),
        ];
        row(&item.condition_type, joined(&text))
    }));
    rows.push(opens("Autoscaler", &autoscaler.object));
    block(
        format!("HorizontalPodAutoscaler {}", autoscaler.object.name),
        "Measured use and targets from the autoscaler status and spec. They are not requests.",
        rows,
    )
}

fn job_blocks(blocks: &mut Vec<Block>, job: &JobOutcome, time: Time) {
    let mut rows = vec![row("State", job_state(job.state))];
    rows.extend(condition_block_rows(job.condition.as_ref()));
    let attempts = format!(
        "{} failed · {} succeeded · {} active",
        job.failed, job.succeeded, job.active
    );
    rows.push(row("Attempts", attempts));
    if let Some(completions) = job.completions {
        rows.push(row("Completions", format!("{completions} wanted")));
    }
    if let Some(limit) = job.backoff_limit {
        rows.push(row("Backoff limit", limit.to_string()));
    }
    if let Some(seconds) = job.active_deadline_seconds {
        rows.push(row("Deadline", format!("{seconds} seconds")));
    }
    blocks.push(block(
        "Job outcome",
        "Attempts from the Job status, limits from its spec.",
        rows,
    ));
    for pod in &job.failed_pods {
        let reason = pod.reason.iter().map(|reason| row("Pod reason", reason));
        let containers = pod.containers.iter().map(|container| {
            let label = match container.init {
                true => format!("{} (init)", container.name),
                false => container.name.clone(),
            };
            Row {
                open: Some(pod.object.clone()),
                logs: Some(LogRun {
                    container: container.name.clone(),
                    previous: container.previous,
                }),
                ..row(label, container_text(container, time))
            }
        });
        let rows = reason.chain(containers).chain([opens("Pod", &pod.object)]);
        blocks.push(block(
            format!("Failed Pod {}", pod.object.name),
            "From the container states in the Pod status.",
            rows.collect(),
        ));
    }
}

fn container_text(container: &FailedContainer, time: Time) -> String {
    let code = format!("Exit code {}", container.exit_code);
    let signal = container.signal.map(|signal| format!("signal {signal}"));
    let finished = container.finished_at.as_deref().map(time);
    joined(&[
        Some(&code),
        signal.as_deref(),
        container.reason.as_deref(),
        finished.as_deref(),
        container.previous.then_some("previous run"),
    ])
}

fn cron_block(cron: &CronJobRuns, time: Time) -> Block {
    let at = |timestamp: &Option<String>| or_missing(timestamp.as_deref().map(time).as_ref());
    let schedule = joined(&[
        Some(&cron.schedule),
        cron.time_zone.as_deref(),
        cron.suspended.then_some("suspended"),
    ]);
    let mut rows = vec![
        row("Schedule", schedule),
        row("Last scheduled", at(&cron.last_schedule_at)),
        row("Last success", at(&cron.last_success_at)),
    ];
    rows.extend(cron.runs.iter().map(|run| {
        let failed = (run.failed > 0).then(|| format!("{} failed", run.failed));
        let started = run.started_at.as_deref();
        let started = started.map(|at| format!("started {}", time(at)));
        Row {
            value: joined(&[
                Some(&run.object.name),
                run.reason.as_deref(),
                failed.as_deref(),
                started.as_deref(),
            ]),
            ..opens(job_state(run.state), &run.object)
        }
    }));
    if cron.older_runs > 0 {
        rows.push(row("Older Jobs", format!("{} not shown", cron.older_runs)));
    }
    block(
        "Last runs",
        "Jobs matched by owner UID. The history limits delete older ones.",
        rows,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The cases of `workload-diagnosis.test.ts`.
    #[test]
    fn only_a_state_the_diagnosis_explains_starts_a_read() {
        let applies = |kind: &str, ready: &str, metadata: Value, status: Value| {
            let summary = json!({
                "kind": kind, "cluster": "c", "name": "n", "namespace": "ns", "age": "1m", "ready": ready,
                "health": "unknown",
                "healthAssessment": {"state": "notEvaluated", "completeness": "complete", "winningSources": [], "reasons": [], "evidence": []}
            });
            let details =
                json!({"summary": summary, "yaml": "", "metadata": metadata, "status": status});
            super::applies(&serde_json::from_value(details).unwrap())
        };
        let is = |kind: &str, status: &str| json!([{"type": kind, "status": status}]);
        let pending =
            |status: &str| json!({"phase": "Pending", "conditions": is("PodScheduled", status)});
        assert!(applies("Pod", "0/1", json!({}), pending("False")));
        assert!(!applies("Pod", "0/1", json!({}), pending("True")));
        assert!(!applies(
            "Pod",
            "0/1",
            json!({"deletionTimestamp": "2026-12-01T10:00:00Z"}),
            pending("False")
        ));
        assert!(!applies(
            "Pod",
            "1/1",
            json!({}),
            json!({"phase": "Running"})
        ));
        // Pods that exist but are not ready belong to the rollout, not to refused creation.
        assert!(!applies(
            "Deployment",
            "0/2",
            json!({}),
            json!({"replicas": 2})
        ));
        assert!(applies("Deployment", "0/2", json!({}), json!({})));
        assert!(applies(
            "Deployment",
            "2/3",
            json!({}),
            json!({"replicas": 3, "conditions": is("ReplicaFailure", "True")})
        ));
        assert!(!applies("Deployment", "0/0", json!({}), json!({})));
        assert!(applies(
            "Job",
            "0/1",
            json!({}),
            json!({"failed": 1, "active": 1})
        ));
        assert!(!applies("Job", "0/1", json!({}), json!({"active": 1})));
        assert!(!applies(
            "Job",
            "1/1",
            json!({}),
            json!({"conditions": is("Complete", "True")})
        ));
        assert!(!applies("Service", "", json!({}), json!({})));
    }
}
