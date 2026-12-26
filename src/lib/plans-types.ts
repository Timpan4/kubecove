import type { ResourceActionEdits, ResourceActionKind } from "./operations-types";
import type { YamlEncoding } from "./yaml-types";

/** Multi-object reviewed Plans (ADR 0045). A Plan is never atomic: every item has its own review and outcome. */

/** `path` is relative, uses `/` and never contains `..`. */
export interface PlanInputFile {
	path: string;
	content: string;
}

export interface PlanObjectRef {
	apiVersion: string;
	kind: string;
	namespace?: string;
	name: string;
}

export interface PlanSelectedObject extends PlanObjectRef {
	uid: string;
}

export interface NodeDrainOptions {
	ignoreDaemonSets?: boolean;
	deleteEmptyDirData?: boolean;
	evictUnmanaged?: boolean;
	gracePeriodSeconds?: number;
	podTimeoutSeconds?: number;
}

export type PlanIntent =
	| { source: "manifests"; files: PlanInputFile[]; kustomizeEntry?: string; defaultNamespace?: string }
	| { source: "bulkAction"; action: ResourceActionKind; targets: PlanSelectedObject[]; edits?: ResourceActionEdits }
	| { source: "nodeDrain"; node: string; uid: string; options?: NodeDrainOptions };

export type PlanFailurePolicy = "stop" | "continue";

export interface PlanRequest {
	clusterContext: string;
	intent: PlanIntent;
	onFailure?: PlanFailurePolicy;
	yamlEncoding?: YamlEncoding;
	kubeconfigEnvVar?: string;
}

export type PlanKind = "manifests" | "bulkAction" | "nodeDrain" | "gitOpsDefinition" | "gitOpsAdministration";

export type PlanOperation =
	| "create"
	| "apply"
	| "edit"
	| "restart"
	| "pause"
	| "resume"
	| "rollback"
	| "delete"
	| "cordon"
	| "evict";

/** `unavailable` means it could not be checked. Never show it as unchanged. */
export type PlanItemReviewState = "ready" | "unchanged" | "excluded" | "denied" | "blocked" | "unavailable";

export interface PlanItemOrigin {
	path: string;
	/** Starts at 1. */
	line?: number;
}

export interface PlanItem {
	id: string;
	operation: PlanOperation;
	target: PlanObjectRef;
	review: PlanItemReviewState;
	reason?: string;
	effect: string;
	uid?: string;
	resourceVersion?: string;
	beforeYaml?: string;
	afterYaml?: string;
	/** The preview does not show the whole effect, and why. */
	partialReason?: string;
	managedBy?: PlanObjectRef;
	origin?: PlanItemOrigin;
	notices: string[];
}

export interface PlanPreview {
	/** Absent when nothing can be confirmed. */
	reviewId?: string;
	blockedReason?: string;
	kind: PlanKind;
	clusterContext: string;
	inputDigest: string;
	onFailure: PlanFailurePolicy;
	/** In execution order. */
	items: PlanItem[];
	notices: string[];
}

export interface PlanConfirmation {
	reviewId: string;
}

export interface PlanRunRequest {
	runId: string;
}

/** `applied` means the API server accepted the write, not that a workload is healthy. */
export type PlanItemOutcomeState =
	| "pending"
	| "running"
	| "applied"
	| "unchanged"
	| "excluded"
	| "failed"
	| "unconfirmed"
	| "notStarted";

export interface PlanItemOutcome {
	id: string;
	operation: PlanOperation;
	target: PlanObjectRef;
	state: PlanItemOutcomeState;
	message?: string;
	uid?: string;
	changedAt?: string;
}

export type PlanRunState = "running" | "stopping" | "completed" | "partial" | "stopped";

/** The backend session owns the run. After a reconnect, read it again and never start it again. */
export interface PlanRun {
	runId: string;
	kind: PlanKind;
	clusterContext: string;
	inputDigest: string;
	state: PlanRunState;
	items: PlanItemOutcome[];
	startedAt: string;
	finishedAt?: string;
}
