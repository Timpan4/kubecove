//! Why a Pod is not scheduled, why its controller has no Pod, and why a Job failed.
//!
//! Requests, measured use and allocatable are different amounts, so each field names which one
//! it holds. Nothing here predicts placement. Evidence that could not be read is a
//! [`DeliveryGap`], never a zero or an empty list.

use crate::{DeliveryGap, DeliveryObjectRef};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkloadDiagnosis {
    pub cluster: String,
    pub read_at: String,
    /// The live object that was read, with its UID.
    pub object: DeliveryObjectRef,
    /// Controllers above the object by owner UID, nearest first.
    pub owners: Vec<DeliveryObjectRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduling: Option<PodScheduling>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creation: Option<CreationRefusal>,
    /// Autoscalers that target the workload. `None` when they were not read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autoscalers: Option<Vec<AutoscalerStatus>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<JobOutcome>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cron_job: Option<CronJobRuns>,
    pub gaps: Vec<DeliveryGap>,
}

/// A status condition as its controller reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportedCondition {
    pub condition_type: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_transition_at: Option<String>,
}

/// An Event about exactly the diagnosed object, matched by UID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportedEvent {
    /// Name of the Event object.
    pub name: String,
    pub reason: String,
    pub message: String,
    pub count: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_at: Option<String>,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PodScheduling {
    /// `spec.nodeName`. A Pod with a node is past scheduling, whatever its phase.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    /// The `PodScheduled` condition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<ReportedCondition>,
    /// `FailedScheduling` Events, newest first.
    pub events: Vec<ReportedEvent>,
    /// The scheduler's message split into reasons. `None` when its text is not in the known form.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasons: Option<SchedulerReasons>,
    /// What the scheduler counts for this Pod, from its spec. Not measured use.
    pub requests: Vec<EffectiveRequest>,
    pub constraints: Vec<DeclaredConstraint>,
    pub claims: Vec<PodClaim>,
    /// `None` for a Pod that has a node or is held by a gate, and when nodes were not readable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capacity: Option<NodeCapacity>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchedulerReasons {
    /// Where the parsed message was read from.
    pub source: String,
    /// Nodes the scheduler considered. One node can count toward several reasons.
    pub nodes: u32,
    pub reasons: Vec<SchedulerReason>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchedulerReason {
    pub nodes: u32,
    /// The scheduler's own words.
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectiveRequest {
    pub resource: String,
    pub amount: String,
    /// The spec parts that add up to the amount, such as `containers + sidecars + overhead`.
    pub basis: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeclaredConstraint {
    pub label: String,
    pub value: String,
    /// The Pod field the constraint was read from.
    pub field: String,
}

/// A `PersistentVolumeClaim` the Pod mounts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PodClaim {
    pub object: DeliveryObjectRef,
    /// `status.phase`. `None` when the claim could not be read; a gap says why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<String>,
}

/// Node allocatable against the requests of the Pods assigned to each node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeCapacity {
    pub nodes_read: usize,
    /// `None` when Pods in every namespace were not readable, or not all were read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pods_read: Option<usize>,
    /// Sentences about the present amounts. They never say where the Pod can go.
    pub findings: Vec<String>,
    /// The first nodes, those short of the fewest resources first.
    pub nodes: Vec<NodeRoom>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeRoom {
    pub name: String,
    /// `spec.unschedulable`: the node is cordoned.
    pub cordoned: bool,
    pub amounts: Vec<NodeAmount>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeAmount {
    pub resource: String,
    /// `status.allocatable` of the node.
    pub allocatable: String,
    /// Sum of the requests of the node's Pods.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested: Option<String>,
    /// Allocatable less requested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unrequested: Option<String>,
    /// The Pod requests more than is left, or more than the node has.
    pub short: bool,
}

/// A controller that has fewer Pods than it wants because the API server refused to create them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreationRefusal {
    pub controller: DeliveryObjectRef,
    pub desired: i32,
    pub observed: i32,
    /// The controller's `ReplicaFailure` condition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<ReportedCondition>,
    /// `FailedCreate` Events, newest first.
    pub events: Vec<ReportedEvent>,
    /// The quotas the refusal names, as they are now.
    pub quotas: Vec<NamedQuota>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NamedQuota {
    pub object: DeliveryObjectRef,
    pub limits: Vec<QuotaLimit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaLimit {
    pub resource: String,
    /// `status.used`. `None` when the quota does not report it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used: Option<String>,
    /// `status.hard`, the limit being enforced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hard: Option<String>,
    /// What the refused Pod asked for, from the refusal text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoscalerStatus {
    pub object: DeliveryObjectRef,
    pub min: i32,
    pub max: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desired: Option<i32>,
    pub conditions: Vec<ReportedCondition>,
    pub metrics: Vec<AutoscalerMetric>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoscalerMetric {
    pub name: String,
    /// Measured use from `status.currentMetrics`. `None` when the autoscaler reports none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measured: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum JobState {
    /// The `Failed` condition, or the `FailureTarget` condition that precedes it.
    Failed,
    Complete,
    Suspended,
    /// No final condition yet, even if attempts failed.
    Running,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobOutcome {
    pub state: JobState,
    /// The condition that establishes `state`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<ReportedCondition>,
    /// `status.failed`, Pods that failed.
    pub failed: i32,
    pub succeeded: i32,
    pub active: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completions: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backoff_limit: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_deadline_seconds: Option<i64>,
    /// Pods of the Job that still exist and show a failure, newest first.
    pub failed_pods: Vec<FailedPod>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FailedPod {
    pub object: DeliveryObjectRef,
    /// `status.reason`, such as `Evicted` or `DeadlineExceeded`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub containers: Vec<FailedContainer>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FailedContainer {
    pub name: String,
    pub init: bool,
    pub exit_code: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signal: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
    /// Read from `lastState`: the container restarted since.
    pub previous: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CronJobRuns {
    pub schedule: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_zone: Option<String>,
    pub suspended: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_schedule_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_success_at: Option<String>,
    /// Jobs the `CronJob` controls by owner UID, newest first.
    pub runs: Vec<CronRun>,
    /// Older Jobs that exist and are not in `runs`.
    pub older_runs: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CronRun {
    pub object: DeliveryObjectRef,
    pub state: JobState,
    /// Reason of the condition that establishes `state`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub failed: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
}
