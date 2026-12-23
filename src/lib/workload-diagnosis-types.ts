import type { DeliveryGap, DeliveryObjectRef } from "./delivery-types";

/** Mirrors `rust/crates/models/src/workload_diagnosis.rs`, which documents where each field is read from. */
export interface WorkloadDiagnosis {
	cluster: string;
	readAt: string;
	object: DeliveryObjectRef;
	/** Controllers above the object by owner UID, nearest first. */
	owners: DeliveryObjectRef[];
	scheduling?: PodScheduling;
	creation?: CreationRefusal;
	/** Autoscalers that target the workload. Absent when they were not read. */
	autoscalers?: AutoscalerStatus[];
	job?: JobOutcome;
	cronJob?: CronJobRuns;
	gaps: DeliveryGap[];
}

export interface ReportedCondition {
	conditionType: string;
	status: string;
	reason?: string;
	message?: string;
	lastTransitionAt?: string;
}

export interface ReportedEvent {
	name: string;
	reason: string;
	message: string;
	count: number;
	lastSeenAt?: string;
	source: string;
}

export interface PodScheduling {
	node?: string;
	condition?: ReportedCondition;
	events: ReportedEvent[];
	reasons?: { source: string; nodes: number; reasons: { nodes: number; text: string }[] };
	/** What the scheduler counts for this Pod. Not measured use. */
	requests: { resource: string; amount: string; basis: string }[];
	constraints: { label: string; value: string; field: string }[];
	claims: { object: DeliveryObjectRef; phase?: string }[];
	capacity?: NodeCapacity;
}

export interface NodeCapacity {
	nodesRead: number;
	/** Absent when the Pods of every namespace were not readable. */
	podsRead?: number;
	findings: string[];
	nodes: { name: string; cordoned: boolean; amounts: NodeAmount[] }[];
}

export interface NodeAmount {
	resource: string;
	allocatable: string;
	requested?: string;
	unrequested?: string;
	short: boolean;
}

export interface CreationRefusal {
	controller: DeliveryObjectRef;
	desired: number;
	observed: number;
	condition?: ReportedCondition;
	events: ReportedEvent[];
	quotas: { object: DeliveryObjectRef; limits: QuotaLimit[] }[];
}

export interface QuotaLimit {
	resource: string;
	used?: string;
	hard?: string;
	refused?: string;
}

export interface AutoscalerStatus {
	object: DeliveryObjectRef;
	min: number;
	max: number;
	current?: number;
	desired?: number;
	conditions: ReportedCondition[];
	metrics: { name: string; measured?: string; target?: string }[];
}

export type JobState = "failed" | "complete" | "suspended" | "running";

export interface JobOutcome {
	state: JobState;
	condition?: ReportedCondition;
	failed: number;
	succeeded: number;
	active: number;
	completions?: number;
	backoffLimit?: number;
	activeDeadlineSeconds?: number;
	failedPods: { object: DeliveryObjectRef; reason?: string; containers: FailedContainer[] }[];
}

export interface FailedContainer {
	name: string;
	init: boolean;
	exitCode: number;
	signal?: number;
	reason?: string;
	finishedAt?: string;
	/** The container restarted since, so this is its previous run. */
	previous: boolean;
}

export interface CronJobRuns {
	schedule: string;
	timeZone?: string;
	suspended: boolean;
	lastScheduleAt?: string;
	lastSuccessAt?: string;
	runs: { object: DeliveryObjectRef; state: JobState; reason?: string; failed: number; startedAt?: string; finishedAt?: string }[];
	olderRuns: number;
}
