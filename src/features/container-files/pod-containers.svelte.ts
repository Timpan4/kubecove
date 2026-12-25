import type { QueryClient } from "@tanstack/svelte-query";
import { createSubscriber } from "svelte/reactivity";
import { getContainerStatusRows } from "@/features/resource-detail";
import { queryFamilyRoot, queryKeys, queryMatchers } from "@/lib/queryKeys";
import type { ResourceDetailsFull, ResourceSummary } from "@/lib/types";

/**
 * The containers of the open Pod that can run a command, the regular ones first. They come from the
 * details that the panel has read already, in whichever YAML view it read them.
 */
export function podContainers(cache: QueryClient, pod: () => ResourceSummary, source: () => string | undefined): () => string[] {
	const subscribe = createSubscriber((notify) => cache.getQueryCache().subscribe(({ type, query }) => {
		if (type === "updated" && queryFamilyRoot(query.queryKey) === queryFamilyRoot(queryKeys.resourceDetails(pod(), source()))) notify();
	}));
	return () => {
		subscribe();
		// The opened row can lack the API version that the read returned.
		const matches = queryMatchers.resourceAction({ ...pod(), apiVersion: undefined }, source());
		const family = queryFamilyRoot(queryKeys.resourceDetails(pod(), source()));
		const [latest] = cache.getQueryCache()
			.findAll({ predicate: (query) => queryFamilyRoot(query.queryKey) === family && matches(query) && query.state.data !== undefined })
			.sort((a, b) => b.state.dataUpdatedAt - a.state.dataUpdatedAt);
		const rows = getContainerStatusRows(latest && cache.getQueryData<ResourceDetailsFull>(latest.queryKey)?.status, "Pod");
		const regular = rows.filter(({ type }) => type === "container");
		return [...regular, ...rows.filter(({ type, state }) => type !== "container" && state === "running")].map(({ name }) => name);
	};
}
