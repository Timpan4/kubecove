import type { QueryClient } from "@tanstack/svelte-query";
import { writable } from "svelte/store";
import { messageFromError } from "@/lib/error-redaction";
import { createFiniteReadRequest } from "@/lib/finite-read-lifecycle";
import type { RecoveryReport, RecoveryRequest } from "@/lib/recovery-types";
import { RESOURCE_RECOVERY_INTERVAL } from "@/lib/resource-watch";
import { cancelBackendRequests, createTauriClient, getRecoveryReport, type TauriClient } from "@/lib/tauri";
import { recoverySettled } from "./recovery-presentation";

/** A write can still arrive this long after its answer was lost, so an earlier read does not show it is missing. */
const UNCONFIRMED_WAIT = 15_000;

/** Whether a read that started now can show that a submission whose answer was lost at `lostAt` was not stored. */
export const readsPastSubmission = (lostAt: number, readStartedAt = Date.now()) => readStartedAt - lostAt >= UNCONFIRMED_WAIT;

/** How long a report is read on its own. "Check again" still works after it. */
export const RECOVERY_DEADLINE = 30 * 60_000;

export interface FollowedOperation {
	clusterContext: string;
	kubeconfigEnvVar?: string;
	/** What ran, when the action alone does not say it. */
	label?: string;
	/** Only `requestToken` and `submissionUnconfirmed` are ever added to it. The snapshot stays the one read before the write. */
	request: RecoveryRequest;
}

export type RecoveryTracker = ReturnType<typeof createRecoveryTracker>;

export interface TrackedRecovery {
	operation: FollowedOperation;
	/** The last report read. A failed read keeps it. */
	report: RecoveryReport | null;
	reading: boolean;
	/** Whether reports are still read without the user asking. */
	following: boolean;
	error: string | null;
	/**
	 * Why nobody knows whether the operation was stored. Null once a report shows that it was, or
	 * when the submission was accepted.
	 */
	unconfirmed: string | null;
	/** A new review has to wait: the unconfirmed submission can still arrive. */
	blocking: boolean;
}

/** What was followed for the live object. Another UID under the same name has no result yet. */
export function recoveryFor(tracked: TrackedRecovery | undefined, uid: string | null | undefined): TrackedRecovery | undefined {
	return tracked && tracked.operation.request.target.uid === uid ? tracked : undefined;
}

interface FollowOptions {
	/** The error of a submission that got no answer. It is read like any other and never sent again. */
	unconfirmed?: string;
	/** Called when a report shows that an unconfirmed operation was stored. */
	onStored?: () => void;
}

interface Job {
	state: TrackedRecovery;
	deadline: number;
	cancelScope: string;
	/** When following began, which for an unconfirmed submission is when its answer was lost. */
	followedAt: number;
	/** The read in flight. */
	pending?: Promise<void>;
	onStored?: () => void;
}

/**
 * Follows submitted operations of any GitOps provider until their recovery is settled. It outlives
 * the view that submitted them and never submits anything itself.
 */
