import type { HealthAssessment } from "./health-types";

export interface RolloutObjectRef {
	cluster: string;
	apiVersion: string;
	kind: string;
	namespace: string;
	name: string;
	uid: string;
}

export interface RolloutEvidence {
	source: "annotation" | "condition" | "containerStatus" | "event" | "ownerReference" | "status";
	object: RolloutObjectRef;
	path: string;
}

export type RolloutState =
	| "healthy"
	| "progressing"
	| "stuck"
	| "unavailable"
	| "paused"
	| "unknown"
	| "notApplicable";

export interface RolloutReplicas {
	desired: number;
	total: number;
	updated: number;
	ready: number;
	available: number;
	affected: number;
	evidence: RolloutEvidence;
}

export interface RolloutRevision {
	object: RolloutObjectRef;
	revision: number | null;
	createdAt: string | null;
	desired: number;
	ready: number;
	available: number;
	images: { container: string; image: string; init: boolean }[];
	evidence: RolloutEvidence[];
}

export interface RolloutCondition {
	conditionType: string;
	status: string;
	reason: string | null;
	message: string | null;
	evidence: RolloutEvidence;
}

export interface RolloutFailure {
	kind: "imagePull" | "crashLoop" | "containerConfig" | "containerExit" | "unschedulable" | "notReady";
	reason: string;
	message: string | null;
	container: string | null;
	initContainer: boolean;
	image: string | null;
	lastExit: string | null;
	registryReason: { message: string; evidence: RolloutEvidence } | null;
	evidence: RolloutEvidence;
	affected: number;
	pods: RolloutObjectRef[];
}

export interface RolloutEvent {
	eventType: string;
	reason: string;
	message: string;
	count: number;
	lastSeenAt: string | null;
	evidence: RolloutEvidence;
}

export interface RolloutGap {
	kind: string;
	status: "denied" | "failed" | "missing" | "truncated";
	message: string;
}

export interface RolloutNextStep {
	object: RolloutObjectRef;
	tab: "details" | "events" | "logs" | "revisions";
	label: string;
}

export interface RolloutFact {
	field: "readiness" | "restarts" | "revision" | "images" | "owner";
	value: string;
	/** When Kubernetes says this value came about. */
	recordedAt?: string;
}

/** One object in this read. An object that is not listed was not read; it is not gone. */
export interface RolloutObserved {
	object: RolloutObjectRef;
	createdAt?: string;
	facts: RolloutFact[];
}

/** Why a Deployment rollout is stuck. Mirrors `rust/crates/models/src/rollout_diagnosis.rs`. */
export interface RolloutDiagnosis {
	cluster: string;
	namespace: string;
	state: RolloutState;
	summary: string;
	health: HealthAssessment;
	deployment: RolloutObjectRef | null;
	replicas: RolloutReplicas | null;
	conditions: RolloutCondition[];
	newRevision: RolloutRevision | null;
	lastAvailable: RolloutRevision | null;
	failures: RolloutFailure[];
	events: RolloutEvent[];
	gaps: RolloutGap[];
	next: RolloutNextStep[];
	observed: RolloutObserved[];
	/** Active Pods of the new revision left out of `observed`. */
	unobservedPods: number;
}
