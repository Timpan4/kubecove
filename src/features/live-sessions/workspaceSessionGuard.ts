import { listPodExecSessions, listPortForwards, stopPodExecSession, stopPodPortForward, type TauriClient } from "@/lib/tauri";
import type { LiveSessionCleanupRequest } from "@/lib/types";
import {
	askToStopSessions,
	openExecSessions,
	stopOpenExecSessions,
} from "./openExecSessions.svelte";

async function affectedSessions(client: TauriClient, scope: LiveSessionCleanupRequest | null) {
	const [forwards, execs] = scope
		? await Promise.all([listPortForwards(client), listPodExecSessions(client)])
		: [[], []];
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
	const execIds = new Set(tabs.map((s) => s.id));
	for (const session of execs) {
		if (session.status !== "exited" && session.status !== "error" && outside(session)) {
			execIds.add(session.id);
		}
	}
	return { forwardIds, execIds, tabs };
}

/** Review the same destination as scope cleanup, before unmounting any detail. */
export async function confirmWorkspaceSessionStop(
	client: TauriClient,
	scope: LiveSessionCleanupRequest | null,
	current: () => boolean,
): Promise<{ stoppedPortForwards: number; stoppedPodExecSessions: number } | null> {
	const approved = await affectedSessions(client, scope);
	if (!current()) return null;
	const { forwardIds, execIds, tabs } = approved;
	let stoppedPortForwards = 0;
	let stoppedPodExecSessions = 0;
	if (!forwardIds.size && !execIds.size) return { stoppedPortForwards, stoppedPodExecSessions };
	const confirmed = await askToStopSessions(tabs, forwardIds.size, execIds.size, scope !== null);
	if (!confirmed || !current()) return null;

	const changed = () => new Error("Live sessions changed. Please try switching again.");
	const check = async () => {
		const latest = await affectedSessions(client, scope);
		if (!includesAll(forwardIds, latest.forwardIds) || !includesAll(execIds, latest.execIds)) throw changed();
		return latest;
	};
	let latest = await check();
	if (!current()) return null;
	if (latest.tabs.length) {
		if (!(await stopOpenExecSessions())) return null;
		latest = await check();
		if (latest.tabs.length) throw changed();
	}
	// Scope-wide cleanup after navigation could stop a listener created during
	// terminal shutdown. Target only reviewed IDs, even if the registry changes.
	for (const id of latest.forwardIds) {
		if (!current()) return null;
		if (await stopPodPortForward(client, id)) stoppedPortForwards++;
	}
	for (const id of latest.execIds) {
		if (!current()) return null;
		if (await stopPodExecSession(client, id)) stoppedPodExecSessions++;
	}
	const remaining = await check();
	if (remaining.forwardIds.size || remaining.execIds.size) throw changed();
	return { stoppedPortForwards, stoppedPodExecSessions };
}

function includesAll(reviewed: Set<string>, latest: Set<string>): boolean {
	for (const id of latest) if (!reviewed.has(id)) return false;
	return true;
}
