import { listPodExecSessions, listPortForwards, type TauriClient } from "@/lib/tauri";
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
): Promise<boolean> {
	const { forwardIds, execIds, tabs } = await affectedSessions(client, scope);
	if (!current()) return false;
	if (!forwardIds.size && !execIds.size) return true;
	const confirmed = await askToStopSessions(tabs, forwardIds.size, execIds.size, scope !== null);
	if (!confirmed || !current()) return false;

	// A new listener may have started while the prompt was open. A count alone
	// cannot distinguish that listener from a reviewed one that has since ended.
	const latest = await affectedSessions(client, scope);
	if (!current()) return false;
	if (!includesAll(forwardIds, latest.forwardIds) || !includesAll(execIds, latest.execIds)) {
		throw new Error("Live sessions changed. Please try switching again.");
	}
	return !latest.tabs.length || (await stopOpenExecSessions());
}

function includesAll(reviewed: Set<string>, latest: Set<string>): boolean {
	for (const id of latest) if (!reviewed.has(id)) return false;
	return true;
}
