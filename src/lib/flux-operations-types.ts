/** Mirrors `rust/crates/models/src/flux_operations.rs`: reviewed Flux operations (ADR 0039). */

import type { DeliveryBlocker, DeliveryClaim, DeliveryGap, DeliveryObjectRef, DeliveryRevision, DeliverySource } from "./delivery-types";
import type { RecoveryAction, RecoveryTarget } from "./recovery-types";

export type FluxOperationKind =
	| "reconcile"
	| "suspend"
	| "resume";

/** The exact object the user is looking at. Another object with the same name is refused. */
export interface FluxOperationTarget {
	clusterContext: string;
	apiVersion: string;
	kind: string;
	namespace: string;
	name: string;
	uid: string;
}

export interface FluxOperationStateRequest {
	target: FluxOperationTarget;
	kubeconfigEnvVar?: string;
}

export interface FluxOperationRequest {
	target: FluxOperationTarget;
	operation: FluxOperationKind;
	kubeconfigEnvVar?: string;
}

export interface FluxOperationConfirmation {
	reviewId: string;
}

export interface FluxOperationState {
	target: FluxOperationTarget;
	/** Absent when the kind or version has no operations, because the object was not read. */
	resourceVersion?: string;
	suspended: boolean;
	/** Why this kind or version has no operations. `operations` is empty then. */
	unsupportedReason?: string;
	/** The operations this kind has, in display order. */
	operations: FluxOperationAvailability[];
}

export interface FluxOperationAvailability {
	operation: FluxOperationKind;
	/** True when the object allows it and Kubernetes permits it. */
	available: boolean;
	/** Why the object's own state rules it out, such as a reconcile of a suspended object. */
	blockedReason?: string;
	permission: FluxOperationPermission;
}

export interface FluxOperationPermission {
	allowed: boolean;
	reason: string;
	/** Such as `patch kustomizations.kustomize.toolkit.fluxcd.io`. */
	requiredPermission: string;
}

/** One written field, from the live object and the server dry run. Absent means not set. */
export interface FluxFieldChange {
	field: string;
	before?: string;
	after?: string;
}

/** What waits behind the suspension of the target. */
export interface FluxQueuedChange {
	/** `none` means the source offers the applied revision. Spec edits can still wait. */
	state: "waiting" | "none" | "unknown";
	message: string;
	available?: DeliveryRevision;
	applied?: DeliveryRevision;
}

/** How Flux handles a failed Helm install or upgrade. */
export interface FluxRemediation {
	/** `RemediateOnFailure` or `RetryOnFailure`. Absent when the controller's default applies. */
	strategy?: string;
	/** Retries after a failure. A negative number has no limit. */
	retries: number;
	/** `rollback` or `uninstall`, used with `RemediateOnFailure`. */
	remediation: string;
	remediateLastFailure: boolean;
}

export interface FluxReleaseSettings {
	install: FluxRemediation;
	upgrade: FluxRemediation;
	/** `disabled`, `warn` or `enabled`. Only `enabled` corrects drift. */
	driftDetection: string;
	installFailures: number;
	upgradeFailures: number;
}

/** Flux objects that take content from a source, directly or through another one. */
export interface FluxOperationConsumers {
	/** The first objects found, nearest first. */
	objects: DeliveryObjectRef[];
	total: number;
	/** False when objects may be missing. The preview's gaps say why. */
	complete: boolean;
}

/** With a snapshot and `submittedAt`, this makes a `RecoveryRequest`. */
export interface FluxOperationObservation {
	target: RecoveryTarget;
	action: RecoveryAction;
	/** Absent for a suspend, which asks the controller for nothing. */
	requestToken?: string;
	intendedRevisions: string[];
}

export interface FluxOperationPreview {
	reviewId: string;
	target: FluxOperationTarget;
	operation: FluxOperationKind;
	resourceVersion: string;
	/** What the controller is asked to do, in one or two sentences. */
	effect: string;
	changes: FluxFieldChange[];
	/** Facts to read before confirming, most important first. */
	warnings: string[];
	/** Controllers that claim the Flux object itself. They can write `spec.suspend` back. */
	owners: DeliveryClaim[];
	/** The declared `spec.dependsOn`. */
	dependencies: DeliveryObjectRef[];
	sources: DeliverySource[];
	/** Configured, available, attempted and applied revisions. */
	revisions: DeliveryRevision[];
	/** What stops the controller now, apart from the target's own suspension. */
	blockers: DeliveryBlocker[];
	/** Set while the target is suspended. */
	queuedChange?: FluxQueuedChange;
	/** Set for a HelmRelease. */
	release?: FluxReleaseSettings;
	/** Set for a source whose consumers could be read. */
	consumers?: FluxOperationConsumers;
	gaps: DeliveryGap[];
	/** Known before the write, so a client that loses its connection can still observe. */
	observation: FluxOperationObservation;
}

export interface FluxOperationResult {
	target: FluxOperationTarget;
	operation: FluxOperationKind;
	/** `accepted`: the API server stored the request. `unconfirmed`: the answer was lost. */
	submission: "accepted" | "unconfirmed";
	message: string;
	/** When the write was sent. */
	submittedAt: string;
	observation: FluxOperationObservation;
}
