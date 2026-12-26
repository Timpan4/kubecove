import type { QueryClient } from "@tanstack/svelte-query";
import { writable } from "svelte/store";
import type { DebugContainerResult, DebugPodTarget } from "@/lib/debug-containers-types";
import { onSessionEnd } from "@/lib/session-end";

/** One Pod through one credential source. A replacement has another UID, so it never shows its predecessor's request. */
export function debugPodKey({ clusterContext, podUid }: DebugPodTarget, source: string | undefined): string {
	return JSON.stringify([source ?? "", clusterContext, podUid]);
}

function createDebugSubmissions() {
	const { subscribe, update } = writable<ReadonlyMap<string, DebugContainerResult>>(new Map());
	return {
		subscribe,
		record: (key: string, result: DebugContainerResult) => update((all) => new Map(all).set(key, result)),
	};
}

let stores = new WeakMap<QueryClient, ReturnType<typeof createDebugSubmissions>>();
onSessionEnd(() => {
	stores = new WeakMap();
});

/** The last request per Pod, kept while its details are closed. */
export function getDebugSubmissions(queryClient: QueryClient) {
	let store = stores.get(queryClient);
	if (!store) {
		store = createDebugSubmissions();
		stores.set(queryClient, store);
	}
	return store;
}
