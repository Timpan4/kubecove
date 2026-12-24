import type { QueryClient } from "@tanstack/svelte-query";
import { writable } from "svelte/store";
import { messageFromError } from "@/lib/error-redaction";
import { createFiniteReadRequest } from "@/lib/finite-read-lifecycle";
import { queryKeys } from "@/lib/queryKeys";
import { RESOURCE_RECOVERY_INTERVAL } from "@/lib/resource-watch";
import {
	cancelBackendRequests,
	createTauriClient,
	getArgoApplicationInspector,
	isAppError,
	preflightArgoOperation,
	runArgoOperation,
	type TauriClient,
} from "@/lib/tauri";
import type { DeliveryObjectRef } from "@/lib/delivery-types";
import type { ArgoApplicationRef, ArgoOperationPreflight, ArgoOperationRequest } from "@/lib/types";
import {
	argoObservation,
	argoOperationArrived,
	argoTerminationResult,
	argoOperationOutcome,
	argoOperationProgress,
} from "./argo-operation-progress";
import { argoRecoveryPlan, argoSubmissionUnconfirmed, followedArgoOperation, readArgoRecoverySnapshot } from "./argo-recovery";
import { type FollowedOperation, getRecoveryTracker, readsPastSubmission, type RecoveryTracker } from "./recovery/recovery-tracker";

export function argoTrackingKey(
	app: ArgoApplicationRef,
	source?: string | null,
): string {
	return JSON.stringify([
		source ?? "",
		app.context,
		app.workspaceId,
		app.namespace,
		app.name,
	]);
}

export interface TrackedArgoOperation {
	request: ArgoOperationRequest;
	phase:
		| "authorizing"
		| "submitting"
		| "pending"
		| "unknown"
		/** The submission got no answer. Its recovery is read, and it is never sent again. */
		| "unconfirmed"
		| "succeeded"
		| "failed"
		| "error";
	busy: boolean;
	message: string;
	error: string | null;
	progress?: ReturnType<typeof argoOperationProgress>;
	/** Another Application took the name, which the user has to learn there. */
	replaced?: boolean;
}

/** Leaves out the result of an operation on an Application that was replaced since. */
export function argoOperationFor(tracked: TrackedArgoOperation | undefined, uid: string | null | undefined): TrackedArgoOperation | undefined {
	if (!tracked || tracked.busy || tracked.replaced || !uid) return tracked;
	return tracked.request.application.uid === uid ? tracked : undefined;
}

interface OperationJob {
	state: TrackedArgoOperation;
	baseline?: ReturnType<typeof argoObservation>;
	sawPending: boolean;
	reading: boolean;
	/** When and why the answer to its submission was lost. */
	lost?: { at: number; message: string };
	/** A recovery report showed that the unanswered submission was stored. */
	stored?: boolean;
	/** Why a termination of this operation was refused, which shows until the operation ends. */
	refusal?: string;
	cancelScope: string;
}

/** What a review needs besides the request. */
export interface ArgoOperationReviewer {
	/** `recoveryError` says why the result cannot be followed. The user can still submit. */
	confirm?: (review: ArgoOperationPreflight, recoveryError: string | null) => Promise<boolean>;
	/** The workload the user wants to recover. */
	workload?: DeliveryObjectRef;
}

