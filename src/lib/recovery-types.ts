/** Mirrors `rust/crates/models/src/recovery.rs`: what happened after one reviewed operation. */

import type { DeliveryEvidence, DeliveryGap, DeliveryObjectRef, DeliveryProvider, DeliveryRollout, DeliveryWorkload } from "./delivery-types";

/** The exact controller object an operation is submitted to. Another UID is never followed. */
export interface RecoveryTarget {
	apiVersion: string;
	/** An Application, Kustomization, HelmRelease or Flux source. */
	kind: string;
	namespace: string;
	name: string;
	uid: string;
}

export interface RecoveryOperationMark {
	/** Argo CD `status.operationState.startedAt`, or the Flux request token last handled. */
	id?: string;
	phase?: string;
}

export interface RecoveryWorkloadMark {
	object: DeliveryObjectRef;
	generation?: number;
	templateImages: string[];
	podUids: string[];
	/** How far its rollout was before the write. */
	rollout?: DeliveryRollout;
}

/** The controller and its workloads right before the operation was submitted. */
export interface RecoverySnapshot {
	readAt: string;
	provider: DeliveryProvider;
	controller: DeliveryObjectRef;
	resourceVersion: string;
	generation?: number;
	observedGeneration?: number;
	operation: RecoveryOperationMark;
	/** Argo CD `status.reconciledAt`, which a refresh moves. */
	reconciledAt?: string;
	/** Revisions the controller reports it applied, in source order. Blank for a source without one. */
	appliedRevisions: string[];
	workloads: RecoveryWorkloadMark[];
	gaps: DeliveryGap[];
}

export type RecoveryAction =
	| "argoSync"
	| "argoRetry"
	| "argoRollback"
	| "argoTerminate"
	| "argoResourceAction"
	| "fluxReconcile"
	| "fluxSuspend"
	| "fluxResume";

/** What to observe after a submission. It names no credential and starts nothing. */
export interface RecoveryRequest {
	target: RecoveryTarget;
	action: RecoveryAction;
	snapshot: RecoverySnapshot;
	submittedAt: string;
	/** The token a Flux request wrote, or an Argo CD operation's `startedAt` from an earlier report. */
	requestToken?: string;
	/** The answer to the submission was lost, so nothing shows that it was stored. */
	submissionUnconfirmed?: boolean;
	/** The `syncPayload` of the reviewed Argo CD operation, verbatim. */
	reviewedSync?: unknown;
	/** Empty when the review could not name a revision. */
	intendedRevisions: string[];
	/** The workload to recover. Without one, every managed workload counts. */
	workload?: DeliveryObjectRef;
}

export type RecoveryStageKind = "accepted" | "acknowledged" | "finished" | "revision" | "workload";

export type RecoveryStageState =
	| "confirmed"
	| "waiting"
	| "failed"
	/** A later request replaced this one, so its result can no longer be observed. */
	| "superseded"
	/** The evidence could not be read or does not settle it. */
	| "unknown"
	/** The operation does not have this stage. A suspend delivers no revision. */
	| "notApplicable";

export interface RecoveryStage {
	kind: RecoveryStageKind;
	state: RecoveryStageState;
	message: string;
	evidence: DeliveryEvidence[];
}

export type RecoveryVerdict =
	/** Every applicable stage is confirmed, including the workload. */
	| "recovered"
	/** The operation did what it says, and it does not aim to restore a workload. */
	| "completed"
	| "inProgress"
	| "notRecovered"
	| "superseded"
	| "unknown";

export interface RecoveryReport {
	readAt: string;
	controller: DeliveryObjectRef;
	verdict: RecoveryVerdict;
	summary: string;
	/** In `RecoveryStageKind` order. */
	stages: RecoveryStage[];
	workloads: DeliveryWorkload[];
	gaps: DeliveryGap[];
}
