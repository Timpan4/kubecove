import { getContext, setContext } from "svelte";
import type { WorkspaceReadContext } from "@/lib/workspaceReadContext";
import { ObservedHistory } from "./history";

const KEY = Symbol("observed-history");

/** One history for the workspace, so it survives a step from a Deployment to its Pod. */
export function provideObservedHistory(): ObservedHistory {
	return setContext(KEY, new ObservedHistory());
}

export function useObservedHistory(): ObservedHistory | undefined {
	return getContext<ObservedHistory | undefined>(KEY);
}

/** A different value means that the workspace reads from somewhere else. */
export function historyScope(context: WorkspaceReadContext, namespaces: readonly string[]): string {
	return JSON.stringify([context.workspaceId, context.kubeconfigSourceKey ?? null, context.clusterContexts, context.namespaceScope, namespaces]);
}
