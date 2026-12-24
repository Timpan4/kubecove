import type { QueryClient } from "@tanstack/svelte-query";
import { writable } from "svelte/store";
import type { RecoveryRequest } from "@/lib/recovery-types";
import { type getRecoveryTracker, readsPastSubmission } from "../recovery/recovery-tracker";
import type { FluxOperationScope, FluxSubmission } from "./flux-operation-session";

/** One object in one workspace. A replacement has another UID, so it never shows its predecessor's request. */
export function fluxSubmissionKey({ target, workspaceId, kubeconfigSourceKey }: FluxOperationScope): string {
	return JSON.stringify([kubeconfigSourceKey ?? "", workspaceId, target.clusterContext, target.uid]);
}

/** What to observe after a submission, or null when its baseline could not be read. */
export function recoveryRequest({ result, snapshot }: FluxSubmission): RecoveryRequest | null {
	return snapshot ? { ...result.observation, submittedAt: result.submittedAt, snapshot } : null;
}

/**
 * Whether a lost request can still arrive while no report can tell, because its baseline is missing.
 * A read of the object that started late enough ends the wait.
 */
export function canStillArrive({ result, snapshot, answeredAt }: FluxSubmission, readStartedAt: number | undefined): boolean {
	return result.submission === "unconfirmed" && !snapshot && !(readStartedAt !== undefined && readsPastSubmission(answeredAt, readStartedAt));
}

/** Follows an accepted or unconfirmed request. It only reads. */
export function followSubmission(tracker: Pick<ReturnType<typeof getRecoveryTracker>, "follow">, submission: FluxSubmission): void {
	const request = recoveryRequest(submission);
	if (!request) return;
	const { target, kubeconfigSourceKey } = submission.scope;
	const { submission: outcome, message } = submission.result;
	tracker.follow(
		fluxSubmissionKey(submission.scope),
		{ clusterContext: target.clusterContext, kubeconfigEnvVar: kubeconfigSourceKey, request },
		outcome === "unconfirmed" ? { unconfirmed: message } : undefined,
	);
}

function createFluxSubmissions() {
	const { subscribe, update } = writable<ReadonlyMap<string, FluxSubmission>>(new Map());
	return {
		subscribe,
		record: (submission: FluxSubmission) => update((all) => new Map(all).set(fluxSubmissionKey(submission.scope), submission)),
	};
}

const stores = new WeakMap<QueryClient, ReturnType<typeof createFluxSubmissions>>();

/** The last request per object, kept while its detail is closed. */
export function getFluxSubmissions(queryClient: QueryClient) {
	let store = stores.get(queryClient);
	if (!store) {
		store = createFluxSubmissions();
		stores.set(queryClient, store);
	}
	return store;
}
