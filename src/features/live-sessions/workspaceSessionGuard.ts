import { listPodExecSessions, listPortForwards, stopPodExecSession, stopPodPortForward, type TauriClient } from "@/lib/tauri";
import { reviewedExecIds } from "./execReview";
import { forwardStartGeneration } from "./portForwardLifecycle";
import type { LiveSessionCleanupRequest } from "@/lib/types";
import {
	askToStopSessions,
	coversExecStarts,
	execStopError,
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

type StopCounts = { stoppedPortForwards: number; stoppedPodExecSessions: number };

// Share only dispatched stops. Subsequent reads belong to the original destination.
let dispatched: Promise<boolean> | null = null;
async function trackStop(stop: Promise<boolean>): Promise<boolean> {
	dispatched = stop;
	try {
		return await stop;
	} finally {
		if (dispatched === stop) dispatched = null;
	}
}

export function pendingWorkspaceStop() {
	return dispatched ?? pendingExecStop()?.then((stopped) => {
		if (!stopped) throw execStopError();
	}) ?? null;
}

/** Review the same destination as scope cleanup, before unmounting any detail. */
export async function confirmWorkspaceSessionStop(
	client: TauriClient,
	scope: LiveSessionCleanupRequest | null,
	current: () => boolean,
	onStopped?: (counts: StopCounts) => void,
): Promise<StopCounts | null> {
	const pending = pendingWorkspaceStop();
	if (pending) {
		await pending;
		if (!current()) return null;
	}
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
	// Inventory belongs to one destination. Only dispatched stop failures
	// should reject the shared cleanup for a superseding navigation.
	async function readCurrent<T>(read: Promise<T>): Promise<T | null> {
		try {
			const result = await read;
			return current() ? result : null;
		} catch (error) {
			if (!current()) return null;
			throw error;
		}
	}
	let remaining = latest;
	if (remaining.tabs.length) {
		if (!(await stopOpenExecSessions(tabs))) throw execStopError();
		if (!current()) return null;
		const checked = await readCurrent(check());
		if (!checked || !current()) return null;
		remaining = checked;
		if (remaining.tabs.length) throw changed();
	}
	// Scope-wide cleanup after navigation could stop a listener created during
	// terminal shutdown. Target only reviewed IDs, even if the registry changes.
	for (const id of remaining.forwardIds) {
		if (!current()) return null;
		if (await trackStop(stopPodPortForward(client, id))) {
			stoppedPortForwards++;
			onStopped?.({ stoppedPortForwards, stoppedPodExecSessions });
		}
	}
	for (const id of remaining.execIds) {
		if (!current()) return null;
		if (await trackStop(stopPodExecSession(client, id))) {
			stoppedPodExecSessions++;
			onStopped?.({ stoppedPortForwards, stoppedPodExecSessions });
		}
	}
	if (!current()) return null;
	if (await readCurrent(verifyWorkspaceSessionsStopped(client, scope)) === null) return null;
	return { stoppedPortForwards, stoppedPodExecSessions };
}

function includesAll<T>(reviewed: Set<T>, latest: Set<T>): boolean {
	for (const id of latest) if (!reviewed.has(id)) return false;
	return true;
}