export function createRecoveryTracker(client: TauriClient = createTauriClient()) {
	const states = writable<ReadonlyMap<string, TrackedRecovery>>(new Map());
	const jobs = new Map<string, Job>();
	let active = false;
	let timer: ReturnType<typeof setTimeout> | undefined;

	function publish() {
		states.set(new Map([...jobs].map(([key, job]) => [key, { ...job.state }])));
	}

	/** Reads a report now, or waits for the one being read. */
	async function check(key: string) {
		const job = jobs.get(key);
		if (job) await read(key, job);
	}

	function read(key: string, job: Job): Promise<void> {
		job.pending ??= readReport(key, job).finally(() => {
			job.pending = undefined;
		});
		return job.pending;
	}

	async function readReport(key: string, job: Job) {
		job.state = { ...job.state, reading: true };
		publish();
		const { clusterContext, kubeconfigEnvVar, request } = job.state.operation;
		const settles = readsPastSubmission(job.followedAt);
		try {
			const report = await getRecoveryReport(
				client,
				clusterContext,
				request,
				kubeconfigEnvVar,
				createFiniteReadRequest(job.cancelScope, "recovery-report"),
			);
			if (jobs.get(key) !== job) return;
			const stored = job.state.unconfirmed !== null && showsStored(report);
			const blocking = job.state.blocking && !stored && !(settles && showsNothingPending(report));
			job.state = {
				...job.state,
				unconfirmed: stored ? null : job.state.unconfirmed,
				blocking,
				// Once it was found, a later request cannot make it unknown again.
				operation: { ...job.state.operation, request: { ...withStartedOperation(request, report), ...(stored && { submissionUnconfirmed: false }) } },
				report,
				error: null,
				following: (blocking || !recoverySettled(report)) && Date.now() < job.deadline,
			};
			if (stored) job.onStored?.();
		} catch (error) {
			if (jobs.get(key) !== job) return;
			job.state = {
				...job.state,
				error: messageFromError(error),
				following: job.state.following && Date.now() < job.deadline,
			};
		}
		job.state = { ...job.state, reading: false };
		publish();
	}

	function stop(job: Job) {
		if (job.state.reading) void cancelBackendRequests(client, job.cancelScope).catch(() => {});
	}

	/** Starts following a submitted operation. It replaces what was followed under `key`. */
	function follow(key: string, operation: FollowedOperation, { unconfirmed, onStored }: FollowOptions = {}) {
		if (!active) return;
		const previous = jobs.get(key);
		if (previous) stop(previous);
		const job: Job = {
			state: { operation: unconfirmed === undefined ? operation : { ...operation, request: { ...operation.request, submissionUnconfirmed: true } }, report: null, reading: false, following: true, error: null, unconfirmed: unconfirmed ?? null, blocking: unconfirmed !== undefined },
			onStored,
			deadline: Date.now() + RECOVERY_DEADLINE,
			cancelScope: `recovery:${key}`,
			followedAt: Date.now(),
		};
		jobs.set(key, job);
		void read(key, job);
	}

	/** Drops what was followed under `key`, because a newer operation that is not followed replaced it. */
	function forget(key: string) {
		const job = jobs.get(key);
		if (!job) return;
		stop(job);
		jobs.delete(key);
		publish();
	}

	/** The controller itself was read late enough to show whether the submission arrived. */
	function unblock(key: string) {
		const job = jobs.get(key);
		if (!job?.state.blocking) return;
		job.state = { ...job.state, blocking: false };
		publish();
	}

	/** Runs while a workspace is open. Leaving it forgets every followed operation. */
	function activate() {
		active = true;
		function tick() {
			for (const [key, job] of jobs) if (job.state.following) void read(key, job);
			timer = setTimeout(tick, RESOURCE_RECOVERY_INTERVAL);
		}
		timer = setTimeout(tick, RESOURCE_RECOVERY_INTERVAL);
		return () => {
			active = false;
			if (timer) clearTimeout(timer);
			for (const job of jobs.values()) stop(job);
			jobs.clear();
			publish();
		};
	}

	/**
	 * What was submitted without an answer and can still arrive. A block holds for the object it was
	 * submitted to, not for another one under the same name.
	 */
	function blockedBy(key: string, uid?: string | null): RecoveryRequest["action"] | null {
		const state = jobs.get(key)?.state;
		if (!state?.blocking || (uid && state.operation.request.target.uid !== uid)) return null;
		return state.operation.request.action;
	}

	function blocks(key: string, uid?: string | null) {
		return blockedBy(key, uid) !== null;
	}

	return { subscribe: states.subscribe, follow, check, forget, unblock, blocks, blockedBy, activate };
}

/** Only the controller can show it. A workload that changed after a lost resource action can be someone else's change. */
function showsStored({ stages }: RecoveryReport): boolean {
	return stages.find((stage) => stage.kind === "accepted")?.state === "confirmed";
}

/**
 * Whether the controller was read and runs nothing that can still be the lost submission. The
 * workload does not count: it can wait forever.
 */
function showsNothingPending({ stages }: RecoveryReport): boolean {
	const accepted = stages.find((stage) => stage.kind === "accepted");
	const finished = stages.find((stage) => stage.kind === "finished");
	return finished?.state !== "waiting" && (accepted?.state === "notApplicable" || Boolean(accepted?.evidence.length));
}

/** Names the operation Argo CD started, so that a later one reads as superseding it. */
function withStartedOperation(request: RecoveryRequest, report: RecoveryReport): RecoveryRequest {
	if (request.requestToken || !["argoSync", "argoRetry", "argoRollback"].includes(request.action)) return request;
	const startedAt = report.stages
		.find((stage) => stage.kind === "acknowledged" && stage.state === "confirmed")
		?.evidence.find((evidence) => evidence.field === "status.operationState.startedAt")?.recordedAt;
	return startedAt ? { ...request, requestToken: startedAt } : request;
}

const trackers = new WeakMap<QueryClient, RecoveryTracker>();
export function getRecoveryTracker(queryClient: QueryClient) {
	let tracker = trackers.get(queryClient);
	if (!tracker) {
		tracker = createRecoveryTracker();
		trackers.set(queryClient, tracker);
	}
	return tracker;
}
