import { listPodExecSessions, listPortForwards, stopPodExecSession, stopPodPortForward, type TauriClient } from "@/lib/tauri";
import { reviewedExecIds } from "./execReview";
import { forwardStartGeneration } from "./portForwardLifecycle";
import type { LiveSessionCleanupRequest } from "@/lib/types";
import {
	askToStopSessions,
	coversExecStarts,
	openExecSessions,
	pendingExecStop,
	stopOpenExecSessions,
} from "./openExecSessions.svelte";

function changed() {
	return new Error("Live sessions changed. Please try switching again.");
}

async function affectedSessions(client: TauriClient, scope: LiveSessionCleanupRequest | null) {
	const generation = scope && forwardStartGeneration();
	const [forwards, execs] = scope
		? await Promise.all([listPortForwards(client), listPodExecSessions(client)])
		: [[], []];
	if (scope && generation !== forwardStartGeneration()) throw changed();
	const outside = (session: { clusterContext: string; kubeconfigSourceKey?: string }) =>
		scope !== null && (!scope.allowedClusterContexts.includes(session.clusterContext) ||
			session.kubeconfigSourceKey !== scope.kubeconfigSourceKey);
	const forwardIds = new Set<string>();
	for (const session of forwards) {
		// A forward in error still owns its listener.
		if (session.status !== "stopped" && outside(session)) forwardIds.add(session.id);
	}
	// Open tabs stop on teardown even when retention keeps the host's other sessions.
	const tabs = openExecSessions();
	const localIds = new Set(tabs.map((tab) => tab.id));
	const execIds = new Set<string>();
	for (const session of execs) {
		if (session.status !== "exited" && session.status !== "error" && outside(session) && !localIds.has(session.id)) {
			execIds.add(session.id);
		}
	}
	return { forwardIds, execIds, tabs };
}

// Read again after the old view is suspended and cancellation has settled.
// A late listener blocks the switch and remains untouched.
export async function verifyWorkspaceSessionsStopped(client: TauriClient, scope: LiveSessionCleanupRequest | null) {
	const pending = await affectedSessions(client, scope);
	if (pending.forwardIds.size || pending.execIds.size || pending.tabs.length) throw changed();
}

// Once a stop has been dispatched, a newer navigation must wait for its result.
let cleanup: Promise<void> | null = null;
export function pendingWorkspaceStop() {
	return cleanup;
}

/** Review the same destination as scope cleanup, before unmounting any detail. */
export async function confirmWorkspaceSessionStop(
	client: TauriClient,
	scope: LiveSessionCleanupRequest | null,
	current: () => boolean,
	onStopped?: (counts: { stoppedPortForwards: number; stoppedPodExecSessions: number }) => void,
): Promise<{ stoppedPortForwards: number; stoppedPodExecSessions: number } | null> {
	if (cleanup) {
		await cleanup;
		if (!current()) return null;
	}
	const stopping = pendingExecStop();
	if (stopping && (!(await stopping) || !current())) return null;
	const approved = await affectedSessions(client, scope);
	if (!current()) return null;
	const { forwardIds, execIds, tabs } = approved;
	let stoppedPortForwards = 0;
	let stoppedPodExecSessions = 0;
	if (!forwardIds.size && !execIds.size && !tabs.length) return { stoppedPortForwards, stoppedPodExecSessions };
	const confirmed = await askToStopSessions(tabs, forwardIds.size, execIds.size + tabs.length, scope !== null);
	if (!confirmed || !current()) return null;

	const check = async () => {
		const latest = await affectedSessions(client, scope);
		// A pending start may have acquired its ID and closed since the prompt.
		if (!includesAll(forwardIds, latest.forwardIds) || !includesAll(reviewedExecIds(execIds, tabs), latest.execIds) ||
			!coversExecStarts(tabs, latest.tabs)) throw changed();
		return latest;
	};
	const latest = await check();
	if (!current()) return null;
	const stop = async () => {
		let remaining = latest;
		if (remaining.tabs.length) {
			if (!(await stopOpenExecSessions(tabs))) return null;
			remaining = await check();
			if (remaining.tabs.length) throw changed();
		}
		// Scope-wide cleanup after navigation could stop a listener created during
		// terminal shutdown. Target only reviewed IDs, even if the registry changes.
		for (const id of remaining.forwardIds) {
			if (!current()) return null;
			if (await stopPodPortForward(client, id)) {
				stoppedPortForwards++;
				onStopped?.({ stoppedPortForwards, stoppedPodExecSessions });
			}
		}
		for (const id of remaining.execIds) {
			if (!current()) return null;
			if (await stopPodExecSession(client, id)) {
				stoppedPodExecSessions++;
				onStopped?.({ stoppedPortForwards, stoppedPodExecSessions });
			}
		}
		await verifyWorkspaceSessionsStopped(client, scope);
		return { stoppedPortForwards, stoppedPodExecSessions };
	};
	const result = stop();
	cleanup = result.then(() => undefined, () => undefined);
	try {
		return await result;
	} finally {
		cleanup = null;
	}
}

function includesAll<T>(reviewed: Set<T>, latest: Set<T>): boolean {
	for (const id of latest) if (!reviewed.has(id)) return false;
	return true;
}
