import { FLUX_OPERATION_STATES } from "../../src/lib/tauri-dev-mock-flux-operations";
import { boolean, count, noPayload, oneOf, string, strings, type StepParsers, withOptional } from "./contract-values";

/** Steps on the Flux operations of an open Flux object's Actions tab. The recovery panel's steps are in `contract-argo-recovery.ts`. */
export const fluxOperationsSteps = {
	/** Scripts the object, the permission and the controller, before or after a review. */
	configureFluxOperations: (item) => ({ state: oneOf(FLUX_OPERATION_STATES, item.state, "a Flux operation state") }),
	/** How many requests reached Kubernetes since the last setup. */
	expectFluxSubmissions: (item) => ({ count: count(item.count) }),
	/** `status` is Active or Suspended. `labels` are all operations in order. */
	expectFluxOperations: (item) => ({ status: string(item.status), labels: strings(item.labels, false) }),
	/** `reason` is the line below a blocked operation. */
	expectFluxOperation: (item) => withOptional(
		{ label: string(item.label), enabled: boolean(item.enabled) },
		{ reason: item.reason === undefined ? undefined : string(item.reason) },
	),
	/** A kind that KubeCove has no operations for says why and offers none. */
	expectFluxUnsupported: (item) => ({ text: string(item.text) }),
	reviewFluxOperation: (item) => ({ label: string(item.label) }),
	expectFluxReview: (item) => ({ title: string(item.title), context: string(item.context), effect: string(item.effect) }),
	/** Every line under one heading of the review, in order. A labelled value reads `Label: value`. */
	expectFluxReviewSection: (item) => ({ section: string(item.section), lines: strings(item.lines, false) }),
	expectFluxReviewError: (item) => ({ text: string(item.text) }),
	/** The review came back from a submit, because the result could not be followed. */
	expectFluxReviewUnobserved: (item) => ({ text: string(item.text) }),
	submitFluxReview: (item) => ({ label: string(item.label) }),
	cancelFluxReview: noPayload,
	reviewFluxAgain: noPayload,
	/** Leaves the review for the source object it names. */
	openFluxReviewSource: (item) => ({ object: string(item.object) }),
	/**
	 * What Kubernetes answered. It never says that Flux did anything. `waiting` is whether a lost
	 * request can still arrive, and `unobserved` why its result cannot be followed.
	 */
	expectFluxSubmission: (item) => withOptional(
		{ title: string(item.title), message: string(item.message) },
		{
			waiting: item.waiting === undefined ? undefined : boolean(item.waiting),
			unobserved: item.unobserved === undefined ? undefined : string(item.unobserved),
		},
	),
} satisfies StepParsers;
