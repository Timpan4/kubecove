import type { DebugAttachRequest } from "@/lib/debug-containers-types";
import { queryKeys } from "@/lib/queryKeys";
import { startDebugAttachSession } from "@/lib/tauri-debug-containers";
import type { ExecStart } from "./execReview";
import {
	listPodExecSessions,
	startPodExecSession,
	stopPodExecSession,
	type TauriClient,
} from "@/lib/tauri";
import type {
	PodExecSessionRequest,
	PodExecSessionSummary,
} from "@/lib/types";
import { workspaceScopeContexts, type SavedWorkspace } from "@/lib/workspace-model";
import {
	podExecSessionMatchesKubeconfigSource,
	sortPodExecSessions,
} from "./podExecHelpers";

export interface PodExecQuerySettings {
	enabled?: boolean;
	refetchInterval?: number | false;
}

export type InvalidatePodExecQueries = (options: {
	queryKey: readonly unknown[];
}) => Promise<void>;

export function podExecQueryOptions(
	client: TauriClient,
	settings: PodExecQuerySettings = {},
) {
	return {
		queryKey: queryKeys.podExecSessions(),
		queryFn: async () => sortPodExecSessions(await listPodExecSessions(client)),
		enabled: settings.enabled ?? true,
		placeholderData: (previousData: PodExecSessionSummary[] | undefined) => previousData,
		refetchInterval: settings.refetchInterval ?? 3_000,
		refetchIntervalInBackground: false,
	};
}

export function podExecSessionsForWorkspace(
	sessions: PodExecSessionSummary[],
	workspace: SavedWorkspace,
	kubeconfigSource?: string,
): PodExecSessionSummary[] {
	const contexts = workspaceScopeContexts(workspace.scope);
	return sessions.filter(
		(session) =>
			contexts.includes(session.clusterContext) &&
			podExecSessionMatchesKubeconfigSource(session, kubeconfigSource),
	);
}

export async function invalidatePodExecQueries(
	invalidateQueries: InvalidatePodExecQueries,
): Promise<void> {
	await invalidateQueries({ queryKey: queryKeys.podExecSessions() }).catch(() => undefined);
}

export async function startPodExec({
	client,
	request,
	channel,
	identity,
	invalidateQueries,
}: {
	client: TauriClient;
	request: PodExecSessionRequest;
	channel: Parameters<typeof startPodExecSession>[2];
	identity: ExecStart;
	invalidateQueries: InvalidatePodExecQueries;
}): Promise<PodExecSessionSummary> {
	return trackExecStart(startPodExecSession(client, request, channel), identity, invalidateQueries);
}

/** Joins the running shell of a debug container. The session ends like any other exec session. */
export async function startDebugAttach({
	client,
	request,
	channel,
	identity,
	invalidateQueries,
}: {
	client: TauriClient;
	request: DebugAttachRequest;
	channel: Parameters<typeof startDebugAttachSession>[2];
	identity: ExecStart;
	invalidateQueries: InvalidatePodExecQueries;
}): Promise<PodExecSessionSummary> {
	return trackExecStart(startDebugAttachSession(client, request, channel), identity, invalidateQueries);
}

async function trackExecStart(
	starting: Promise<PodExecSessionSummary>,
	identity: ExecStart,
	invalidateQueries: InvalidatePodExecQueries,
): Promise<PodExecSessionSummary> {
	const session = await starting;
	// The terminal channel may already be closed while this refetch is pending.
	identity.assign(session.id);
	await invalidatePodExecQueries(invalidateQueries);
	return session;
}

export async function stopPodExec({
	client,
	sessionId,
	invalidateQueries,
}: {
	client: TauriClient;
	sessionId: string;
	invalidateQueries: InvalidatePodExecQueries;
}): Promise<boolean> {
	const stopped = await stopPodExecSession(client, sessionId);
	await invalidatePodExecQueries(invalidateQueries);
	return stopped;
}
