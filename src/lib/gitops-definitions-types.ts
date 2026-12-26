/** Mirrors `rust/crates/models/src/gitops_definitions.rs`: drafts and reviewed changes of Argo CD and Flux definitions (ADR 0051). */

import type { DeliveryProvider } from "./delivery-types";
import type { PlanInputFile, PlanObjectRef, PlanPreview, PlanSelectedObject } from "./plans-types";

export interface DefinitionStateRequest {
	clusterContext: string;
	target: PlanSelectedObject;
	kubeconfigEnvVar?: string;
}

/** Its placeholders are in angle brackets, and the preview reports each one that is left. */
export interface DefinitionTemplate {
	id: string;
	label: string;
	provider: DeliveryProvider;
	files: PlanInputFile[];
}

/** `direct` is the only kind that can be changed here. `unknown` means the owner could not be established. */
export type DefinitionRouteKind = "direct" | "generated" | "sourceManaged" | "unknown";

export interface DefinitionRoute {
	kind: DefinitionRouteKind;
	message: string;
	/** The object to open instead. */
	parent?: PlanObjectRef;
	/** Repository and path of the durable source, without credentials. */
	source?: string;
}

export interface DefinitionState {
	provider: DeliveryProvider;
	target: PlanSelectedObject;
	resourceVersion: string;
	route: DefinitionRoute;
	/** The start of a draft. Empty when `unsupportedReason` is set. */
	files: PlanInputFile[];
	unsupportedReason?: string;
}

export type DefinitionRetirementMode = "cascade" | "orphan";

export type DefinitionIntent =
	| { action: "change"; files: PlanInputFile[] }
	| { action: "retire"; target: PlanSelectedObject; mode: DefinitionRetirementMode };

export interface DefinitionRequest {
	clusterContext: string;
	intent: DefinitionIntent;
	/** A connected Argo CD server that may run the generators. Send it only when the user chose it. */
	argoConnectionId?: string;
	/** Required with `argoConnectionId`. */
	workspaceId?: string;
	kubeconfigEnvVar?: string;
}

export interface DefinitionReviewRequest {
	definition: DefinitionRequest;
	/** `targetDigest` of the preview the user read. Another target set is refused. */
	targetDigest: string;
}

export interface DefinitionIssue {
	/** An error rules out a direct change. */
	severity: "error" | "warning";
	message: string;
	object?: PlanObjectRef;
	field?: string;
}

/** `preserved` lost its definition but a policy keeps it. Never show `unknown` as unchanged. */
export type DefinitionEffect = "added" | "changed" | "removed" | "preserved" | "unchanged" | "unknown";

export type DefinitionRelation = "definition" | "child" | "consumer" | "delivered";

export interface DefinitionTarget {
	effect: DefinitionEffect;
	relation: DefinitionRelation;
	object: PlanObjectRef;
	uid?: string;
	destination?: string;
	/** Set only when the change moves it. */
	newDestination?: string;
	rolloutGroup?: string;
	reason?: string;
}

export interface DefinitionGeneration {
	evaluator: "local" | "argoServer" | "needsServer";
	message: string;
}

export type DefinitionBasis = "controllerReported" | "localRender" | "serverDryRun" | "observedLive";

export interface DefinitionDifference {
	basis: DefinitionBasis;
	object: PlanObjectRef;
	/** Redacted. Both are absent when `withheldReason` is set. */
	beforeYaml?: string;
	afterYaml?: string;
	withheldReason?: string;
}

export type DefinitionPartialKind =
	| "missingDecryption"
	| "inaccessibleValues"
	| "missingSubstitution"
	| "undeclaredChartInput"
	| "unsupportedPlugin"
	| "needsServer"
	| "unreadable"
	| "truncated";

export interface DefinitionPartial {
	kind: DefinitionPartialKind;
	message: string;
	object?: PlanObjectRef;
}

export interface DefinitionFact {
	label: string;
	value: string;
}

export interface DefinitionRetirementOutcome {
	mode: DefinitionRetirementMode;
	effect: string;
	blockedReason?: string;
	removed: PlanObjectRef[];
	retained: PlanObjectRef[];
	/** False when objects may be missing from both lists. */
	complete: boolean;
}

export interface DefinitionRetirement {
	mode: DefinitionRetirementMode;
	/** Cascade first. */
	outcomes: DefinitionRetirementOutcome[];
	finalizers: string[];
	regeneration?: string;
	facts: DefinitionFact[];
}

export interface DefinitionPreview {
	provider: DeliveryProvider;
	clusterContext: string;
	inputDigest: string;
	/** Covers the live versions, every target and the pinned inputs. */
	targetDigest: string;
	issues: DefinitionIssue[];
	/** Definitions first, then children or consumers. */
	targets: DefinitionTarget[];
	targetsComplete: boolean;
	/** Set for an ApplicationSet. */
	generation?: DefinitionGeneration;
	differences: DefinitionDifference[];
	inputs: DefinitionFact[];
	/** Anything here means the preview is partial. */
	partial: DefinitionPartial[];
	retirement?: DefinitionRetirement;
	steps: string[];
	/** The normalized draft to export. Empty for a retirement. */
	files: PlanInputFile[];
	/** Why no direct change is offered. The draft can still be exported. */
	directBlockedReason?: string;
	route?: DefinitionRoute;
}

/** A fresh preview with the Plan that `startPlan` runs. */
export interface DefinitionReview {
	definition: DefinitionPreview;
	plan: PlanPreview;
}