export function createArgoOperationTracker(
	queryClient: QueryClient,
	client: TauriClient = createTauriClient(),
	recovery: Pick<RecoveryTracker, "follow" | "blockedBy" | "forget" | "unblock"> = getRecoveryTracker(queryClient),
) {
	const states = writable<ReadonlyMap<string, TrackedArgoOperation>>(new Map());
	const jobs = new Map<string, OperationJob>();
	let activeScope: string | null = null;
	let timer: ReturnType<typeof setTimeout> | undefined;
	// An open workspace can operate on an Application in any of its contexts.
	const scope = (app: Pick<ArgoApplicationRef, "workspaceId">, source?: string | null) =>
		JSON.stringify([source ?? "", app.workspaceId]);
	function current(key: string, job: OperationJob) {
		return (
			jobs.get(key) === job &&
			activeScope ===
				scope(job.state.request.application, job.state.request.kubeconfigEnvVar)
		);
	}
	function publish() {
		states.set(new Map([...jobs].map(([key, job]) => [key, { ...job.state }])));
	}
	function read(job: OperationJob) {
		const request = job.state.request;
		return getArgoApplicationInspector(
			client,
			{
				clusterContext:
					request.clusterContext ?? request.application.context ?? "",
				kubeconfigEnvVar: request.kubeconfigEnvVar ?? undefined,
				connectionId: request.connectionId ?? undefined,
				transport: request.transport,
				application: request.application,
			},
			createFiniteReadRequest(job.cancelScope, "argo-operation-observation"),
		);
	}
	/** The operation is known to be stored. */
	async function accept(key: string, job: OperationJob) {
		if (job.state.request.action === "resourceAction") {
			// Argo CD records no operation for it, so acceptance is all it ever reports.
			job.state = { ...job.state, phase: "succeeded", busy: false, error: null, message: "Argo CD accepted the resource action." };
			publish();
			invalidate(job.state.request);
			return;
		}
		job.state = { ...job.state, phase: "pending", busy: true, error: job.refusal ?? null, message: "Operation accepted; waiting for Argo CD" };
		publish();
		await observe(key);
	}
	/** Follows `job` again after a termination that was not submitted. */
	function restore(key: string, job: OperationJob) {
		jobs.set(key, job);
		publish();
		// A report can confirm a lost submission while the other review is open.
		if (job.stored && job.state.phase === "unconfirmed") void accept(key, job);
	}
	/** Rereads the Application and its list, so that they show what the operation changed. */
	function invalidate({ application: app, kubeconfigEnvVar }: ArgoOperationRequest) {
		const source = kubeconfigEnvVar ?? undefined;
		void queryClient.invalidateQueries({
			queryKey: queryKeys.argoWorkspaceApplicationScope(app.context ?? "", app.workspaceId ?? "", app.name, app.namespace, source),
		});
		void queryClient.invalidateQueries({ queryKey: queryKeys.argoApps(app.context ?? "", source) });
	}
	async function observe(key: string) {
		const job = jobs.get(key);
		if (!job?.baseline || !(job.state.busy || job.state.phase === "unconfirmed") || job.reading || !current(key, job))
			return;
		job.reading = true;
		const settles = !job.lost || readsPastSubmission(job.lost.at);
		// A recovery report can confirm the submission while this read is in flight.
		const unconfirmed = () => job.state.phase === "unconfirmed";
		try {
			const inspector = await read(job);
			if (!current(key, job)) return;
			if (job.baseline.uid && inspector.application.uid !== job.baseline.uid) {
				job.state = {
					...job.state,
					phase: "error",
					busy: false,
					replaced: true,
					error:
						"Application was replaced. The previous operation's outcome is unknown.",
					message: "Application identity changed",
				};
				recovery.forget(key);
				publish();
				return;
			}
			const progress = argoOperationProgress(inspector);
			if (unconfirmed()) {
				const { action } = job.state.request;
				const arrived = argoOperationArrived(action, job.baseline, inspector);
				// The result of these is the same whoever asked. A sync can be someone else's.
				if (arrived && ["refresh", "hardRefresh", "terminate"].includes(action)) recovery.unblock(key);
				else {
					invalidate(job.state.request);
					// An operation that still runs can be this one.
					if (!settles || (arrived && progress.active)) {
						job.state = { ...job.state, progress, error: job.refusal ?? job.lost?.message ?? null };
						return;
					}
					recovery.unblock(key);
					job.state = {
						...job.state,
						progress,
						busy: false,
						error: action === "resourceAction"
							? "Argo CD records no operation for a resource action. Check the resource before you run it again."
							: action === "terminate"
							? "Argo CD still runs the operation. Review again before you submit another."
							: arrived
								? "Argo CD reports a new operation, but KubeCove cannot tell whether it is this one. Check its result before you submit another."
								: "Argo CD reports no new operation. Review again before you submit another.",
						message: "State refreshed",
					};
					return;
				}
			}
			const outcome = argoOperationOutcome(
				job.state.request.action,
				job.baseline,
				inspector,
				job.sawPending,
			);
			job.sawPending ||=
				job.state.request.action === "refresh" ||
				job.state.request.action === "hardRefresh"
					? progress.refreshing
					: progress.active;
			job.state = {
				...job.state,
				progress,
				busy: outcome === "pending",
				phase: outcome,
				error:
					outcome === "failed"
						? progress.message || "Argo CD reported operation failure."
						: outcome === "pending"
							? job.refusal ?? null
							: null,
				message:
					outcome === "pending"
						? "Accepted; waiting for Argo CD to complete"
						: outcome === "succeeded"
							? job.state.request.action === "terminate"
								? argoTerminationResult(job.baseline, inspector)
								: "Argo CD confirmed completion"
							: "Argo CD reported failure",
			};
			invalidate(job.state.request);
		} catch (error) {
			if (!current(key, job)) return;
			if (unconfirmed()) {
				const unread = `The current state could not be read. ${messageFromError(error)}`;
				job.state = { ...job.state, error: job.lost ? `${job.lost.message} ${unread}` : unread };
				return;
			}
			job.state = {
				...job.state,
				phase: "unknown",
				error: messageFromError(error),
				message:
					"Operation accepted; current status unavailable. Retrying observation.",
			};
		} finally {
			job.reading = false;
			if (current(key, job)) publish();
		}
	}
	async function run(request: ArgoOperationRequest, { confirm, workload }: ArgoOperationReviewer = {}) {
		const key = argoTrackingKey(request.application, request.kubeconfigEnvVar);
		const previous = jobs.get(key);
		const blocker = recovery.blockedBy(key, request.application.uid);
		// Only a terminate acts on an operation that is still running, and that can be the lost one.
		const ended = request.action === "terminate" && previous?.state.request.action !== "terminate" && ["pending", "unknown", "unconfirmed"].includes(previous?.state.phase ?? "") ? previous : undefined;
		if (
			(previous?.state.busy && !ended) ||
			(blocker !== null && (request.action !== "terminate" || blocker === "argoTerminate")) ||
			activeScope !== scope(request.application, request.kubeconfigEnvVar)
		)
			return;
		const job: OperationJob = {
			state: {
				request,
				phase: "authorizing",
				busy: true,
				message: "Loading current Application and checking authorization…",
				error: null,
			},
			sawPending: false,
			reading: false,
			cancelScope: `argo-operation:${key}`,
		};
		jobs.set(key, job);
		publish();
		let submitted = false;
		let sent = false;
		let followed: FollowedOperation | null = null;
		try {
			const before = await read(job);
			if (!current(key, job)) return;
			if (
				request.application.uid &&
				before.application.uid !== request.application.uid
			)
				throw new Error(
					"Application was replaced. Reload before submitting an operation.",
				);
			const progress = argoOperationProgress(before);
			if (request.action !== "terminate" && (before.refreshRequested || progress.active))
				throw new Error(
					"This Application already has an operation in progress. Wait for it to finish.",
				);
			job.baseline = argoObservation(before);
			job.state.request = {
				...request,
				application: {
					...request.application,
					...before.application,
					context: request.application.context,
					workspaceId: request.application.workspaceId,
				},
				resourceVersion: before.application.resourceVersion,
			};
			const review = await preflightArgoOperation(client, job.state.request);
			if (!current(key, job)) return;
			if (
				review.allowed !== true ||
				!review.sessionId ||
				String(review.sessionId) !== review.sessionId ||
				Number(review.expiresAt) !== review.expiresAt ||
				!["connected", "kubernetes"].includes(
					review.reviewedRequest?.transport ?? "",
				) ||
				String(review.reviewedRequest?.application?.name) !==
					review.reviewedRequest?.application?.name ||
				!Array.isArray(review.reviewedRequest?.resources)
			)
				throw new Error(review.reason ?? "Operation unavailable");
			// The review names the operation to end, which can have started after the read above.
			if (review.activeOperation) job.baseline.operation = review.activeOperation.startedAt;
			const plan = argoRecoveryPlan(review, before, workload);
			// Read before the review shows, so that a missing baseline is known before anyone submits.
			let recoveryError: string | null = null;
			let baseline = plan && (await readArgoRecoverySnapshot(client, plan, job.cancelScope).catch((error) => {
				recoveryError = messageFromError(error);
				return null;
			}));
			if (!current(key, job)) return;
			const { state: authorizing } = job;
			for (;;) {
				if (confirm && !(await confirm(review, recoveryError))) {
					if (!current(key, job)) return;
					if (previous?.state.busy || previous?.state.phase === "unconfirmed") return restore(key, previous);
					jobs.delete(key);
					publish();
					return;
				}
				if (!current(key, job)) return;
				job.state = {
					...job.state,
					phase: "submitting",
					message: "Submitting reviewed operation…",
				};
				publish();
				if (!plan) break;
				// A review can stay open for minutes, and an older baseline would credit this operation with
				// what changed since. Without a new one the user decides again.
				const decided = baseline === null;
				baseline = await readArgoRecoverySnapshot(client, plan, job.cancelScope).catch((error) => {
					recoveryError = messageFromError(error);
					return null;
				});
				if (!current(key, job)) return;
				if (baseline || decided || !confirm) break;
				job.state = authorizing;
				publish();
			}
			followed = plan && baseline ? followedArgoOperation(plan, baseline, new Date().toISOString()) : null;
			submitted = sent = true;
			const result = await runArgoOperation(client, {
				sessionId: review.sessionId,
				confirmation: review.sessionId,
			});
			submitted = false;
			if (!current(key, job)) return;
			if (result.accepted !== true)
				throw new Error(result.message || "Operation rejected");
			if (followed) recovery.follow(key, followed);
			else recovery.forget(key);
			await accept(key, job);
		} catch (error) {
			if (!current(key, job)) return;
			if (submitted && argoSubmissionUnconfirmed(isAppError(error) ? error.kind : undefined)) {
				job.lost = { at: Date.now(), message: messageFromError(error) };
				job.state = {
					...job.state,
					phase: "unconfirmed",
					// With a recovery to read, its reports end the wait. Without one, the Application does.
					busy: followed === null,
					error: messageFromError(error),
					message: "The operation may have been stored. KubeCove does not submit it again.",
				};
				publish();
				if (followed) {
					recovery.follow(key, followed, {
						unconfirmed: messageFromError(error),
						onStored: () => {
							job.stored = true;
							if (current(key, job) && job.state.phase === "unconfirmed") void accept(key, job);
						},
					});
				} else recovery.forget(key);
				return;
			}
			if (ended) {
				// Nothing was terminated, so the operation is still followed.
				ended.refusal = messageFromError(error);
				ended.state = { ...ended.state, error: ended.refusal };
				return restore(key, ended);
			}
			job.state = {
				...job.state,
				phase: "error",
				busy: false,
				error: messageFromError(error),
				message: sent ? "The operation was refused." : "Nothing was submitted.",
			};
			publish();
		}
	}
	function activate(
		appScope: Pick<ArgoApplicationRef, "workspaceId">,
		source?: string,
	) {
		activeScope = scope(appScope, source);
		function tick() {
			for (const [key, job] of jobs)
				if (["pending", "unknown"].includes(job.state.phase) || (job.state.phase === "unconfirmed" && job.state.busy)) void observe(key);
			timer = setTimeout(tick, RESOURCE_RECOVERY_INTERVAL);
		}
		timer = setTimeout(tick, RESOURCE_RECOVERY_INTERVAL);
		return () => {
			activeScope = null;
			if (timer) clearTimeout(timer);
			for (const job of jobs.values())
				void cancelBackendRequests(client, job.cancelScope).catch(() => {});
			jobs.clear();
			publish();
		};
	}
	return { subscribe: states.subscribe, run, observe, activate };
}

const trackers = new WeakMap<
	QueryClient,
	ReturnType<typeof createArgoOperationTracker>
>();
export function getArgoOperationTracker(queryClient: QueryClient) {
	let tracker = trackers.get(queryClient);
	if (!tracker) {
		tracker = createArgoOperationTracker(queryClient);
		trackers.set(queryClient, tracker);
	}
	return tracker;
}
