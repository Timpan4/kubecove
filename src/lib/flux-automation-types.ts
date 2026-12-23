/** Mirrors `rust/crates/models/src/flux_automation.rs`. */
import type { DeliveryEvidence, DeliveryGap, DeliveryIdentity, DeliveryObjectRef, DeliveryPod, DeliveryStatusFact } from "./delivery-types";

/** The Flux object the user opened. `uid` is the identity they are looking at. */
export interface FluxAutomationTarget {
	apiVersion: string;
	kind: string;
	namespace: string;
	name: string;
	uid?: string;
}

export type FluxAutomationSupport =
	| "supported"
	/** The cluster does not serve the kind. */
	| "notInstalled"
	/** The cluster serves the kind at a version KubeCove does not interpret. */
	| "unknownVersion"
	/** API discovery failed, so neither of the others is known. */
	| "unavailable";

export interface FluxAutomationTrace {
	cluster: string;
	readAt: string;
	object: DeliveryObjectRef;
	identity: DeliveryIdentity;
	support: FluxAutomationSupport;
	/** One per pair of ImagePolicy and ImageUpdateAutomation. */
	imagePaths: FluxImagePath[];
	/** The opened Receiver, Alert or Provider first, then the objects it names. */
	notification: FluxTraceObject[];
	/** What the APIs do not report. */
	notes: string[];
	gaps: DeliveryGap[];
}

export type FluxTraceRole =
	| "repository"
	| "policy"
	| "automation"
	| "source"
	| "receiver"
	| "requested"
	| "alert"
	| "eventSource"
	| "provider";

export interface FluxTraceObject {
	role: FluxTraceRole;
	object: DeliveryObjectRef;
	facts: DeliveryStatusFact[];
}

export type FluxImageStepKind = "selection" | "commit" | "fetch" | "deployment";

export type FluxImageStepState =
	| "done"
	/** The evidence shows that it has not happened. */
	| "notDone"
	| "unknown";

export interface FluxImageStep {
	kind: FluxImageStepKind;
	state: FluxImageStepState;
	message: string;
	evidence: DeliveryEvidence[];
}

export interface FluxImagePath {
	summary: string;
	/** Always selection, commit, fetch and deployment, in that order. */
	steps: FluxImageStep[];
	/** The first step known not to have happened. */
	firstMissing?: FluxImageStepKind;
	objects: FluxTraceObject[];
	/** Running Pods with a container of this image. Not a claim that the automation updates them. */
	pods: DeliveryPod[];
	/** Matching Pods that were read but are not in `pods`. */
	podsOmitted: number;
}
