import type {
	PodExecSessionSummary,
	PortForwardSessionSummary,
} from "@/lib/types";
import { type SavedWorkspace, workspaceScopeContexts } from "@/lib/workspace-model";
import { normalizeKubeconfigSource } from "./helpers";

export type LiveSessionReadItem =
	| { kind: "portForward"; session: PortForwardSessionSummary }
	| { kind: "podExec"; session: PodExecSessionSummary };

export interface LiveSessionScope {
	workspace: SavedWorkspace;
	kubeconfigSource?: string;
	includeRetained?: boolean;
}

export interface LiveSessionReadModel {
	portForwards: PortForwardSessionSummary[];
	podExecSessions: PodExecSessionSummary[];
	items: LiveSessionReadItem[];
	retained: LiveSessionReadItem[];
	counts: {
		portForwards: number;
		podExec: number;
		total: number;
	};
}

export function buildLiveSessionReadModel(
	portForwards: PortForwardSessionSummary[],
	podExecSessions: PodExecSessionSummary[],
	options?: LiveSessionScope,
): LiveSessionReadModel {
	const contexts = options && workspaceScopeContexts(options.workspace.scope);
	const source = normalizeKubeconfigSource(options?.kubeconfigSource);
	const items: LiveSessionReadItem[] = [];
	const retained: LiveSessionReadItem[] = [];
	function add(item: LiveSessionReadItem) {
		// ADR 0003 places sessions without recorded keys outside every workspace scope.
		if (options && item.session.kubeconfigSourceKey !== source) return;
		if (!contexts || contexts.includes(item.session.clusterContext)) items.push(item);
		else if (options?.includeRetained) retained.push(item);
	}
	for (const session of portForwards) add({ kind: "portForward", session });
	for (const session of podExecSessions) add({ kind: "podExec", session });
	const oldestFirst = (a: LiveSessionReadItem, b: LiveSessionReadItem) =>
		a.session.startedAt.localeCompare(b.session.startedAt);
	items.sort(oldestFirst);
	retained.sort(oldestFirst);

	const sortedPortForwards: PortForwardSessionSummary[] = [];
	const sortedPodExecSessions: PodExecSessionSummary[] = [];
	for (const item of items) {
		if (item.kind === "portForward") sortedPortForwards.push(item.session);
		else sortedPodExecSessions.push(item.session);
	}

	return {
		portForwards: sortedPortForwards,
		podExecSessions: sortedPodExecSessions,
		items,
		retained,
		counts: {
			portForwards: sortedPortForwards.length,
			podExec: sortedPodExecSessions.length,
			total: items.length,
		},
	};
}
